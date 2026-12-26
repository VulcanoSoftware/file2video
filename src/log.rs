//! `--log`: a copy of everything the program prints, plus details that are
//! too long for the screen (FFmpeg commands and errors, driver checks).
//!
//! The `println!` and `eprintln!` macros in `main.rs` end up here, so no
//! message can be missing from the log.

use anyhow::{Context, Result};
use std::ffi::{OsStr, OsString};
use std::fmt::Arguments;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const FILE_NAME: &str = "file2video-log.txt";

struct Log {
    file: Mutex<File>,
    started: Instant,
}

static LOG: OnceLock<Log> = OnceLock::new();

/// Starts logging; a run is added below the earlier runs in the same file.
pub fn open(path: &Path) -> Result<()> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("could not write the log file {}", path.display()))?;
    let _ = LOG.set(Log {
        file: Mutex::new(file),
        started: Instant::now(),
    });
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let arguments: Vec<String> = without_password(std::env::args_os().skip(1))
        .iter()
        .map(|argument| quoted(argument))
        .collect();
    write(&format!(
        "=== file2video {} | {} | {} {} ===\nArguments: {}",
        env!("CARGO_PKG_VERSION"),
        utc(seconds),
        std::env::consts::OS,
        std::env::consts::ARCH,
        arguments.join(" ")
    ));
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write(&format!("Crash: {info}"));
        default(info);
    }));
    Ok(())
}

fn without_password(arguments: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let mut hide = false;
    arguments
        .map(|argument| {
            if std::mem::take(&mut hide) {
                return "***".into();
            }
            if argument == "--password" {
                hide = true;
            } else if argument.as_encoded_bytes().starts_with(b"--password=") {
                return "--password=***".into();
            }
            argument
        })
        .collect()
}

fn quoted(argument: &OsStr) -> String {
    let text = argument.to_string_lossy();
    if text.is_empty() || text.contains([' ', '"', '\'']) {
        format!("{text:?}")
    } else {
        text.into_owned()
    }
}

/// `2026-12-22 14:03:59 UTC` (Howard Hinnant's days-to-civil algorithm).
pub fn utc(seconds: u64) -> String {
    let (days, time) = (seconds / 86400 + 719_468, seconds % 86400);
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year = (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year + era * 400 + u64::from(month <= 2);
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

fn write(text: &str) {
    let Some(log) = LOG.get() else { return };
    let elapsed = log.started.elapsed().as_secs_f64();
    let mut lines = String::new();
    for line in text.lines() {
        lines.push_str(&format!("[{elapsed:9.3}] {line}\n"));
    }
    let mut file = log.file.lock().unwrap_or_else(|error| error.into_inner());
    // A full disk must not stop the real work.
    let _ = file.write_all(lines.as_bytes());
}

/// Writes a detail to the log only.
pub fn note(text: Arguments) {
    if LOG.get().is_some() {
        write(&text.to_string());
    }
}

/// Notes a command that is about to run. Never pass one with a password.
pub fn command(command: &Command) {
    if LOG.get().is_some() {
        let words: Vec<String> = std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(quoted)
            .collect();
        write(&format!("Running: {}", words.join(" ")));
    }
}

/// What `eprintln!` does in this crate.
pub fn stderr(text: Arguments) {
    let text = text.to_string();
    let _ = writeln!(std::io::stderr(), "{text}");
    // Messages for the window are not meant for people.
    if !text.starts_with('@') {
        write(&text);
    }
}

/// What `println!` does in this crate.
pub fn stdout(text: Arguments) {
    // The answer for a script has to be the only thing there.
    if crate::report::active() {
        return stderr(text);
    }
    let text = text.to_string();
    let _ = writeln!(std::io::stdout(), "{text}");
    write(&text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_stay_out_of_the_log() {
        let arguments = ["encode", "a b", "--password", "secret", "--password=secret"];
        let clean = without_password(arguments.into_iter().map(OsString::from));
        assert!(clean.iter().all(|argument| argument != "secret"));
        assert_eq!(clean[3], "***");
        assert_eq!(clean[4], "--password=***");
        assert_eq!(quoted(&clean[1]), "\"a b\"");
    }

    #[test]
    fn times_are_readable() {
        assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc(951_827_696), "2000-02-29 12:34:56 UTC");
        assert_eq!(utc(1_798_761_599), "2026-12-31 23:59:59 UTC");
    }
}
