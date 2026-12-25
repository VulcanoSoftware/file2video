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
    decode, describe, details, free_path, parent, private_folder, report, same_file, worker,
};
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;
use tempfile::TempPath;

const CHANGED: &str = "another program changed it in the meantime";

/// Changes when another program writes in the video.
fn state(video: &Path) -> Result<(u64, Option<SystemTime>)> {
    let about =
        fs::metadata(video).with_context(|| format!("could not read {}", video.display()))?;
    Ok((about.len(), about.modified().ok()))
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
    let rights = fs::metadata(old)?.permissions();
    if fs::metadata(new)?.permissions() == rights {
        return Ok(());
    }
    fs::set_permissions(new, rights)
}

/// Gives a file another name, but never the name of another file.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let rights = fs::metadata(from)?.permissions();
    let mut file = TempPath::try_from_path(from)?;
    // It is not a temporary file at all.
    file.disable_cleanup(true);
    file.persist_noclobber(to).map_err(|error| {
        // Windows made it an ordinary file before it tried.
        if cfg!(windows) {
            let _ = fs::set_permissions(from, rights);
        }
        error.error
    })
}

/// Lets the new video and the old one change places. The old one gets another
/// name first, so whatever another program does in the meantime, only the
/// video that is known to be in the new one goes away.
fn swap(new: &Path, old: &Path, before: (u64, Option<SystemTime>)) -> std::io::Result<()> {
    let aside = loop {
        let free = free_path(old);
        match rename(old, &free) {
            Ok(()) => break free,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    settle(new, old, &aside, before)
}

/// The second half of `swap`, when the old video is `aside`.
fn settle(
    new: &Path,
    old: &Path,
    aside: &Path,
    before: (u64, Option<SystemTime>),
) -> std::io::Result<()> {
    let same = || state(aside).is_ok_and(|now| now == before);
    let moved = match same() {
        true => rename(new, old),
        false => Err(std::io::Error::other(CHANGED)),
    };
    if let Err(error) = moved {
        if rename(aside, old).is_err() {
            eprintln!(
                "Warning: another program made a new {}; the video that was there is {} now.",
                old.display(),
                aside.display()
            );
        }
        return Err(error);
    }
    if !same() || fs::remove_file(aside).is_err() {
        eprintln!(
            "Warning: the old video could not be removed, or another program changed it; it is {} now.",
            aside.display()
        );
    }
    Ok(())
}

/// Puts the new video in the place of the old one. When that is impossible,
/// both stay, and the new one gets another name. That also happens when it is
/// not sure that this process is `alone`.
fn replace(
    new: &Path,
    old: &Path,
    before: (u64, Option<SystemTime>),
    alone: bool,
) -> Result<PathBuf> {
    let file = OpenOptions::new().write(true).open(new)?;
    // It must be on the disk before the old one goes away.
    file.sync_all().context("could not save the new video")?;
    drop(file);
    let replaced = match state(old) {
        Ok(_) if !alone => Err(std::io::Error::other(
            "this disk does not tell whether another program works on it",
        )),
        Ok(now) if now == before => {
            // Before the new one has its name: after that, another program
            // can put its own file there.
            same_rights(new, old).and_then(|()| swap(new, old, before))
        }
        Ok(_) => Err(std::io::Error::other(CHANGED)),
        Err(error) => Err(std::io::Error::other(format!("{error:#}"))),
    };
    let place = match replaced {
        Ok(()) => old.to_owned(),
        Err(error) => {
            let free = place(new, || free_path(old))?;
            eprintln!(
                "Warning: {} could not be replaced ({error}), so it is unchanged. The new video with all files is {}.",
                old.display(),
                free.display()
            );
            free
        }
    };
    #[cfg(unix)]
    if let Ok(folder) = fs::File::open(parent(&place)) {
        let _ = folder.sync_all();
    }
    Ok(place)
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
        let before = state(video)?;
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

        let folder = private_folder(parent(video))?;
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
        let frames = job.report(source, &made)?;
        job.read_back(source, &made)
            .context("the old video is unchanged")?;
        let place = replace(&made, video, before, turn.alone)?;
        details::file(details::Group::Output, &place);
        eprintln!("{} has {} now.", place.display(), package.count_text());
        worker::send("done", &[&place.display()]);
        self.tell(source, &place, Some(frames), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_that_changed_in_the_meantime_is_never_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let (old, new) = (temp.path().join("v.mp4"), temp.path().join("new"));
        fs::write(&old, "old").unwrap();
        fs::write(&new, "new one").unwrap();
        let before = state(&old).unwrap();
        fs::write(&old, "changed").unwrap();
        let place = replace(&new, &old, before, true).unwrap();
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
        let now = state(&old).unwrap();
        let other = replace(&new, &old, now, false).unwrap();
        assert_eq!(other, temp.path().join("v (4).mp4"));
        assert_eq!(fs::read(&old).unwrap(), b"changed");
        fs::write(&new, "newer").unwrap();
        assert_eq!(replace(&new, &old, now, true).unwrap(), old);
        assert_eq!(fs::read(&old).unwrap(), b"newer");
        assert!(!new.exists());
    }

    #[test]
    fn only_the_old_video_itself_goes_away() {
        let temp = tempfile::tempdir().unwrap();
        let [old, new, aside] = ["v.mp4", "new", "v (2).mp4"].map(|name| temp.path().join(name));
        let write = |path: &Path, text: &str| fs::write(path, text).unwrap();
        let read = |path: &Path| fs::read_to_string(path).unwrap();
        write(&old, "old");
        let before = state(&old).unwrap();

        // A newer video came just after the last look at the old one.
        write(&old, "newer");
        write(&new, "new one");
        assert!(swap(&new, &old, before).is_err());
        assert_eq!((read(&old), read(&new)), ("newer".into(), "new one".into()));
        assert!(!aside.exists());

        // It came when the old one had its other name.
        let before = state(&old).unwrap();
        fs::rename(&old, &aside).unwrap();
        write(&old, "newest");
        assert!(settle(&new, &old, &aside, before).is_err());
        assert_eq!(
            (read(&old), read(&aside)),
            ("newest".into(), "newer".into())
        );
        assert_eq!(read(&new), "new one");

        // Another name that is taken stays as it is.
        let before = state(&old).unwrap();
        swap(&new, &old, before).unwrap();
        assert_eq!(
            (read(&old), read(&aside)),
            ("new one".into(), "newer".into())
        );
        assert!(!new.exists());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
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
            let before = state(&old).unwrap();
            assert_eq!(replace(&new, &old, before, true).unwrap(), old);
            assert_eq!(mode(&old), wanted);
        }
    }
}
