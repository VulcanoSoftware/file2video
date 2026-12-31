//! Adds files to a video that exists already (`encode --add`).
//!
//! The bytes in a video depend on each other, so a video cannot grow. A new
//! one is made instead, with the old files and the new ones, in a private
//! folder next to the old video. It only takes the place of the old video
//! after it was read back completely; until then nothing happens to that one.

use crate::package::{self, Package};
use crate::payload::Source;
use crate::turn::Turn;
use crate::video::Gpu;
use crate::{Config, DecodeOptions, Found, Goal, Making, Restored, Restoring};
use crate::{
    closed_folder, decode, describe, details, free_path, parent, private_folder, report, same_file,
    worker,
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};
use tempfile::{TempDir, TempPath};

const CHANGED: &str = "another program changed it in the meantime";

/// Changes when another program writes in the video, unless that program puts
/// the date back.
type State = (u64, Option<SystemTime>);

fn state(video: &Path) -> Result<State> {
    let about =
        fs::metadata(video).with_context(|| format!("could not read {}", video.display()))?;
    Ok((about.len(), about.modified().ok()))
}

/// Says whether to go on; see `worker::check`.
type Check = fn() -> std::io::Result<()>;

/// The hash of a whole video.
fn hash(video: &Path, check: Check) -> Result<[u8; 32]> {
    let problem = || format!("could not read {}", video.display());
    let mut file = crate::payload::open_file(video).with_context(problem)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        check()?;
        match file.read(&mut buffer) {
            Ok(0) => return Ok(hash.finalize().into()),
            Ok(count) => hash.update(&buffer[..count]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error).with_context(problem),
        }
    }
}

/// Whether a program can have a file open to write in it. The answer is also
/// yes when that is not certain, like for a file of another user or on some
/// network disks. Only macOS has no way to ask it at all.
fn being_written(file: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // Not in the libc crate for every system.
        const F_SETSIG: libc::c_int = 10;
        let Ok(file) = fs::File::open(file) else {
            return true;
        };
        // Nobody can have it open for writing when this lease is given.
        // SAFETY: these calls only take numbers, and the file is open.
        let lease = unsafe {
            // A signal that is ignored, instead of one that ends the process.
            libc::fcntl(file.as_raw_fd(), F_SETSIG, libc::SIGURG);
            libc::fcntl(file.as_raw_fd(), libc::F_SETLEASE, libc::F_RDLCK)
        };
        // The lease ends when the file is closed here.
        lease == -1
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ_AND_DELETE: u32 = 1 | 4;
        let opened = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ_AND_DELETE)
            .open(file);
        opened.is_err()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = file;
        false
    }
}

/// The same, but some patience helps with a program that only looks, or one
/// that is just starting and has the file for a moment.
fn stays_open(file: &Path) -> bool {
    (0..10).all(|turn| {
        std::thread::sleep(Duration::from_millis(turn * 5));
        being_written(file)
    })
}

/// How a video was, to know later whether it is still the same one.
pub struct Before {
    state: State,
    hash: [u8; 32],
}

impl Before {
    pub fn new(video: &Path) -> Result<Self> {
        Ok(Self {
            state: state(video)?,
            hash: hash(video, worker::check)?,
        })
    }

    /// The same for a video that this process made. Nothing when another file
    /// has its name now, or when it was changed.
    pub fn of_new(video: &Path, made: &crate::parts::Seen) -> Result<Option<Self>> {
        let now = Self::new(video)?;
        Ok(made.unchanged(video).is_ok().then_some(now))
    }

    /// Fails when the files did not come out of this video. The new video must
    /// never have less protection than what is in it.
    fn ensure_same(&self, video: &Path, sealed: bool, restored: bool) -> Result<()> {
        ensure!(
            sealed == restored && state(video)? == self.state,
            "nothing was added to {}, because {CHANGED}; start again",
            video.display()
        );
        Ok(())
    }

    /// Whether a video in a private folder has the same contents and date, and
    /// keeps them. That is not known when the job is cancelled halfway, so
    /// then the answer is no.
    fn is_same(&self, video: &Path, check: Check) -> bool {
        let state = || state(video).ok() == Some(self.state);
        // Nobody can open it any more, only have it open already. Where the
        // system does not tell that, the last look finds most changes.
        !stays_open(video) && state() && hash(video, check).ok() == Some(self.hash) && state()
    }
}

