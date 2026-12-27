//! Leaves most of the computer to other programs (`--gentle`).

/// Gives this process, and every program that it starts, the lowest priority.
/// Call this before other threads start.
#[cfg(unix)]
pub fn lower_priority() {
    // SAFETY: this only changes the priority of this process.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
    }
}

#[cfg(windows)]
pub fn lower_priority() {
    const IDLE_PRIORITY_CLASS: u32 = 0x40;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetPriorityClass(process: isize, class: u32) -> i32;
    }
    // SAFETY: this only changes the priority of this process.
    unsafe {
        SetPriorityClass(GetCurrentProcess(), IDLE_PRIORITY_CLASS);
    }
}

/// Half of the processor, so that a laptop stays cool.
pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2))
}
