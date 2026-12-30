//! What the computer still has: disk space, memory and processor time. Tells
//! early that a disk is too full, instead of after hours of work.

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

/// The memory that programs can still use. `None` when the system does not
/// say.
pub fn memory() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = text
            .lines()
            .find(|line| line.starts_with("MemAvailable:"))?;
        let kilobytes: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kilobytes * 1024)
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: only numbers, so zeros are valid.
        let mut pages: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        // SAFETY: `pages` has the layout and the size that the system expects.
        let worked = unsafe {
            let answer = (&raw mut pages).cast();
            statistics(libc::HOST_VM_INFO64, answer, libc::HOST_VM_INFO64_COUNT)
        };
        // SAFETY: this only asks for a number.
        let size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
        // What was not used for a while makes room for something else.
        let free = u64::from(pages.free_count) + u64::from(pages.inactive_count);
        worked.then_some(free * size)
    }
    #[cfg(windows)]
    {
        /// `MEMORYSTATUSEX`.
        #[repr(C)]
        #[derive(Default)]
        struct Status {
            length: u32,
            load: u32,
            total: u64,
            available: u64,
            others: [u64; 5],
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
        }
        let mut status = Status {
            length: size_of::<Status>() as u32,
            ..Status::default()
        };
        // SAFETY: `status` has the layout and the length that Windows expects.
        let worked = unsafe { GlobalMemoryStatusEx(&mut status) };
        (worked != 0).then_some(status.available)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    None
}

/// Asks macOS for numbers about the computer.
///
/// # Safety
///
/// `answer` must have room for `count` numbers of this kind.
#[cfg(target_os = "macos")]
unsafe fn statistics(kind: i32, answer: *mut i32, mut count: u32) -> bool {
    unsafe extern "C" {
        // The one of `libc` is deprecated.
        fn mach_host_self() -> libc::mach_port_t;
        static mach_task_self_: libc::mach_port_t;
        fn mach_port_deallocate(task: libc::mach_port_t, name: libc::mach_port_t) -> i32;
    }
    // SAFETY: the caller has the room, and the port is only released after its
    // last use.
    unsafe {
        let host = mach_host_self();
        let failed = libc::host_statistics64(host, kind, answer, &mut count);
        mach_port_deallocate(mach_task_self_, host);
        failed == 0
    }
}

/// How long all processor threads together were busy and in all, since the
/// computer started. Only the difference between two moments says something.
#[derive(Clone, Copy, Debug)]
pub struct Processor {
    busy: u64,
    all: u64,
}

impl Processor {
    /// `None` when the system does not say.
    pub fn now() -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            Self::read(&std::fs::read_to_string("/proc/stat").ok()?)
        }
        #[cfg(target_os = "macos")]
        {
            // The last number counts the threads with a low priority.
            const IDLE: usize = 2;
            let mut ticks = [0u32; 4];
            // SAFETY: the system fills in four numbers.
            let worked = unsafe {
                let answer = ticks.as_mut_ptr().cast();
                statistics(libc::HOST_CPU_LOAD_INFO, answer, ticks.len() as u32)
            };
            let all = ticks.iter().map(|&ticks| u64::from(ticks)).sum();
            worked.then(|| Self {
                busy: all - u64::from(ticks[IDLE]),
                all,
            })
        }
        #[cfg(windows)]
        {
            /// `FILETIME`.
            #[repr(C)]
            #[derive(Clone, Copy, Default)]
            struct Time {
                low: u32,
                high: u32,
            }
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetSystemTimes(idle: *mut Time, kernel: *mut Time, user: *mut Time) -> i32;
            }
            let [mut idle, mut kernel, mut user] = [Time::default(); 3];
            // SAFETY: there is room for the three answers.
            let worked = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
            let [idle, kernel, user] =
                [idle, kernel, user].map(|time| u64::from(time.high) << 32 | u64::from(time.low));
            // The time of the kernel has the idle time in it.
            let all = kernel + user;
            (worked != 0).then(|| Self {
                busy: all.saturating_sub(idle),
                all,
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        None
    }

    /// Understands `/proc/stat`.
    #[cfg(target_os = "linux")]
    fn read(text: &str) -> Option<Self> {
        let line = text.lines().next()?.strip_prefix("cpu ")?;
        // What comes after these is already part of the first two.
        let times = line.split_whitespace().take(8).map(str::parse);
        let times: Vec<u64> = times.collect::<Result<_, _>>().ok()?;
        // Waiting for a disk is idle too.
        let idle = times.get(3)? + times.get(4)?;
        let all = times.iter().sum::<u64>();
        Some(Self {
            busy: all - idle,
            all,
        })
    }

    /// The part of the processor that was in use since then, up to 1.
    pub fn since(self, before: Self) -> Option<f64> {
        let all = self.all.checked_sub(before.all).filter(|&all| all > 0)?;
        let busy = self.busy.saturating_sub(before.busy);
        Some((busy as f64 / all as f64).min(1.0))
    }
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
    fn the_system_tells_how_much_memory_is_free() {
        let free = memory().expect("this system tells");
        assert!((1 << 20..1 << 50).contains(&free), "{free}");
    }

    #[test]
    fn the_system_tells_how_busy_it_is() {
        let before = Processor::now().expect("this system tells");
        let since = std::time::Instant::now();
        let part = loop {
            // The time only goes on in steps.
            if let Some(part) = Processor::now().unwrap().since(before) {
                break part;
            }
            assert!(since.elapsed().as_secs() < 30);
        };
        assert!((0.0..=1.0).contains(&part), "{part}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_times_of_linux_are_understood() {
        let read = |text| Processor::read(text).unwrap();
        let before = read("cpu  10 0 10 70 10 0 0 0 5 0\ncpu0 1 2 3 4\n");
        let after = read("cpu  40 0 20 120 20 0 0 0 9 0\n");
        assert_eq!(after.since(before), Some(0.4));
        assert_eq!(before.since(after), None);
        assert!(Processor::read("intr 5").is_none());
    }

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
