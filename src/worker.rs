//! The channel between the window and the process that does the work.
//!
//! The window runs every job as `file2video encode/decode ...` with
//! `FILE2VIDEO_WORKER` set. The first line on the worker's stdin is the
//! password (so it never shows up in a process list); closing stdin cancels
//! the job, also when the window crashes. Later lines answer questions
//! (`yes` or `no`). The worker reports on stderr with
//! tab-separated lines that start with `@`. Without the variable all of this
//! is inactive.

use anyhow::{Context, Result};
use std::io::{self, BufRead};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use zeroize::Zeroizing;

pub const VARIABLE: &str = "FILE2VIDEO_WORKER";
const CANCELLED: &str = "cancelled";

static PASSWORD: OnceLock<Zeroizing<String>> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
static MEASURING: AtomicBool = AtomicBool::new(false);
static ANSWER: Mutex<Option<bool>> = Mutex::new(None);

fn answer() -> MutexGuard<'static, Option<bool>> {
    ANSWER.lock().unwrap_or_else(|error| error.into_inner())
}

/// Shows a question in the window and waits for the answer.
pub fn ask(title: &str, detail: &str) -> bool {
    *answer() = None;
    // One line per message: `\x1f` stands for a line break in the detail.
    send("ask", &[&title, &detail.replace('\n', "\x1f")]);
    loop {
        if cancelled() {
            return false;
        }
        if let Some(answer) = answer().take() {
            return answer;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Starts listening to the window when this process is its worker.
pub fn attach() -> Result<()> {
    if std::env::var_os(VARIABLE).is_none() {
        return Ok(());
    }
    let mut line = Zeroizing::new(String::new());
    io::stdin()
        .lock()
        .read_line(&mut line)
        .context("could not read from the window")?;
    let length = line.trim_end_matches(['\r', '\n']).len();
    line.truncate(length);
    let _ = PASSWORD.set(line);
    std::thread::spawn(|| {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            *answer() = Some(line == "yes");
        }
        STOP.store(true, Ordering::Relaxed);
    });
    Ok(())
}

pub fn active() -> bool {
    PASSWORD.get().is_some()
}

/// The password typed in the window; empty when none was given.
pub fn password() -> Option<&'static str> {
    PASSWORD.get().map(|password| password.as_str())
}

pub fn cancelled() -> bool {
    STOP.load(Ordering::Relaxed)
}

/// Fails once the job is cancelled. Long loops call this, so that the normal
/// error path stops FFmpeg and removes temporary files.
pub fn check() -> io::Result<()> {
    if cancelled() {
        // Not `Interrupted`: `read_exact` would silently try again.
        return Err(io::Error::other(CANCELLED));
    }
    Ok(())
}

pub fn send(kind: &str, fields: &[&dyn std::fmt::Display]) {
    if active() {
        let mut line = format!("@{kind}");
        for field in fields {
            line.push('\t');
            line.push_str(&field.to_string());
        }
        eprintln!("{line}");
    }
}

/// Whether trial encodes are running.
pub fn measuring() -> bool {
    MEASURING.load(Ordering::Relaxed)
}

/// Frame progress of the job itself, not of trial encodes.
pub fn progress(label: &str, frame: u64, frames: u64, bytes: u64, seconds: f64) {
    if !measuring() {
        send("progress", &[&label, &frame, &frames, &bytes, &seconds]);
    }
}

/// Marks everything until it is dropped as trial encodes.
pub struct Measuring;

impl Measuring {
    pub fn start() -> Measuring {
        MEASURING.store(true, Ordering::Relaxed);
        Measuring
    }

    pub fn step(&self, step: usize, steps: usize) {
        send("measure", &[&step, &steps]);
    }
}

impl Drop for Measuring {
    fn drop(&mut self) {
        MEASURING.store(false, Ordering::Relaxed);
    }
}
