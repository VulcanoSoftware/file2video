//! One question to the user, wherever they are: in the window, in the
//! terminal or, when the window cannot open, in a desktop dialog.

// Nothing needs permission on macOS.
#![cfg_attr(target_os = "macos", allow(dead_code))]

use crate::worker;
use std::io::{self, BufRead, IsTerminal, Write};

/// Asks for permission. Without anyone to ask, the answer is no.
pub fn permission(title: &str, detail: &str) -> bool {
    let answer = if worker::active() {
        worker::ask(title, detail)
    } else if io::stdin().is_terminal() && io::stderr().is_terminal() {
        eprintln!("\n{title}\n{detail}");
        let _ = write!(io::stderr(), "Continue? [y/N] ");
        let mut line = String::new();
        let read = io::stdin().lock().read_line(&mut line);
        read.is_ok() && matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    } else {
        eprintln!("{title}\n{detail}");
        desktop_dialog(title, detail)
    };
    crate::log::note(format_args!("Question: {title} Answer: {answer}"));
    answer
}

/// Someone can answer `permission`.
pub fn possible() -> bool {
    worker::active()
        || (io::stdin().is_terminal() && io::stderr().is_terminal())
        || has_desktop_dialogs()
}

#[cfg(not(target_os = "linux"))]
fn has_desktop_dialogs() -> bool {
    false
}

#[cfg(not(target_os = "linux"))]
fn desktop_dialog(_title: &str, _detail: &str) -> bool {
    false
}

/// Only while the window tries to open: scripts must never see a dialog.
#[cfg(target_os = "linux")]
pub static ON_DESKTOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "linux")]
fn has_desktop_dialogs() -> bool {
    ON_DESKTOP.load(std::sync::atomic::Ordering::Relaxed)
        && ["zenity", "kdialog"]
            .into_iter()
            .any(crate::linux::has_program)
}

#[cfg(target_os = "linux")]
fn desktop_dialog(title: &str, detail: &str) -> bool {
    use std::process::Command;
    if !has_desktop_dialogs() {
        return false;
    }
    let text = format!("{title}\n\n{detail}");
    let mut command = if crate::linux::has_program("zenity") {
        let mut command = Command::new("zenity");
        command.args([
            "--question",
            "--no-markup",
            "--title=file2video",
            "--width=480",
        ]);
        command.arg(format!("--text={text}"));
        command
    } else {
        let mut command = Command::new("kdialog");
        command.args(["--title", "file2video", "--yesno", &text]);
        command
    };
    command.status().is_ok_and(|status| status.success())
}

/// Shows a message to someone who started the program without a terminal.
#[cfg(target_os = "linux")]
pub fn show_error(text: &str) {
    use std::process::Command;
    if io::stderr().is_terminal() {
        return;
    }
    let attempts: [&[&str]; 4] = [
        &[
            "zenity",
            "--error",
            "--no-markup",
            "--title=file2video",
            "--text",
        ],
        &["kdialog", "--title", "file2video", "--error"],
        &["notify-send", "file2video"],
        &["xmessage", "-center"],
    ];
    for attempt in attempts {
        let mut command = Command::new(attempt[0]);
        command.args(&attempt[1..]).arg(text);
        if command.status().is_ok_and(|status| status.success()) {
            return;
        }
    }
}
