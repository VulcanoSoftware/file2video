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
    let then = macos::List::of(old)?;
    if then.is_none() && macos::List::of(new)?.is_none() {
        return Ok(());
    }
    macos::give(new, then)
}

/// `copyfile` keeps what the new file got from its folder, so this replaces the
/// whole list.
#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_char, c_int, c_uint, c_void};
    use std::io::{Error, Result};
    use std::path::Path;

    const EXTENDED: c_uint = 0x100;

    unsafe extern "C" {
        fn acl_get_file(path: *const c_char, kind: c_uint) -> *mut c_void;
        fn acl_set_file(path: *const c_char, kind: c_uint, list: *mut c_void) -> c_int;
        fn acl_init(count: c_int) -> *mut c_void;
        fn acl_to_text(list: *mut c_void, size: *mut isize) -> *mut c_char;
        fn acl_free(list: *mut c_void) -> c_int;
    }

    /// The access control list of a file.
    pub struct List(*mut c_void);

    impl List {
        /// `None` when the file or the whole disk does not have one.
        pub fn of(path: &Path) -> Result<Option<Self>> {
            let name = super::text(path)?;
            // SAFETY: the name is a valid string.
            let list = unsafe { acl_get_file(name.as_ptr(), EXTENDED) };
            if list.is_null() {
                super::unless(&[libc::ENOENT, libc::ENOTSUP, libc::EOPNOTSUPP])?;
                // It says the same about a file that is not there.
                std::fs::metadata(path)?;
                return Ok(None);
            }
            Ok(Some(Self(list)))
        }

        pub fn text(&self) -> Result<String> {
            // SAFETY: the list is valid, and the size may be left out.
            let text = unsafe { acl_to_text(self.0, std::ptr::null_mut()) };
            if text.is_null() {
                return Err(Error::last_os_error());
            }
            // SAFETY: this is a valid string, and nobody uses it afterwards.
            unsafe {
                let copy = std::ffi::CStr::from_ptr(text)
                    .to_string_lossy()
                    .into_owned();
                acl_free(text.cast());
                Ok(copy)
            }
        }
    }

    impl Drop for List {
        fn drop(&mut self) {
            // SAFETY: macOS gave this, and nobody uses it any more.
            unsafe { acl_free(self.0) };
        }
    }

    /// Without a list, nobody is named any more.
    pub fn give(path: &Path, list: Option<List>) -> Result<()> {
        let name = super::text(path)?;
        let list = match list {
            Some(list) => list,
            // SAFETY: this only makes an empty list.
            None => List(unsafe { acl_init(1) }),
        };
        if list.0.is_null() {
            return Err(Error::last_os_error());
        }
        // SAFETY: the name is a valid string, and so is the list.
        match unsafe { acl_set_file(name.as_ptr(), EXTENDED, list.0) } {
            0 => Ok(()),
            _ => Err(Error::last_os_error()),
        }
    }
}

/// Who can open what is closed for everybody else.
pub const WHO: &str = if cfg!(windows) {
    "only you, the system and administrators"
} else {
    "only you"
};

/// Only the owner can open the file from now on. `false` when this disk cannot
/// do that.
#[cfg(unix)]
pub fn only_owner(file: &Path) -> Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    #[cfg(target_os = "macos")]
    if macos::List::of(file)?.is_some() {
        macos::give(file, None)?;
    }
    // On Linux, this also takes the rights of everybody in the list.
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))?;
    Ok(std::fs::metadata(file)?.permissions().mode() & 0o077 == 0)
}

/// Only the owner can open the file from now on, next to the system and its
/// administrators. `false` when this disk cannot do that.
#[cfg(windows)]
pub fn only_owner(file: &Path) -> Result<bool> {
    let own = windows::List::of_owner(false)?;
    if windows::List::of(file)?.is_none() {
        return Ok(false);
    }
    own.give(file)?;
    Ok(windows::List::of(file)?.is_some_and(|list| list.is_same(&own)))
}

/// Takes away what a new folder got from the one that it is in, so also what
/// its files would get. The ordinary rights are up to who made it.
pub fn close_folder(folder: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    if macos::List::of(folder)?.is_some() {
        macos::give(folder, None)?;
    }
    #[cfg(windows)]
    if windows::List::of(folder)?.is_some() {
        windows::List::of_owner(true)?.give(folder)?;
    }
    // On Linux, the ordinary rights of the group are also a limit for
    // everybody in the list.
    let _ = folder;
    Ok(())
}

/// Whether only the owner can open a folder that was closed. Not every disk
/// has rights; most USB sticks do not.
pub fn is_closed(folder: &Path) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(std::fs::metadata(folder)?.permissions().mode() & 0o077 == 0)
    }
    #[cfg(windows)]
    {
        // Windows can also make up an answer for a disk without lists: that
        // everybody may do everything.
        let own = windows::List::of_owner(true)?;
        Ok(windows::List::of(folder)?.is_some_and(|list| list.is_same(&own)))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = folder;
        Ok(false)
    }
}