/// Finds out what is in the video, with the password when it has one.
fn look(job: &Making, video: &Path) -> Result<(Found, Restored)> {
    let look = || {
        let looking = Restoring {
            password: job.password,
            options: DecodeOptions::default(),
            goal: Goal::Describe,
            found: OnceLock::new(),
        };
        let inside = decode(job.tools, video, &looking)?;
        let found = looking.found.get().copied();
        Ok::<_, anyhow::Error>((found.context("this is another kind of video")?, inside))
    };
    let given = job.password.is_given();
    let first = look()?;
    if !first.1.sealed || given {
        return Ok(first);
    }
    ensure!(
        !job.no_password,
        "{} has a password, so --no-password is impossible here",
        video.display()
    );
    job.password.get(false)?;
    look()
}

/// Lets the same people open the new video. Some disks refuse every change,
/// which is only a problem when there is something to change.
fn same_rights(new: &Path, old: &Path) -> std::io::Result<()> {
    // The rights say nothing without the owner and the group they are for.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, chown};
        let (now, then) = (fs::metadata(new)?, fs::metadata(old)?);
        let other = |now, then| (now != then).then_some(then);
        let (owner, group) = (other(now.uid(), then.uid()), other(now.gid(), then.gid()));
        if owner.is_some() || group.is_some() {
            chown(new, owner, group)?;
        }
    }
    // Before the ordinary rights, which can change with it.
    crate::rights::copy_list(new, old)?;
    let rights = fs::metadata(old)?.permissions();
    if fs::metadata(new)?.permissions() == rights {
        return Ok(());
    }
    fs::set_permissions(new, rights)
}

/// Only the owner can open this file, which this process made. `false` when
/// this disk cannot do that.
fn private(file: &Path) -> std::io::Result<bool> {
    match crate::rights::only_owner(file) {
        // An owner may always change the rights, so this disk has none.
        Err(error) if cfg!(unix) && error.kind() == ErrorKind::PermissionDenied => Ok(false),
        done => done,
    }
}

/// Gives a file another name, but never the name of another file. On Windows
/// that makes it an ordinary file; `rights` are for afterwards.
fn rename(from: &Path, to: &Path, rights: Option<&fs::Permissions>) -> std::io::Result<()> {
    // Another program can take a name at any moment, but this stays the same
    // file.
    #[cfg(windows)]
    let (handle, own) = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        let handle = OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .open(from)?;
        (handle, fs::metadata(from)?.permissions())
    };
    #[cfg(not(windows))]
    let _ = rights;
    let mut file = TempPath::try_from_path(from)?;
    // It is not a temporary file at all.
    file.disable_cleanup(true);
    let done = file.persist_noclobber(to).map_err(|error| error.error);
    #[cfg(windows)]
    if let Some(rights) = if done.is_ok() { rights } else { Some(&own) } {
        let _ = handle.set_permissions(rights.clone());
    }
    done
}

/// Gives a file the name that it should have, or the first one like that which
/// is free.
fn give(file: &Path, wanted: &Path, rights: &fs::Permissions) -> std::io::Result<PathBuf> {
    let mut free = wanted.to_owned();
    loop {
        match rename(file, &free, Some(rights)) {
            Ok(()) => return Ok(free),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => free = free_path(wanted),
            Err(error) => return Err(error),
        }
    }
}

/// A file that was moved into a private folder, where no other program finds
/// it. What must not go away gets a name outside of it again.
struct Aside<'a> {
    folder: &'a mut TempDir,
    file: PathBuf,
    from: &'a Path,
    rights: fs::Permissions,
}

impl<'a> Aside<'a> {
    fn new(file: &'a Path, folder: &'a mut TempDir) -> std::io::Result<Self> {
        let rights = fs::metadata(file)?.permissions();
        // The files from the video are in the same folder.
        let place = tempfile::Builder::new()
            .prefix("old-")
            .tempdir_in(folder.path())?
            .keep();
        let aside = place.join(file.file_name().unwrap_or_default());
        rename(file, &aside, None)?;
        Ok(Self {
            folder,
            file: aside,
            from: file,
            rights,
        })
    }

