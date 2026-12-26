//! Shows the files of a video without restoring them for good.
//!
//! The files are unpacked and checked first, in a folder that only this user
//! can open. Reading straight from the video would only work for compact
//! videos with contents that are not compressed. On Windows the folder gets a
//! drive letter; elsewhere a real disk needs FUSE, and a folder does the same.
//! Everything goes away when it is closed. After a crash or a power cut the
//! next start does that.

use crate::{closed_folder, download, worker};
use anyhow::{Context, Result, ensure};
use std::fs::{self, File, OpenOptions};
use std::io::{IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Exists in every folder, and is locked for as long as somebody uses it.
/// Contains the drive letter.
const LOCK: &str = "lock";
const FILES: &str = "files";

static CLOSE: AtomicBool = AtomicBool::new(false);

fn place() -> PathBuf {
    download::cache_dir().join("open")
}

/// Cleaning up must never happen in another folder.
pub fn ensure_no_link(place: &Path) -> Result<()> {
    ensure!(
        !fs::symlink_metadata(place)?.is_symlink(),
        "{} is a link to another place; remove that link",
        place.display()
    );
    Ok(())
}

/// Restored files never go where another user can replace the folder. This
/// also looks at the cache, which has the folder in it.
#[cfg(unix)]
fn ensure_own(place: &Path) -> Result<()> {
    let chosen = std::env::var_os("FILE2VIDEO_CACHE").is_some();
    ensure_only_we_change(crate::parent(place), !chosen)?;
    ensure_no_link(place)?;
    ensure_only_we_change(place, true)
}

/// A folder that is `ours` is closed to others when that is possible.
#[cfg(unix)]
pub fn ensure_only_we_change(folder: &Path, ours: bool) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let about = fs::metadata(folder)?;
    // SAFETY: this only asks for a number.
    let own = about.uid() == unsafe { libc::geteuid() };
    let open = about.mode() & 0o022 != 0;
    #[cfg(target_os = "macos")]
    let open = open || crate::rights::list_allows_changes(folder)?;
    if own && open && ours {
        // Made by an earlier version, where new folders are open to a group,
        // or in a folder that gives such rights to what is in it.
        crate::rights::close_folder(folder)?;
        let rights = fs::Permissions::from_mode(about.mode() & 0o7755);
        fs::set_permissions(folder, rights)?;
        return Ok(());
    }
    ensure!(
        own && !open,
        "other users can change {}, so the files would not be safe there; make it a folder that only you can change, or choose another one with FILE2VIDEO_CACHE",
        folder.display()
    );
    Ok(())
}

/// Windows keeps the cache in the folder of the user.
#[cfg(not(unix))]
fn ensure_own(place: &Path) -> Result<()> {
    ensure_no_link(place)
}

/// Lets nobody else make or remove folders.
fn alone(place: &Path) -> Result<File> {
    let file = lock_file(&place.join(LOCK))?;
    file.lock()?;
    Ok(file)
}

fn lock_file(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("could not write {}", path.display()))
}

/// Removes what a process that was stopped left behind.
pub fn tidy() {
    // Windows does not tell whether others can change a folder that somebody
    // chose, so there it waits until a video is opened.
    if cfg!(windows) && std::env::var_os("FILE2VIDEO_CACHE").is_some() {
        return;
    }
    let place = place();
    if place.is_dir()
        && ensure_own(&place).is_ok()
        && let Ok(_alone) = alone(&place)
    {
        remove_unused(&place);
    }
}

/// Whether a folder is certainly from this program: it has such a name, and
/// nothing else in it.
fn is_ours(folder: &Path) -> bool {
    let name = folder.file_name().unwrap_or_default();
    let Ok(mut entries) = fs::read_dir(folder) else {
        return false;
    };
    name.to_string_lossy().starts_with(".file2video-")
        && entries.all(|entry| {
            entry.is_ok_and(|entry| entry.file_name() == LOCK || entry.file_name() == FILES)
        })
}

