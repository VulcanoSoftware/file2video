//! What several tests need. The tests inside the program use it too.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Makes a script that can be started. Another process writes it: a test that
/// starts a program at the same moment would hold a file that this one writes,
/// and Linux does not start a file that somebody can still write to.
pub fn make_script(path: &Path, text: impl AsRef<[u8]>) {
    let mut writer = Command::new("sh")
        .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = writer.stdin.take().unwrap();
    stdin.write_all(text.as_ref()).unwrap();
    drop(stdin);
    assert!(writer.wait().unwrap().success());
}