    /// Puts it back, and says so when another file has its name now. Gives
    /// the place where it is.
    fn back(self) -> PathBuf {
        let place = give(&self.file, self.from, &self.rights).unwrap_or_else(|_| {
            self.folder.disable_cleanup(true);
            self.file.clone()
        });
        if place != self.from {
            eprintln!(
                "Warning: there is another file with the name {} now; the one that was there before is {}.",
                self.from.display(),
                place.display()
            );
        }
        place
    }
}

/// Lets the new video and the old one change places. The old one goes to the
/// private `folder` first, so whatever another program does in the meantime,
/// only the video that is known to be in the new one goes away. Otherwise it
/// gets another name, which this gives.
fn swap(
    new: &Path,
    old: &Path,
    before: &Before,
    folder: &mut TempDir,
    check: Check,
) -> std::io::Result<Option<PathBuf>> {
    let aside = Aside::new(old, folder)?;
    let moved = match state(&aside.file) {
        // Its rights can have changed until it was moved.
        Ok(now) if now == before.state => {
            same_rights(new, &aside.file).and_then(|()| rename(new, old, Some(&aside.rights)))
        }
        _ => Err(std::io::Error::other(CHANGED)),
    };
    if let Err(error) = moved {
        aside.back();
        return Err(error);
    }
    // Reading everything takes a while, so the new one has its place already.
    // Cancelling is too late then, but it keeps the old one.
    if before.is_same(&aside.file, check) && fs::remove_file(&aside.file).is_ok() {
        return Ok(None);
    }
    Ok(Some(aside.back()))
}

/// Removes a video that this process made and that is not good. Says no when
/// that is impossible, or when it is another file by now.
pub fn discard(video: &Path, made: &Before) -> bool {
    let Ok(mut folder) = private_folder(parent(video)) else {
        return false;
    };
    let Ok(aside) = Aside::new(video, &mut folder) else {
        return false;
    };
    if made.is_same(&aside.file, worker::check) && fs::remove_file(&aside.file).is_ok() {
        return true;
    }
    aside.back();
    false
}

/// Puts the new video in the place of the old one. When that is impossible,
/// both stay, and the new one gets another name. That also happens when it is
/// not sure that this process is `alone`. Gives the place of the new one, and
/// of the old one when that had to get another name.
fn replace(
    new: &Path,
    old: &Path,
    before: &Before,
    alone: bool,
    folder: &mut TempDir,
) -> Result<(PathBuf, Option<PathBuf>)> {
    let file = OpenOptions::new().write(true).open(new)?;
    // It must be on the disk before the old one goes away.
    file.sync_all().context("could not save the new video")?;
    drop(file);
    let replaced = match state(old) {
        Ok(_) if !alone => Err(std::io::Error::other(
            "this disk does not tell whether another program works on it",
        )),
        Ok(now) if now == before.state => {
            // Before the new one has its name: after that, another program
            // can put its own file there.
            same_rights(new, old).and_then(|()| swap(new, old, before, folder, worker::check))
        }
        Ok(_) => Err(std::io::Error::other(CHANGED)),
        Err(error) => Err(std::io::Error::other(format!("{error:#}"))),
    };
    let (place, kept) = match replaced {
        Ok(kept) => (old.to_owned(), kept),
        Err(error) => {
            // The old one can be another file by now, or have rights that the
            // new one cannot get.
            let same =
                state(old).is_ok_and(|now| now == before.state) && same_rights(new, old).is_ok();
            let who = if same {
                String::new()
            } else if private(new).context("the new video could not be kept private, so it was removed; the old one is unchanged")? {
                format!(", which {} can open", crate::rights::WHO)
            } else {
                "; this disk does not keep other users out, so they may be able to open it".to_owned()
            };
            let free = place(new, || free_path(old))?;
            eprintln!(
                "Warning: {} could not be replaced ({error}), so it is unchanged. The new video with all files is {}{who}.",
                old.display(),
                free.display(),
            );
            (free, None)
        }
    };
    #[cfg(unix)]
    if let Ok(folder) = fs::File::open(parent(&place)) {
        let _ = folder.sync_all();
    }
    Ok((place, kept))
}

/// Gives a video the first name that nobody else takes in the meantime.
fn place(new: &Path, mut choose: impl FnMut() -> PathBuf) -> Result<PathBuf> {
    let mut file = TempPath::try_from_path(new)?;
    loop {
        let free = choose();
        match file.persist_noclobber(&free) {
            Ok(()) => return Ok(free),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => file = error.path,
            Err(error) => {
                return Err(error.error).context("could not give the new video its place");
            }
        }
    }
}

