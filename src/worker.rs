//! The channel between the window and the process that does the work.
//!
//! The window runs every job as `file2video encode/decode ...` with
//! `FILE2VIDEO_WORKER` set. The first line on the worker's stdin is the
//! password (so it never shows up in a process list); closing stdin cancels
//! the job, also when the window crashes. Later lines answer questions
//! (`yes` or `no`), or are `pause`, `continue` and `now` (stop waiting). The worker reports on stderr with
//! tab-separated lines that start with `@`. Without the variable all of this
//! is inactive.

use crate::sites::Site;
use anyhow::{Context, Result};
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub const VARIABLE: &str = "FILE2VIDEO_WORKER";
const CANCELLED: &str = "cancelled";

static PASSWORD: OnceLock<Zeroizing<String>> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static MEASURING: AtomicBool = AtomicBool::new(false);
/// Somebody does not want to wait any more.
static HURRY: AtomicBool = AtomicBool::new(false);
static ANSWER: Mutex<Option<bool>> = Mutex::new(None);

fn answer() -> MutexGuard<'static, Option<bool>> {
    ANSWER.lock().unwrap_or_else(|error| error.into_inner())
}

/// Shows a question in the window and waits for the answer.
pub fn ask(title: &str, detail: &str) -> bool {
    *answer() = None;
    send("ask", &[&title, &detail]);
    loop {
        if cancelled() {
            return false;
        }
        if let Some(answer) = answer().take() {
            return answer;
        }
        std::thread::sleep(Duration::from_millis(50));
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
        let mut paused = None;
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            match line.as_str() {
                "pause" => {
                    paused.get_or_insert_with(Instant::now);
                    PAUSED.store(true, Ordering::Relaxed);
                }
                "continue" => {
                    if let Some(since) = paused.take() {
                        crate::details::pause(since);
                    }
                    PAUSED.store(false, Ordering::Relaxed);
                }
                "now" => HURRY.store(true, Ordering::Relaxed),
                line => *answer() = Some(line == "yes"),
            }
        }
        STOP.store(true, Ordering::Relaxed);
        PAUSED.store(false, Ordering::Relaxed);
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

/// Why the rest of the work is not needed any more.
static USELESS: Mutex<Option<String>> = Mutex::new(None);
/// Whether there is such a reason, because `check` is called very often.
static GIVEN_UP: AtomicBool = AtomicBool::new(false);

fn useless() -> MutexGuard<'static, Option<String>> {
    USELESS.lock().unwrap_or_else(|error| error.into_inner())
}

/// Stops the job like a cancellation, but with a problem to show.
pub fn give_up(problem: &str) {
    *useless() = Some(problem.to_owned());
    GIVEN_UP.store(true, Ordering::Release);
}

/// The work was ready before it could stop, so the rest goes on.
pub fn go_on() {
    GIVEN_UP.store(false, Ordering::Release);
}

/// Fails once the job is cancelled. Long loops call this, so that the normal
/// error path stops FFmpeg and removes temporary files. During a pause they
/// wait here, and FFmpeg waits for them.
pub fn check() -> io::Result<()> {
    if GIVEN_UP.load(Ordering::Acquire)
        && let Some(problem) = &*useless()
    {
        return Err(io::Error::other(problem.as_str()));
    }
    while PAUSED.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
    if cancelled() {
        // Not `Interrupted`: `read_exact` would silently try again.
        return Err(io::Error::other(CANCELLED));
    }
    Ok(())
}

/// Keeps a field on one line and free of tabs, which separate the fields.
fn escape(field: &str) -> String {
    field
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// Undoes `escape`.
pub fn unescape(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut letters = field.chars();
    while let Some(letter) = letters.next() {
        out.push(match letter {
            '\\' => match letters.next() {
                Some('t') => '\t',
                Some('n') => '\n',
                Some('r') => '\r',
                Some(other) => other,
                None => letter,
            },
            _ => letter,
        });
    }
    out
}

/// A path for `send`. `display` would change a name that is no proper text,
/// and then the window cannot find that file. Bytes that are no text become a
/// zero, which no path has, and their number.
pub fn exact(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut out = String::new();
        for part in path.as_os_str().as_bytes().utf8_chunks() {
            out.push_str(part.valid());
            for byte in part.invalid() {
                out.push_str(&format!("\0{byte:02x}"));
            }
        }
        out
    }
    #[cfg(not(unix))]
    path.display().to_string()
}

