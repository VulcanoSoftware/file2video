//! Tells early that a disk is too full, instead of after hours of work.

use crate::video::size_text;
use anyhow::{Result, ensure};
use std::path::Path;

/// The bytes that this user can still write to the disk with this folder.
/// `None` when the system does not say.
#[cfg(unix)]
pub fn free(folder: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut about = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: the path ends with a zero, and there is room for the answer.
    let about = unsafe {
        if libc::statvfs(folder.as_ptr(), about.as_mut_ptr()) != 0 {
            return None;
        }
        about.assume_init()
    };
    // The types differ between systems.
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    let (blocks, size) = (about.f_bavail as u64, about.f_frsize as u64);
    // Some network disks and virtual disks do not know.
    (about.f_blocks > 0).then(|| blocks.saturating_mul(size))
}

#[cfg(windows)]
pub fn free(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            folder: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    // SAFETY: the path ends with a zero, and the last two answers are optional.
    let worked = unsafe {
        GetDiskFreeSpaceExW(
            folder.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (worked != 0).then_some(available)
}

/// Fails when `need` bytes for `what` cannot fit in this folder.
pub fn ensure(folder: &Path, need: u64, what: &str) -> Result<()> {
    if let Some(free) = free(folder) {
        check(folder, need, free, what)?;
    }
    Ok(())
}

fn check(folder: &Path, need: u64, free: u64, what: &str) -> Result<()> {
    ensure!(
        need <= free,
        "there is not enough free disk space in {}: {what} need about {}, and {} is free",
        folder.display(),
        size_text(need),
        size_text(free)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_noticed() {
        let folder = std::env::temp_dir();
        let free = free(&folder).expect("this system tells how much is free");
        assert!(free > 0);
        assert!(ensure(&folder, 1, "the files").is_ok());
        assert!(ensure(&folder, u64::MAX, "the files").is_err());
        assert!(check(&folder, 5, 5, "the files").is_ok());
        let error = check(&folder, 3 << 30, 1 << 20, "the files").unwrap_err();
        assert!(error.to_string().contains("not enough free disk space"));
        assert_eq!(super::free(Path::new("/does/not/exist")), None);
    }
}