impl Making<'_> {
    /// The settings of a new video of the same kind as the old one.
    fn like(&self, found: Found, video: &Path, sealed: bool) -> Result<Self> {
        let mut settings = self.settings.clone();
        let hidden = matches!(
            found,
            Found::Stealth { .. } | Found::Online { plain: false, .. }
        );
        ensure!(
            !hidden || self.layer.is_some(),
            "the files in {} are hidden in a background video; give that background again with --stealth",
            video.display()
        );
        if settings.cells.is_none() {
            match found {
                Found::Cells => settings.cells = Some(true),
                // Only options of this command change the kind, not the
                // configuration file.
                Found::Compact => {
                    settings.cells = Some(settings.cells(&Config::default(), Gpu::Auto));
                }
                _ => {}
            }
        }
        let modern = matches!(found, Found::Stealth { .. } | Found::Online { .. });
        if settings.h264.is_none() && modern && describe(self.tools, video)?.codec == "h264" {
            settings.h264 = Some(true);
        }
        let layer = self.layer.map(|mut layer| {
            match found {
                Found::Stealth { dense, intensity } if layer.block.is_none() => {
                    layer.dense |= dense;
                    layer.intensity = layer.intensity.or(intensity);
                }
                Found::Online {
                    plain: false,
                    intensity,
                } => layer.intensity = layer.intensity.or(Some(intensity)),
                _ => {}
            }
            layer
        });
        Ok(Making {
            layer,
            online: self.online || matches!(found, Found::Online { .. }),
            no_password: !sealed && !self.password.is_given(),
            settings,
            ..*self
        })
    }

    /// Adds files and folders to a video.
    pub fn add(&self, inputs: &[PathBuf], video: &Path) -> Result<()> {
        // A link stays a link.
        let video = &fs::canonicalize(video)
            .with_context(|| format!("could not find the video {}", video.display()))?;
        ensure!(
            !inputs.iter().any(|input| same_file(input, video)),
            "a video cannot be added to itself"
        );
        // Another process that adds something must not work on the same video.
        let turn = Turn::wait(video)?;
        let before = Before::new(video)?;
        details::step("Looking what is in the video");
        let (found, inside) = look(self, video)?;
        report::clear();
        ensure!(
            inside.part.is_none(),
            "this is one part of a file in several videos; nothing can be added to that. Restore all of them, and make new videos with everything"
        );
        let job = self.like(found, video, inside.sealed)?;
        // Before the long work starts.
        let new = package::Files::collect(inputs, video)?;
        new.fit(&inside.items)?;

        let mut folder = closed_folder(parent(video))?;
        if inside.sealed && !crate::rights::is_closed(folder.path())? {
            eprintln!(
                "Warning: this disk does not keep other users out, like most USB sticks. Until this is ready, everybody who can open the disk can read the files in the video without the password."
            );
        }
        details::step("Taking the files out of the video");
        eprintln!("Taking the files out of {}...", video.display());
        let restoring = Restoring {
            password: job.password,
            options: DecodeOptions::default(),
            goal: Goal::Restore {
                output: folder.path(),
                restore_name: false,
                only: &[],
            },
            found: OnceLock::new(),
        };
        let restored = decode(job.tools, video, &restoring)?;
        before.ensure_same(video, inside.sealed, restored.sealed)?;
        let (Some(old), Some(name)) = (restored.path, restored.name) else {
            bail!("nothing can be added to this video, because it has no names in it");
        };
        worker::check()?;
        let package = if restored.package {
            Package::extend(name, &old, &inside.items, new)?
        } else {
            let stem = video.file_stem().unwrap_or("files".as_ref());
            Package::pair(stem.to_string_lossy().into_owned(), &old, name, new)?
        };
        let package = Arc::new(package);
        let source = Source {
            path: &old,
            package: Some(&package),
            part: None,
        };
        report::set("input", source.total()?);
        let made = tempfile::Builder::new()
            .prefix("new-")
            .tempdir_in(folder.path())?;
        let made = made.path().join(video.file_name().unwrap_or_default());
        let new = job.report(source, &made)?;
        let frames = new.frames;
        job.read_back(source, &made, new.seen)
            .context("the old video is unchanged")?;
        let (place, kept) = replace(&made, video, &before, turn.alone, &mut folder)?;
        details::file(details::Group::Output, &place);
        eprintln!("{} has {} now.", place.display(), package.count_text());
        worker::send("done", &[&worker::exact(&place)]);
        if let Some(kept) = kept {
            worker::send("done", &[&worker::exact(&kept)]);
        }
        self.tell(source, &place, Some(frames), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(new: &Path, old: &Path, before: &Before, alone: bool) -> Result<PathBuf> {
        let mut folder = private_folder(parent(old))?;
        Ok(replace(new, old, before, alone, &mut folder)?.0)
    }

    #[test]
    fn a_video_that_changed_in_the_meantime_is_never_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let (old, new) = (temp.path().join("v.mp4"), temp.path().join("new"));
        fs::write(&old, "old").unwrap();
        fs::write(&new, "new one").unwrap();
        let before = Before::new(&old).unwrap();
        fs::write(&old, "changed").unwrap();
        let place = put(&new, &old, &before, true).unwrap();
        assert_eq!(place, temp.path().join("v (2).mp4"));
        assert_eq!(fs::read(&old).unwrap(), b"changed");
        assert_eq!(fs::read(&place).unwrap(), b"new one");

        // Another program is faster.
        fs::write(&new, "newer").unwrap();
        let mut names = ["v.mp4", "v (2).mp4", "v (3).mp4"].map(|name| temp.path().join(name));
        names.reverse();
        let mut names = names.to_vec();
        let other = super::place(&new, || names.pop().unwrap()).unwrap();
        assert_eq!(other, temp.path().join("v (3).mp4"));
        assert_eq!(fs::read(&old).unwrap(), b"changed");
        assert_eq!(fs::read(&place).unwrap(), b"new one");
        assert_eq!(fs::read(&other).unwrap(), b"newer");

        fs::write(&new, "newer").unwrap();
        let now = Before::new(&old).unwrap();
        let other = put(&new, &old, &now, false).unwrap();
        assert_eq!(other, temp.path().join("v (4).mp4"));
        assert_eq!(fs::read(&old).unwrap(), b"changed");
        fs::write(&new, "newer").unwrap();
        assert_eq!(put(&new, &old, &now, true).unwrap(), old);
        assert_eq!(fs::read(&old).unwrap(), b"newer");
        assert!(!new.exists());
    }

    #[test]
    fn only_the_old_video_itself_goes_away() {
        let temp = tempfile::tempdir().unwrap();
        let [old, new, other] = ["v.mp4", "new", "v (2).mp4"].map(|name| temp.path().join(name));
        let write = |path: &Path, text: &str| fs::write(path, text).unwrap();
        let read = |path: &Path| fs::read_to_string(path).unwrap();
        let count = || fs::read_dir(temp.path()).unwrap().count();
        let folder = || private_folder(temp.path()).unwrap();
        write(&old, "old");
        let before = Before::new(&old).unwrap();

        // A newer video came just after the last look at the old one.
        write(&old, "newer");
        write(&new, "new one");
        assert!(swap(&new, &old, &before, &mut folder(), || Ok(())).is_err());
        assert_eq!((read(&old), read(&new)), ("newer".into(), "new one".into()));
        assert_eq!(count(), 2);

        // It came when the old one was gone for a moment.
        let mut place = folder();
        let aside = Aside::new(&old, &mut place).unwrap();
        assert!(!old.exists());
        write(&old, "newest");
        aside.back();
        drop(place);
        assert_eq!(
            (read(&old), read(&other)),
            ("newest".into(), "newer".into())
        );
        fs::remove_file(&other).unwrap();

        // It has the same size and date.
        let before = Before::new(&old).unwrap();
        write(&old, "NEWEST");
        let file = OpenOptions::new().write(true).open(&old).unwrap();
        file.set_modified(before.state.1.unwrap()).unwrap();
        drop(file);
        assert_eq!(state(&old).unwrap(), before.state);
        assert_eq!(put(&new, &old, &before, true).unwrap(), old);
        assert_eq!(
            (read(&old), read(&other)),
            ("new one".into(), "NEWEST".into())
        );
        assert_eq!(count(), 2);

        // Nothing stays of a video that did not change.
        write(&new, "last");
        let before = Before::new(&old).unwrap();
        assert_eq!(put(&new, &old, &before, true).unwrap(), old);
        assert_eq!((read(&old), read(&other)), ("last".into(), "NEWEST".into()));
        assert_eq!(count(), 2);

        // Cancelled when the new one has its place already.
        fs::remove_file(&other).unwrap();
        write(&new, "too late");
        let before = Before::new(&old).unwrap();
        let cancelled = || Err(std::io::Error::other("cancelled"));
        let kept = swap(&new, &old, &before, &mut folder(), cancelled).unwrap();
        assert_eq!(kept.as_ref(), Some(&other));
        assert_eq!(
            (read(&old), read(&other)),
            ("too late".into(), "last".into())
        );
        assert_eq!(count(), 2);
    }

    #[test]
    fn nothing_is_added_when_another_video_came() {
        let temp = tempfile::tempdir().unwrap();
        let video = temp.path().join("v.mp4");
        fs::write(&video, "old").unwrap();
        let before = Before::new(&video).unwrap();
        for sealed in [false, true] {
            assert!(before.ensure_same(&video, sealed, sealed).is_ok());
            assert!(before.ensure_same(&video, sealed, !sealed).is_err());
        }
        fs::write(&video, "other").unwrap();
        let error = before.ensure_same(&video, false, false).unwrap_err();
        assert!(error.to_string().contains(CHANGED), "{error:#}");
    }

    #[test]
    fn only_its_own_wrong_video_is_removed() {
        let temp = tempfile::tempdir().unwrap();
        let video = temp.path().join("v.mp4");
        fs::write(&video, "wrong").unwrap();
        let made = Before::new(&video).unwrap();
        // The size and the date can be the same.
        for text in ["from another program", "other"] {
            fs::write(&video, text).unwrap();
            let file = OpenOptions::new().write(true).open(&video).unwrap();
            file.set_modified(made.state.1.unwrap()).unwrap();
            drop(file);
            assert!(!discard(&video, &made));
            assert_eq!(fs::read_to_string(&video).unwrap(), text);
        }
        assert!(discard(&video, &Before::new(&video).unwrap()));
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        assert!(!discard(&video, &made));
    }

    #[cfg(unix)]
    #[test]
    fn the_new_video_is_for_the_same_group() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
        let temp = tempfile::tempdir().unwrap();
        let (new, old) = (temp.path().join("new"), temp.path().join("old"));
        fs::write(&new, "new").unwrap();
        fs::write(&old, "old").unwrap();
        fs::set_permissions(&old, fs::Permissions::from_mode(0o640)).unwrap();
        let mut groups = [0; 64];
        // SAFETY: there is room for as many groups as this says.
        let count = unsafe { libc::getgroups(64, groups.as_mut_ptr()) };
        // The last one is only for an administrator.
        let mut groups = groups[..count.max(0) as usize].to_vec();
        groups.push(1);
        let usual = fs::metadata(&new).unwrap().gid();
        let given = groups
            .into_iter()
            .any(|group| group != usual && chown(&old, None, Some(group)).is_ok());
        if !given {
            eprintln!("this user has no other group to test with");
        }
        same_rights(&new, &old).unwrap();
        let (new, old) = (fs::metadata(new).unwrap(), fs::metadata(old).unwrap());
        assert_eq!((new.uid(), new.gid()), (old.uid(), old.gid()));
        assert_eq!(new.mode(), old.mode());
        assert_eq!(new.gid() != usual, given);
    }

    #[test]
    fn another_video_that_took_the_name_is_not_its_own() {
        let temp = tempfile::tempdir().unwrap();
        let video = temp.path().join("v.mp4");
        fs::write(&video, "made here").unwrap();
        let made = crate::parts::Seen::new(&video).unwrap();
        assert!(Before::of_new(&video, &made).unwrap().is_some());
        // Before anybody looked at it, and with the same size and date.
        let other = temp.path().join("other");
        fs::write(&other, "elsewhere").unwrap();
        let file = OpenOptions::new().write(true).open(&other).unwrap();
        file.set_modified(state(&video).unwrap().1.unwrap())
            .unwrap();
        drop(file);
        fs::rename(&video, temp.path().join("away")).unwrap();
        fs::rename(&other, &video).unwrap();
        assert!(Before::of_new(&video, &made).unwrap().is_none());
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn a_video_that_is_still_open_for_writing_stays() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let [old, new, other] = ["v.mp4", "new", "v (2).mp4"].map(|name| temp.path().join(name));
        fs::write(&old, "old").unwrap();
        fs::write(&new, "new one").unwrap();
        let before = Before::new(&old).unwrap();
        // Reading is no problem.
        let reader = fs::File::open(&old).unwrap();
        assert!(!stays_open(&old));
        let mut writer = OpenOptions::new().append(true).open(&old).unwrap();
        assert!(stays_open(&old));
        let mut folder = private_folder(temp.path()).unwrap();
        let places = replace(&new, &old, &before, true, &mut folder).unwrap();
        assert_eq!(places, (old.clone(), Some(other.clone())));
        drop(folder);
        writer.write_all(b" and late").unwrap();
        drop((reader, writer));
        assert!(!stays_open(&other));
        assert_eq!(fs::read(&old).unwrap(), b"new one");
        assert_eq!(fs::read(&other).unwrap(), b"old and late");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_video_stays_when_the_system_does_not_tell_who_writes_in_it() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        // There are no leases for folders, just like on some disks.
        assert!(being_written(temp.path()));
        assert!(being_written(&temp.path().join("none")));
        // A file that this user can read, but that belongs to another one.
        let file = Path::new("/etc/passwd");
        // SAFETY: this only gives a number.
        let user = unsafe { libc::geteuid() };
        if user != 0 && fs::metadata(file).is_ok_and(|about| about.uid() != user) {
            assert!(being_written(file));
        }
    }

    #[test]
    fn a_video_stays_read_only() {
        let temp = tempfile::tempdir().unwrap();
        let (old, new) = (temp.path().join("v.mp4"), temp.path().join("new"));
        let read_only = |path: &Path| fs::metadata(path).unwrap().permissions().readonly();
        fs::write(&old, "old").unwrap();
        fs::write(&new, "new one").unwrap();
        let ordinary = fs::metadata(&old).unwrap().permissions();
        let mut rights = ordinary.clone();
        rights.set_readonly(true);
        fs::set_permissions(&old, rights).unwrap();
        let before = Before::new(&old).unwrap();
        let mut folder = private_folder(temp.path()).unwrap();
        Aside::new(&old, &mut folder).unwrap().back();
        assert!(read_only(&old));
        drop(folder);
        assert_eq!(put(&new, &old, &before, true).unwrap(), old);
        assert!(read_only(&old));
        assert_eq!(fs::read(&old).unwrap(), b"new one");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        // Windows cannot remove the folder otherwise.
        fs::set_permissions(&old, ordinary).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_new_video_has_the_rights_of_the_old_one() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let (old, new) = (temp.path().join("v.mp4"), temp.path().join("new"));
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        fs::write(&old, "old").unwrap();
        for wanted in [0o600, 0o640, 0o644] {
            fs::write(&new, "new one").unwrap();
            fs::set_permissions(&old, fs::Permissions::from_mode(wanted)).unwrap();
            // They are right before the video gets its name.
            same_rights(&new, &old).unwrap();
            assert_eq!(mode(&new), wanted);
            fs::set_permissions(&new, fs::Permissions::from_mode(0o666)).unwrap();
            let before = Before::new(&old).unwrap();
            assert_eq!(put(&new, &old, &before, true).unwrap(), old);
            assert_eq!(mode(&old), wanted);
        }

        // They change at the last moment.
        fs::write(&new, "new one").unwrap();
        same_rights(&new, &old).unwrap();
        let before = Before::new(&old).unwrap();
        fs::set_permissions(&old, fs::Permissions::from_mode(0o600)).unwrap();
        let mut folder = private_folder(temp.path()).unwrap();
        let kept = swap(&new, &old, &before, &mut folder, || Ok(())).unwrap();
        assert_eq!((kept, mode(&old)), (None, 0o600));

        // It is not replaced, but still the same video.
        fs::set_permissions(&old, fs::Permissions::from_mode(0o640)).unwrap();
        let before = Before::new(&old).unwrap();
        fs::write(&new, "new one").unwrap();
        assert_eq!(mode(&put(&new, &old, &before, false).unwrap()), 0o640);
        // Nobody knows whose rights these are.
        fs::write(&new, "new one").unwrap();
        fs::write(&old, "another video").unwrap();
        fs::set_permissions(&old, fs::Permissions::from_mode(0o644)).unwrap();
        let place = put(&new, &old, &before, true).unwrap();
        assert_ne!(place, old);
        assert_eq!(mode(&place), 0o600);
    }
}
