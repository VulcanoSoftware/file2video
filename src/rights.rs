//! Gives a file the same access control list as another one: the names of who
//! may and may not open it, next to the ordinary rights.

#[cfg(unix)]
use std::io::Error;
use std::io::Result;
use std::path::Path;

/// `new` gets the list of `old`, also when that is no list at all. Disks
/// without such lists are fine.
#[cfg(target_os = "linux")]
pub fn copy_list(new: &Path, old: &Path) -> Result<()> {
    const NAME: &std::ffi::CStr = c"system.posix_acl_access";
    let (new, old) = (text(new)?, text(old)?);
    // This is what Linux allows at most.
    let mut list = vec![0_u8; 1 << 16];
    // SAFETY: the names are valid strings, and there is room for the list.
    let size = unsafe {
        libc::getxattr(
            old.as_ptr(),
            NAME.as_ptr(),
            list.as_mut_ptr().cast(),
            list.len(),
        )
    };
    let done = if let Ok(size) = usize::try_from(size) {
        // SAFETY: as above, and the list has this size.
        unsafe { libc::setxattr(new.as_ptr(), NAME.as_ptr(), list.as_ptr().cast(), size, 0) }
    } else {
        unless(&[libc::ENODATA, libc::EOPNOTSUPP])?;
        // The folder can give one to every new file.
        // SAFETY: the names are valid strings.
        match unsafe { libc::removexattr(new.as_ptr(), NAME.as_ptr()) } {
            0 => 0,
            _ => return unless(&[libc::ENODATA, libc::EOPNOTSUPP]),
        }
    };
    if done == 0 {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
pub fn copy_list(new: &Path, old: &Path) -> Result<()> {
    let (new, old) = (text(new)?, text(old)?);
    // SAFETY: the names are valid strings, and no state is needed.
    let done = unsafe {
        libc::copyfile(
            old.as_ptr(),
            new.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_ACL,
        )
    };
    if done == 0 {
        Ok(())
    } else {
        unless(&[libc::ENOTSUP])
    }
}

#[cfg(unix)]
fn text(path: &Path) -> Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    Ok(std::ffi::CString::new(path.as_os_str().as_bytes())?)
}

/// The last problem, but not when it is one of these.
#[cfg(unix)]
fn unless(fine: &[i32]) -> Result<()> {
    let error = Error::last_os_error();
    match error.raw_os_error() {
        Some(code) if fine.contains(&code) => Ok(()),
        _ => Err(error),
    }
}

#[cfg(windows)]
pub fn copy_list(new: &Path, old: &Path) -> Result<()> {
    let Some(then) = windows::List::of(old)? else {
        return Ok(());
    };
    // Usually both only have what the folder gives them.
    if windows::List::of(new)?.is_some_and(|now| now.is_same(&then)) {
        return Ok(());
    }
    then.give(new)
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::io::{Error, Result};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::null_mut;

    const FILE: i32 = 1;
    const LIST: u32 = 4;
    /// The folder has nothing to say about this file, or it has.
    const PROTECTED: u32 = 0x8000_0000;
    const UNPROTECTED: u32 = 0x2000_0000;
    const IS_PROTECTED: u16 = 0x1000;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetNamedSecurityInfoW(
            name: *const u16,
            kind: i32,
            what: u32,
            owner: *mut *mut c_void,
            group: *mut *mut c_void,
            list: *mut *mut c_void,
            audit: *mut *mut c_void,
            all: *mut *mut c_void,
        ) -> u32;
        fn SetNamedSecurityInfoW(
            name: *const u16,
            kind: i32,
            what: u32,
            owner: *mut c_void,
            group: *mut c_void,
            list: *mut c_void,
            audit: *mut c_void,
        ) -> u32;
        fn GetSecurityDescriptorControl(
            all: *mut c_void,
            control: *mut u16,
            revision: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    /// The access control list of a file.
    pub struct List {
        /// Everything together; the list is a part of it.
        all: *mut c_void,
        list: *mut c_void,
        protected: bool,
    }

    impl List {
        /// `None` when this disk does not have them.
        pub fn of(path: &Path) -> Result<Option<Self>> {
            const INVALID_FUNCTION: u32 = 1;
            const NOT_SUPPORTED: u32 = 50;
            let path = wide(path);
            let mut found = Self {
                all: null_mut(),
                list: null_mut(),
                protected: false,
            };
            // SAFETY: the name ends with a zero, and the rest may be left out.
            let problem = unsafe {
                GetNamedSecurityInfoW(
                    path.as_ptr(),
                    FILE,
                    LIST,
                    null_mut(),
                    null_mut(),
                    &mut found.list,
                    null_mut(),
                    &mut found.all,
                )
            };
            match problem {
                0 => {}
                INVALID_FUNCTION | NOT_SUPPORTED => return Ok(None),
                problem => return Err(Error::from_raw_os_error(problem as i32)),
            }
            let (mut control, mut revision) = (0, 0);
            // SAFETY: Windows just gave this.
            if unsafe { GetSecurityDescriptorControl(found.all, &mut control, &mut revision) } == 0
            {
                return Err(Error::last_os_error());
            }
            found.protected = control & IS_PROTECTED != 0;
            Ok(Some(found))
        }

        /// No list at all means that everybody may do everything.
        fn bytes(&self) -> Option<&[u8]> {
            if self.list.is_null() {
                return None;
            }
            // SAFETY: a list starts with a version of two bytes and its whole
            // size, and it stays there as long as this does.
            unsafe {
                let size = self.list.cast::<u16>().add(1).read_unaligned();
                Some(std::slice::from_raw_parts(self.list.cast(), size.into()))
            }
        }

        pub fn is_same(&self, other: &Self) -> bool {
            self.protected == other.protected && self.bytes() == other.bytes()
        }

        pub fn give(&self, path: &Path) -> Result<()> {
            let path = wide(path);
            let kind = if self.protected {
                PROTECTED
            } else {
                UNPROTECTED
            };
            // SAFETY: the name ends with a zero, and the list is valid.
            let problem = unsafe {
                SetNamedSecurityInfoW(
                    path.as_ptr(),
                    FILE,
                    LIST | kind,
                    null_mut(),
                    null_mut(),
                    self.list,
                    null_mut(),
                )
            };
            match problem {
                0 => Ok(()),
                problem => Err(Error::from_raw_os_error(problem as i32)),
            }
        }
    }

    impl Drop for List {
        fn drop(&mut self) {
            // SAFETY: Windows asks for this, and nobody uses it any more.
            unsafe { LocalFree(self.all) };
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn copy_list(_: &Path, _: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn files() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let (new, old) = (temp.path().join("new"), temp.path().join("old"));
        fs::write(&new, "new").unwrap();
        fs::write(&old, "old").unwrap();
        (temp, new, old)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_same_people_can_open_it() {
        const NAME: &std::ffi::CStr = c"system.posix_acl_access";
        let (_temp, new, old) = files();
        copy_list(&new, &old).unwrap();
        // The owner writes, one other user reads, and the group may not.
        let mut list = 2_u32.to_le_bytes().to_vec();
        for (kind, rights, who) in [
            (1_u16, 6_u16, u32::MAX),
            (2, 4, 12345),
            (4, 0, u32::MAX),
            (16, 4, u32::MAX),
            (32, 0, u32::MAX),
        ] {
            list.extend(kind.to_le_bytes());
            list.extend(rights.to_le_bytes());
            list.extend(who.to_le_bytes());
        }
        let set = |path: &Path| {
            let path = text(path).unwrap();
            // SAFETY: the names are valid strings, and the list has this size.
            unsafe {
                libc::setxattr(
                    path.as_ptr(),
                    NAME.as_ptr(),
                    list.as_ptr().cast(),
                    list.len(),
                    0,
                )
            }
        };
        let get = |path: &Path| {
            let path = text(path).unwrap();
            let mut found = vec![0_u8; 1000];
            // SAFETY: the names are valid strings, and there is room.
            let size = unsafe {
                libc::getxattr(
                    path.as_ptr(),
                    NAME.as_ptr(),
                    found.as_mut_ptr().cast(),
                    found.len(),
                )
            };
            found.truncate(usize::try_from(size).ok()?);
            Some(found)
        };
        if set(&old) != 0 {
            let error = Error::last_os_error();
            assert_eq!(error.raw_os_error(), Some(libc::EOPNOTSUPP), "{error}");
            eprintln!("this disk has no lists to test with");
            return;
        }
        copy_list(&new, &old).unwrap();
        assert_eq!(get(&new).unwrap(), list);
        // The other way around: a list that the old one did not have.
        fs::remove_file(&old).unwrap();
        fs::write(&old, "old").unwrap();
        copy_list(&new, &old).unwrap();
        assert_eq!(get(&new), None);
    }

    /// What a program of the system says about a file, without its name.
    #[cfg(any(target_os = "macos", windows))]
    fn told(program: &str, arguments: &[&str], path: &Path) -> String {
        let output = std::process::Command::new(program)
            .args(arguments)
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).replace(&path.display().to_string(), "")
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_same_people_can_open_it() {
        let (_temp, new, old) = files();
        // The first line is about the ordinary rights.
        let list = |path: &Path| {
            let text = told("ls", &["-le"], path);
            text.lines().skip(1).map(String::from).collect::<Vec<_>>()
        };
        copy_list(&new, &old).unwrap();
        assert!(list(&new).is_empty());
        // Not a group of this user, who must be able to read the old one.
        told("chmod", &["+a", "group:nobody deny read"], &old);
        copy_list(&new, &old).unwrap();
        assert!(!list(&new).is_empty());
        assert_eq!(list(&new), list(&old));
        told("chmod", &["-N"], &old);
        copy_list(&new, &old).unwrap();
        assert!(list(&new).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn the_same_people_can_open_it() {
        let (temp, new, old) = files();
        let list = |path: &Path| told("icacls", &[], path);
        let change = |path: &Path, arguments: &[&str]| {
            let output = std::process::Command::new("icacls")
                .arg(path)
                .args(arguments)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        copy_list(&new, &old).unwrap();
        assert_eq!(list(&new), list(&old));
        // New files get this from their folder.
        change(temp.path(), &["/grant", "*S-1-5-32-545:(OI)(CI)F"]);
        for path in [&new, &old] {
            fs::remove_file(path).unwrap();
            fs::write(path, "again").unwrap();
        }
        let usual = list(&old);
        assert!(usual.contains("(I)"), "{usual}");
        // One more person, and then only what is said about this file itself.
        change(&old, &["/grant", "*S-1-5-32-546:R"]);
        copy_list(&new, &old).unwrap();
        assert_ne!(list(&new), usual);
        assert_eq!(list(&new), list(&old));
        change(&old, &["/inheritance:d"]);
        change(&old, &["/remove", "*S-1-5-32-546"]);
        copy_list(&new, &old).unwrap();
        assert_eq!(list(&new), list(&old));
        assert_ne!(list(&new), usual);
    }

    #[test]
    fn a_file_that_is_gone_is_a_problem() {
        let (_temp, new, old) = files();
        fs::remove_file(&old).unwrap();
        assert!(copy_list(&new, &old).is_err());
    }
}
