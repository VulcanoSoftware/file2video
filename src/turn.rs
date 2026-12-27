//! Lets two processes that want to write the same video do that one by one.
//!
//! A hidden file next to the video is locked for as long as the work lasts.
//! The system releases it when a process stops, whatever the reason is.

use crate::{details, parent, worker};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The video belongs to this process until this is dropped.
pub struct Turn {
    _file: File,
    #[cfg(unix)]
    path: PathBuf,
    /// Whether the disk has locks. Otherwise nobody knows about others.
    pub alone: bool,
}

/// The name says nothing about the letters, because some systems see no
/// difference between upper and lower case. A long name still fits.
fn lock_path(video: &Path) -> PathBuf {
    let name = video.file_name().unwrap_or_default().to_string_lossy();
    let hash = Sha256::digest(name.to_lowercase().as_bytes());
    let short: String = hash[..8].iter().map(|byte| format!("{byte:02x}")).collect();
    parent(video).join(format!(".file2video-lock-{short}"))
}

/// The file and whether it is locked, or nothing when another process has it.
#[cfg(unix)]
fn take(path: &Path) -> io::Result<Option<(File, bool)>> {
    use std::fs::TryLockError;
    use std::os::unix::fs::MetadataExt;
    let mut options = OpenOptions::new();
    let file = options
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => return Ok(None),
        // This disk has no locks.
        Err(TryLockError::Error(_)) => return Ok(Some((file, false))),
        Ok(()) => {}
    }
    // The other process may have removed this file just before.
    let own = file.metadata()?;
    let same =
        std::fs::metadata(path).is_ok_and(|now| (now.dev(), now.ino()) == (own.dev(), own.ino()));
    Ok(same.then_some((file, true)))
}

/// Nobody else can open the file, and Windows removes it afterwards.
#[cfg(windows)]
fn take(path: &Path) -> io::Result<Option<(File, bool)>> {
    use std::os::windows::fs::OpenOptionsExt;
    const WRITE_AND_DELETE: u32 = 0x4000_0000 | 0x0001_0000;
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    const SHARING_VIOLATION: i32 = 32;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    options.access_mode(WRITE_AND_DELETE).share_mode(0);
    match options.custom_flags(DELETE_ON_CLOSE).open(path) {
        Ok(file) => Ok(Some((file, true))),
        Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => Ok(None),
        Err(error) => Err(error),
    }
}

impl Turn {
    /// Waits until no other process works on this video.
    pub fn wait(video: &Path) -> Result<Self> {
        let path = lock_path(video);
        let mut told = false;
        let mut refused = 0;
        loop {
            match take(&path) {
                Ok(Some((_file, alone))) => {
                    return Ok(Self {
                        _file,
                        #[cfg(unix)]
                        path,
                        alone,
                    });
                }
                Ok(None) => {
                    if !std::mem::replace(&mut told, true) {
                        details::step("Waiting for another file2video");
                        eprintln!(
                            "Waiting until another file2video is ready with {}...",
                            video.display()
                        );
                    }
                }
                // Windows says this while it removes the file.
                Err(error)
                    if cfg!(windows)
                        && error.kind() == io::ErrorKind::PermissionDenied
                        && refused < 20 =>
                {
                    refused += 1;
                }
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("could not write {}", path.display()));
                }
            }
            worker::check()?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(unix)]
impl Drop for Turn {
    fn drop(&mut self) {
        // While the lock is still there, so this is never the file of another.
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    #[test]
    fn only_one_works_on_a_video_at_a_time() {
        let temp = tempfile::tempdir().unwrap();
        let video = temp.path().join("a.mp4");
        let (busy, turns) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..5 {
                        let _turn = Turn::wait(&video).unwrap();
                        assert_eq!(busy.fetch_add(1, SeqCst), 0);
                        std::thread::sleep(Duration::from_millis(2));
                        busy.fetch_sub(1, SeqCst);
                        turns.fetch_add(1, SeqCst);
                    }
                });
            }
        });
        assert_eq!(turns.load(SeqCst), 20);
        // Another video never waits, and nothing stays.
        let turn = Turn::wait(&video).unwrap();
        assert!(turn.alone);
        drop(Turn::wait(&temp.path().join("b.mp4")).unwrap());
        drop(turn);
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
    }
}