/// Whether the list lets somebody change what is in a folder, whatever the
/// ordinary rights say.
#[cfg(target_os = "macos")]
pub fn list_allows_changes(folder: &Path) -> Result<bool> {
    match macos::List::of(folder)? {
        Some(list) => Ok(allows_changes(&list.text()?)),
        None => Ok(false),
    }
}

/// Every line is like `group:UUID:staff:20:allow,inherited:read,delete_child`.
#[cfg(any(target_os = "macos", test))]
fn allows_changes(list: &str) -> bool {
    const HARMLESS: [&str; 6] = [
        "read",
        "execute",
        "readattr",
        "readextattr",
        "readsecurity",
        "synchronize",
    ];
    list.lines()
        .filter(|line| !line.starts_with("!#acl"))
        .any(|line| {
            let mut fields = line.rsplit(':');
            let rights = fields.next().unwrap_or_default();
            let kind = fields.next().unwrap_or_default();
            // What is not understood is not safe.
            kind.split(',').next() != Some("deny")
                && !line.is_empty()
                && !rights
                    .split(',')
                    .all(|right| right.is_empty() || HARMLESS.contains(&right))
        })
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
    /// The folder has nothing to say about this file.
    const IS_PROTECTED: u16 = 0x1000;
    /// Keeps the mark of a list that says what came from the folder.
    const KEEP_INHERITED: u16 = 0x100;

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
        // Unlike SetNamedSecurityInfoW, this adds nothing from the folder.
        fn SetFileSecurityW(name: *const u16, what: u32, all: *mut c_void) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text: *const u16,
            revision: u32,
            all: *mut *mut c_void,
            size: *mut u32,
        ) -> i32;
        fn GetSecurityDescriptorDacl(
            all: *mut c_void,
            present: *mut i32,
            list: *mut *mut c_void,
            usual: *mut i32,
        ) -> i32;
        fn SetSecurityDescriptorControl(all: *mut c_void, which: u16, control: u16) -> i32;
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

    /// What a disk without these lists says.
    const INVALID_FUNCTION: u32 = 1;
    const NOT_SUPPORTED: u32 = 50;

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

        /// One for only the owner, the system and administrators, which can
        /// also be for everything in a folder.
        pub fn of_owner(inside: bool) -> Result<Self> {
            Self::read(if inside {
                "D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
            } else {
                "D:P(A;;FA;;;OW)(A;;FA;;;SY)(A;;FA;;;BA)"
            })
        }

        /// From the text that Windows has for these lists.
        pub fn read(text: &str) -> Result<Self> {
            let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
            let mut made = Self {
                all: null_mut(),
                list: null_mut(),
                protected: true,
            };
            let (mut present, mut usual) = (0, 0);
            // SAFETY: the text ends with a zero, the size may be left out, and
            // the list is only looked for when the rest was made.
            let done = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    text.as_ptr(),
                    1,
                    &mut made.all,
                    null_mut(),
                ) != 0
                    && GetSecurityDescriptorDacl(made.all, &mut present, &mut made.list, &mut usual)
                        != 0
            };
            if done && present != 0 {
                Ok(made)
            } else {
                Err(Error::last_os_error())
            }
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

        /// Exactly this list, whatever the folder of the file says. A disk
        /// without lists stays as it is.
        pub fn give(&self, path: &Path) -> Result<()> {
            let path = wide(path);
            // SAFETY: the name ends with a zero, and Windows made the rest.
            let done = unsafe {
                SetSecurityDescriptorControl(self.all, KEEP_INHERITED, KEEP_INHERITED) != 0
                    && SetFileSecurityW(path.as_ptr(), LIST, self.all) != 0
            };
            if done {
                return Ok(());
            }
            let problem = Error::last_os_error();
            match problem.raw_os_error().map(|code| code as u32) {
                Some(INVALID_FUNCTION | NOT_SUPPORTED) => Ok(()),
                _ => Err(problem),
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
        let (temp, new, old) = files();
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

        // The new one gets something from its folder that the old one lacks.
        let everyone = "group:everyone allow read,file_inherit";
        told("chmod", &["+a", everyone], temp.path());
        let again = |path: &Path| {
            fs::remove_file(path).unwrap();
            fs::write(path, "again").unwrap();
            assert!(list(path)[0].contains("inherited"), "{:?}", list(path));
        };
        again(&new);
        copy_list(&new, &old).unwrap();
        assert!(list(&new).is_empty());
        // The other way around.
        again(&old);
        copy_list(&new, &old).unwrap();
        assert_eq!(list(&new), list(&old));
        assert!(only_owner(&new).unwrap());
        assert!(list(&new).is_empty());
        assert!(told("ls", &["-l"], &new).starts_with("-rw-------"));

        // The same for a folder, and for what comes in it.
        let list = |path: &Path| told("ls", &["-lde"], path).lines().count() - 1;
        let folder = temp.path().join("folder");
        told(
            "chmod",
            &[
                "+a",
                "group:everyone allow list,directory_inherit,file_inherit",
            ],
            temp.path(),
        );
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("before"), "").unwrap();
        assert!(list(&folder) > 0 && list(&folder.join("before")) > 0);
        close_folder(&folder).unwrap();
        fs::write(folder.join("file"), "").unwrap();
        assert_eq!((list(&folder), list(&folder.join("file"))), (0, 0));

        // Who can change what is in it.
        assert!(!list_allows_changes(&folder).unwrap());
        for (entry, changes) in [
            ("group:everyone allow list,search,readattr", false),
            ("group:everyone deny delete_child", false),
            ("group:everyone allow delete_child", true),
            ("group:everyone allow list,add_file,file_inherit", true),
        ] {
            told("chmod", &["-N"], &folder);
            told("chmod", &["+a", entry], &folder);
            assert_eq!(list_allows_changes(&folder).unwrap(), changes, "{entry}");
        }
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

        // A file keeps its list when it moves, so the folder can give the new
        // one more than the old one has.
        let elsewhere = tempfile::tempdir_in(temp.path().parent().unwrap()).unwrap();
        let other = elsewhere.path().join("old");
        fs::write(&other, "old").unwrap();
        for path in [&new, &old] {
            fs::remove_file(path).unwrap();
        }
        fs::rename(&other, &old).unwrap();
        fs::write(&new, "new").unwrap();
        assert_eq!(list(&new), usual);
        let less = list(&old);
        assert_ne!(less, usual);
        copy_list(&new, &old).unwrap();
        assert_eq!(list(&new), less);
        assert_eq!(list(&old), less);

        assert!(only_owner(&new).unwrap());
        let own = list(&new);
        assert!(!own.contains("(I)") && own != less, "{own}");
        assert_eq!(own.matches("(F)").count(), 3, "{own}");
        assert_eq!(fs::read(&new).unwrap(), b"new");

        // The same for everything that comes in a folder.
        let folder = temp.path().join("folder");
        fs::create_dir(&folder).unwrap();
        close_folder(&folder).unwrap();
        let (inside, file) = (folder.join("inside"), folder.join("inside/file"));
        fs::create_dir(&inside).unwrap();
        fs::write(&file, "secret").unwrap();
        assert!(is_closed(&folder).unwrap());
        for path in [&folder, &inside, &file] {
            let own = list(path);
            // Every line is about somebody who may do everything.
            assert_eq!(own.matches("(F)").count(), 3, "{own}");
            assert_eq!(own.matches(":(").count(), 3, "{own}");
        }
        assert_eq!(fs::read(&file).unwrap(), b"secret");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_list_tells_who_can_change_a_folder() {
        let line = |end| format!("!#acl 1\ngroup:ABCD-12:staff:20:{end}\n");
        assert!(!allows_changes("!#acl 1\n"));
        assert!(!allows_changes(&line("allow:read,execute,readattr")));
        assert!(!allows_changes(&line("deny,inherited:write,delete_child")));
        assert!(allows_changes(&line("allow:read,delete_child")));
        assert!(allows_changes(&line("allow,inherited:write")));
        assert!(allows_changes(
            &(line("deny:delete") + &line("allow:chown"))
        ));
        assert!(allows_changes(&line("allow:something_new")));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_without_rights_is_not_closed() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        for (mode, closed) in [(0o700, true), (0o755, false), (0o710, false)] {
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(mode)).unwrap();
            close_folder(temp.path()).unwrap();
            assert_eq!(is_closed(temp.path()).unwrap(), closed);
        }
    }

    /// What Windows says about a disk without lists.
    #[cfg(windows)]
    #[test]
    fn a_folder_without_a_list_is_not_closed() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!is_closed(temp.path()).unwrap());
        for everybody in [
            "D:NO_ACCESS_CONTROL",
            "D:PNO_ACCESS_CONTROL",
            "D:(A;;FA;;;WD)",
        ] {
            let list = windows::List::read(everybody).unwrap();
            list.give(temp.path()).unwrap();
            assert!(!is_closed(temp.path()).unwrap(), "{everybody}");
        }
        close_folder(temp.path()).unwrap();
        assert!(is_closed(temp.path()).unwrap());
    }

    #[test]
    fn a_file_that_is_gone_is_a_problem() {
        let (_temp, new, old) = files();
        fs::remove_file(&old).unwrap();
        assert!(copy_list(&new, &old).is_err());
    }
}