fn remove_unused(place: &Path) {
    for entry in fs::read_dir(place).into_iter().flatten().flatten() {
        let folder = entry.path();
        // Not a link to somewhere else.
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) || !is_ours(&folder) {
            continue;
        }
        let lock = folder.join(LOCK);
        if !lock.is_file() {
            // Nothing is in it when it was stopped before the lock was there.
            let _ = fs::remove_dir(&folder);
            continue;
        }
        let Ok(mut lock) = lock_file(&lock) else {
            continue;
        };
        if lock.try_lock().is_ok() {
            let mut letter = String::new();
            let _ = lock.read_to_string(&mut letter);
            if let Some(letter) = letter.chars().next() {
                letters::remove(letter, &folder);
            }
            drop(lock);
            let _ = remove(&folder);
        }
    }
}

fn remove(folder: &Path) -> std::io::Result<()> {
    protect(&folder.join(FILES), false)?;
    fs::remove_dir_all(folder)
}

/// Makes everything in a folder read-only, or no longer.
fn protect(path: &Path, protected: bool) -> std::io::Result<()> {
    let Ok(about) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    let folder = about.is_dir();
    if !folder && !about.is_file() {
        return Ok(());
    }
    let mut rights = about.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = rights.mode();
        rights.set_mode(match protected {
            true => mode & !0o222,
            false => mode | 0o200,
        });
    }
    // On Windows this means something else for a folder.
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    rights.set_readonly(protected && !folder);
    if !protected {
        fs::set_permissions(path, rights.clone())?;
    }
    if folder {
        for entry in fs::read_dir(path)? {
            protect(&entry?.path(), protected)?;
        }
    }
    if protected {
        fs::set_permissions(path, rights)?;
    }
    Ok(())
}

/// The files of a video, until this is dropped.
pub struct Disk {
    folder: PathBuf,
    lock: Option<File>,
    letter: Option<char>,
}

impl Disk {
    pub fn new() -> Result<Self> {
        let place = std::path::absolute(place())?;
        download::make_folder(&place)
            .with_context(|| format!("could not make the folder {}", place.display()))?;
        ensure_own(&place)?;
        let _alone = alone(&place)?;
        remove_unused(&place);
        let folder = closed_folder(&place)?;
        ensure!(
            crate::rights::is_closed(folder.path())?,
            "other users can read everything on the disk of {}, so the files would not be safe there; choose another folder with FILE2VIDEO_CACHE",
            place.display()
        );
        let lock = lock_file(&folder.path().join(LOCK))?;
        lock.lock()?;
        fs::create_dir(folder.path().join(FILES))?;
        Ok(Self {
            folder: folder.keep(),
            lock: Some(lock),
            letter: None,
        })
    }

    /// Where the files must be written.
    pub fn files(&self) -> PathBuf {
        self.folder.join(FILES)
    }

    /// Shows the files that were written, and says where.
    pub fn show(&mut self) -> Result<PathBuf> {
        // From the moment that somebody knows where the files are, closing
        // must remove them.
        if !worker::active() {
            listen();
        }
        let files = self.files();
        protect(&files, true)?;
        // A package is one folder.
        let mut root = files.clone();
        let entries = fs::read_dir(&files)?.collect::<std::io::Result<Vec<_>>>()?;
        if let [entry] = &entries[..]
            && entry.file_type()?.is_dir()
        {
            root = entry.path();
        }
        // Two processes must not choose the same letter.
        let _alone = alone(&place())?;
        // First on the disk, so the letter goes away whenever this stops.
        let mut note = |letter| {
            let Some(lock) = &mut self.lock else {
                return false;
            };
            lock.seek(SeekFrom::Start(0)).is_ok() && write!(lock, "{letter}").is_ok()
        };
        let Some(letter) = letters::add(&root, &mut note) else {
            return Ok(root);
        };
        self.letter = Some(letter);
        Ok(PathBuf::from(format!("{letter}:\\")))
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        if let Some(letter) = self.letter {
            letters::remove(letter, &self.folder);
        }
        // Windows does not remove a file that is open.
        self.lock = None;
        if let Err(error) = remove(&self.folder) {
            eprintln!(
                "Warning: could not remove {} ({error}). Close the programs that use the files; the next start of file2video tries again.",
                self.folder.display()
            );
        }
    }
}