/// Undoes `exact`.
pub fn path(text: &str) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut parts = text.split('\0');
        let mut out = parts.next().unwrap_or_default().as_bytes().to_vec();
        for part in parts {
            let byte = part.get(..2).map(|code| u8::from_str_radix(code, 16));
            if let Some(Ok(byte)) = byte {
                out.push(byte);
                out.extend_from_slice(&part.as_bytes()[2..]);
            }
        }
        std::ffi::OsString::from_vec(out).into()
    }
    #[cfg(not(unix))]
    PathBuf::from(text)
}

pub fn send(kind: &str, fields: &[&dyn std::fmt::Display]) {
    if active() {
        let mut line = format!("@{kind}");
        for field in fields {
            line.push('\t');
            line.push_str(&escape(&field.to_string()));
        }
        eprintln!("{line}");
    }
}

/// Whether trial encodes are running.
pub fn measuring() -> bool {
    MEASURING.load(Ordering::Relaxed)
}

/// Frame progress of the job itself, not of trial encodes.
pub fn progress(frame: u64, frames: u64) {
    if !measuring() {
        send("progress", &[&frame, &frames]);
    }
}

/// How many bytes of the job are ready.
pub fn ready(bytes: u64) {
    if !measuring() {
        send("bytes", &[&bytes]);
    }
}

/// The numbers of the running job; they replace the earlier ones.
pub fn live(rows: &[(&'static str, String)]) {
    if !measuring() {
        let fields: Vec<&dyn std::fmt::Display> = rows
            .iter()
            .flat_map(|(name, value)| [name as &dyn std::fmt::Display, value])
            .collect();
        send("live", &fields);
    }
}

/// Whether somebody asked to stop waiting since the last call.
pub fn hurried() -> bool {
    HURRY.swap(false, Ordering::Relaxed)
}

/// Waiting for a website, which takes about `usual` from the upload on.
pub fn waiting(passed: Duration, usual: Option<Duration>, rows: &[(&'static str, String)]) {
    let (passed, usual) = (passed.as_secs(), usual.map_or(0, |usual| usual.as_secs()));
    let mut fields: Vec<&dyn std::fmt::Display> = vec![&passed, &usual];
    for (name, value) in rows {
        fields.extend([name as &dyn std::fmt::Display, value]);
    }
    send("wait", &fields);
}

/// What a job that makes a video is busy with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Make,
    /// Reading the new video back.
    Check,
    /// Only the upload is not ready yet.
    Upload,
}

impl Phase {
    const ALL: [(Self, &str); 3] = [
        (Self::Make, "make"),
        (Self::Check, "check"),
        (Self::Upload, "upload"),
    ];

    pub fn named(name: &str) -> Option<Self> {
        let mut all = Self::ALL.into_iter();
        all.find_map(|(phase, own)| (own == name).then_some(phase))
    }
}

/// Tells that something else starts, which has its own title in the window.
pub fn phase(phase: Phase) {
    let name = Phase::ALL.into_iter().find(|(known, _)| *known == phase);
    send("phase", &[&name.expect("all are there").1]);
}

/// How far the upload to a website is, which can run next to everything else.
#[derive(Debug, PartialEq)]
pub struct Sent {
    /// Everything that went over the internet, also what had to go again.
    pub traffic: u64,
    /// Of this video. The size is zero as long as nobody knows it.
    pub sent: u64,
    pub size: u64,
}

pub fn tube(site: Site, sent: &Sent, rows: &[(&'static str, String)]) {
    let mut fields: Vec<&dyn std::fmt::Display> =
        vec![&site, &sent.traffic, &sent.sent, &sent.size];
    for (name, value) in rows {
        fields.extend([name as &dyn std::fmt::Display, value]);
    }
    send("tube", &fields);
}

pub fn paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_survive_any_text() {
        for text in [
            "/tmp/a\tb/video.mp4",
            "one\ntwo\r\n",
            "C:\\temp\\new\\",
            "\\\\t",
            "",
        ] {
            let escaped = escape(text);
            assert!(!escaped.contains(['\t', '\n', '\r']));
            assert_eq!(unescape(&escaped), text);
            assert_eq!(path(&exact(Path::new(text))), Path::new(text));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_no_text_stays_the_same() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let names = [
            &b"/tmp/\xff\xfe1.mp4"[..],
            b"/tmp/\xe9\t.mp4",
            b"/tmp/\xc3\xa9.mp4",
        ];
        for name in names {
            let name = Path::new(OsStr::from_bytes(name));
            assert_eq!(path(&unescape(&escape(&exact(name)))), name);
        }
    }
}
