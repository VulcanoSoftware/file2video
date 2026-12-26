//! What happens when a job is ready and nobody is looking.

use super::job::hidden;
use std::process::{Command, Stdio};

/// Shows a message outside the window. Windows only flashes the button of the
/// window, which the window does itself.
pub fn notify(text: &str) {
    let Some(mut command) = message(text) else {
        return;
    };
    let command = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Not every system has this program.
    if let Ok(mut child) = command.spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// The text is an argument, so that nothing in it can be a command.
fn message(text: &str) -> Option<Command> {
    if cfg!(windows) {
        return None;
    }
    if cfg!(target_os = "macos") {
        let mut command = Command::new("osascript");
        command
            .args(["-e", "on run argv"])
            .args([
                "-e",
                "display notification (item 1 of argv) with title \"file2video\"",
            ])
            .args(["-e", "end run", "--", text]);
        return Some(command);
    }
    let mut command = Command::new("notify-send");
    command.args(["--app-name", "file2video", "--", "file2video", text]);
    Some(command)
}

/// Turns the computer off, in the way that lets other programs save.
pub fn power_off() -> Result<(), String> {
    let (program, arguments): (_, &[&str]) = if cfg!(windows) {
        ("shutdown", &["/s", "/t", "0"])
    } else if cfg!(target_os = "macos") {
        (
            "osascript",
            &["-e", "tell application \"System Events\" to shut down"],
        )
    } else {
        ("systemctl", &["poweroff"])
    };
    let output = hidden(&mut Command::new(program))
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run {program}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&output.stderr);
    Err(format!("{program}: {}", text.trim()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_strange_name_is_only_text() {
        let text = "--help \" & quit";
        if let Some(command) = super::message(text) {
            let arguments: Vec<_> = command.get_args().collect();
            assert_eq!(arguments.last().unwrap(), &text);
            assert!(arguments.contains(&"--".as_ref()));
        }
    }
}