/// Waits until somebody closes the disk: with the window, Enter or Ctrl+C.
pub fn wait() {
    if !worker::active() {
        std::thread::spawn(|| {
            let mut byte = [0];
            let count = std::io::stdin().read(&mut byte).unwrap_or(0);
            // A script without input stops this process when it is ready.
            if count > 0 || std::io::stdin().is_terminal() {
                CLOSE.store(true, Ordering::Relaxed);
            }
        });
    }
    while !worker::cancelled() && !CLOSE.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Cleans up when the system asks this process to stop.
#[cfg(unix)]
fn listen() {
    extern "C" fn stop(_: libc::c_int) {
        CLOSE.store(true, Ordering::Relaxed);
    }
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only changes an atomic value.
        unsafe { libc::signal(signal, stop as *const () as libc::sighandler_t) };
    }
}

#[cfg(windows)]
fn listen() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    }
    extern "system" fn stop(kind: u32) -> i32 {
        CLOSE.store(true, Ordering::Relaxed);
        // After Ctrl+C and Ctrl+Break the process goes on. In the other cases
        // it ends as soon as this returns, or after some seconds.
        if kind > 1 {
            std::thread::sleep(Duration::from_secs(10));
        }
        1
    }
    // SAFETY: the handler has the right type, and exists forever.
    unsafe { SetConsoleCtrlHandler(stop, 1) };
}

#[cfg(windows)]
mod letters {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
        fn DefineDosDeviceW(flags: u32, name: *const u16, target: *const u16) -> i32;
        fn QueryDosDeviceW(name: *const u16, target: *mut u16, size: u32) -> u32;
    }
    const REMOVE: u32 = 2;
    const EXACT: u32 = 4;

    fn name(letter: char) -> Vec<u16> {
        format!("{letter}:\0").encode_utf16().collect()
    }

    fn define(flags: u32, letter: char, folder: &Path) -> bool {
        let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: both texts end with a zero.
        unsafe { DefineDosDeviceW(flags, name(letter).as_ptr(), folder.as_ptr()) != 0 }
    }

    /// Gives a folder a drive letter, after a `note` of it was made.
    pub fn add(folder: &Path, note: &mut dyn FnMut(char) -> bool) -> Option<char> {
        // SAFETY: this only asks something.
        let used = unsafe { GetLogicalDrives() };
        let letters = ('D'..='Z').rev();
        let mut free = letters.filter(|&letter| used >> (letter as u32 - 'A' as u32) & 1 == 0);
        free.find(|&letter| note(letter) && define(0, letter, folder))
    }

    /// The folder behind a letter.
    fn target(letter: char) -> Option<PathBuf> {
        let mut text = vec![0; 32768];
        // SAFETY: there is room for `text.len()` characters.
        let count =
            unsafe { QueryDosDeviceW(name(letter).as_ptr(), text.as_mut_ptr(), text.len() as u32) };
        let text = &text[..count as usize];
        let end = text.iter().position(|&letter| letter == 0)?;
        let text = String::from_utf16(&text[..end]).ok()?;
        text.strip_prefix(r"\??\").map(PathBuf::from)
    }

    /// Takes the letter away, if it is for something in `folder`.
    pub fn remove(letter: char, folder: &Path) {
        if letter.is_ascii_uppercase()
            && let Some(target) = target(letter)
            && target.starts_with(folder)
        {
            define(REMOVE | EXACT, letter, &target);
        }
    }
}

#[cfg(not(windows))]
mod letters {
    use std::path::Path;

    pub fn add(_: &Path, _: &mut dyn FnMut(char) -> bool) -> Option<char> {
        None
    }

    pub fn remove(_: char, _: &Path) {}
}
