//! Uploads to and downloads from an imitation of YouTube on this computer.

#[cfg(unix)]
mod common;
mod server;

use server::{Request, answer};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// What goes wrong with a piece of a video.
#[derive(Clone, Copy, PartialEq)]
enum Trouble {
    /// Only half of it arrives.
    Half,
    /// It arrives, but the answer does not.
    NoAnswer,
    /// The connection breaks before it arrives.
    Broken,
    Busy,
    /// The login expired.
    Expired,
    /// The whole upload is forgotten.
    Lost,
}

#[derive(Default)]
struct Video {
    about: String,
    data: Vec<u8>,
    /// The size of the pieces.
    piece: Option<usize>,
    /// How many pieces came while the length was still unknown.
    early: usize,
    whole: bool,
    /// The program said that the rest does not come.
    dropped: bool,
}

#[derive(Default)]
struct Tube {
    videos: Vec<Video>,
    trouble: Vec<Trouble>,
    /// The number of videos that this account may still upload.
    allowed: Option<usize>,
    /// Why YouTube refuses every video: the status and the reason.
    refuses: Option<(&'static str, &'static str)>,
    /// How long it thinks about that.
    slow: Duration,
    /// It does not answer before this ends.
    hold: Option<Receiver<()>>,
    /// What YouTube makes of the choice who can see a video.
    privacy: Option<&'static str>,
    /// What the file with the account becomes when a video is whole.
    changes: Option<(PathBuf, &'static str)>,
    /// How often it was asked whether the account is ready.
    checks: usize,
    forms: Vec<String>,
}

struct Server {
    port: u16,
    tube: Arc<Mutex<Tube>>,
    folder: tempfile::TempDir,
}

impl Server {
    fn start() -> Self {
        let tube = Arc::new(Mutex::new(Tube::default()));
        let shared = tube.clone();
        let port = server::start(move |request, port, to| handle(request, port, &shared, to));
        let folder = tempfile::tempdir().unwrap();
        Self { port, tube, folder }
    }

    /// With an account that was connected before.
    fn connected() -> Self {
        let server = Self::start();
        let account = r#"{"client_id":"me","client_secret":"s","refresh_token":"stays"}"#;
        fs::write(server.path("youtube.json"), account).unwrap();
        server
    }

    fn tube(&self) -> MutexGuard<'_, Tube> {
        self.tube.lock().unwrap()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_file2video"));
        command
            .args(arguments)
            .current_dir(self.folder.path())
            .env("FILE2VIDEO_TEST_YOUTUBE", self.port.to_string())
            .env("FILE2VIDEO_SETTINGS", self.folder.path())
            .env_remove("FILE2VIDEO_WORKER");
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }

    fn succeed(&self, arguments: &[&str]) -> String {
        let output = self.run(arguments);
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{arguments:?}: {said}");
        said
    }

    fn fail(&self, arguments: &[&str]) -> String {
        let output = self.run(arguments);
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!output.status.success(), "{arguments:?}: {said}");
        said
    }

    /// A file that nothing can make smaller.
    fn file(&self, name: &str, size: usize) -> Vec<u8> {
        let data = server::noise(size);
        fs::write(self.path(name), &data).unwrap();
        data
    }

    /// Restores what arrived at YouTube.
    fn restore(&self, video: usize) -> Vec<u8> {
        fs::write(self.path("arrived.mp4"), &self.tube().videos[video].data).unwrap();
        let _ = fs::remove_file(self.path("restored.bin"));
        self.succeed(&["decode", "arrived.mp4", "restored.bin"]);
        fs::read(self.path("restored.bin")).unwrap()
    }
}

/// Answers one request; false when the connection breaks.
fn handle(request: &Request, port: u16, tube: &Mutex<Tube>, to: &mut TcpStream) -> bool {
    let mut words = request.line.split(' ');
    let (method, path) = (words.next().unwrap(), words.next().unwrap());
    let field = |name: &str| request.fields.get(name).map_or("", String::as_str);
    let mut tube = tube.lock().unwrap();
    let problem = |reason: &str| {
        format!(r#"{{"error":{{"message":"No","errors":[{{"reason":"{reason}"}}]}}}}"#)
    };
    if path == "/token" {
        let form = String::from_utf8(request.body.clone()).unwrap();
        let good = form.contains("refresh_token=stays") || form.contains("code=the%2Fcode");
        tube.forms.push(form);
        if good {
            let body = r#"{"access_token":"now","refresh_token":"stays","scope":"https://www.googleapis.com/auth/youtube.upload"}"#;
            answer(to, "200 OK", "", body);
        } else {
            answer(to, "400 Bad", "", r#"{"error":"invalid_grant"}"#);
        }
        return true;
    }
    if path == "/revoke" {
        tube.forms
            .push(String::from_utf8(request.body.clone()).unwrap());
        answer(to, "200 OK", "", "{}");
        return true;
    }
    // The address of an upload is secret, and enough to stop it.
    let allowed = field("authorization") == "Bearer now" || method == "DELETE";
    assert!(allowed, "{}", request.line);
    if path.starts_with("/thumbnail?uploadType=media&videoId=") {
        assert_eq!((method, field("content-type")), ("POST", "image/png"));
        tube.checks += 1;
        std::thread::sleep(tube.slow);
        if let Some(hold) = tube.hold.take() {
            let _ = hold.recv();
        }
        let (status, reason) = tube.refuses.unwrap_or(("404 No", "videoNotFound"));
        answer(to, status, "", &problem(reason));
        return true;
    }
    if method == "POST" && path.starts_with("/upload?uploadType=resumable") {
        if let Some((status, reason)) = tube.refuses {
            std::thread::sleep(tube.slow);
            if let Some(hold) = tube.hold.take() {
                let _ = hold.recv();
            }
            answer(to, status, "", &problem(reason));
            return true;
        }
        if tube.allowed == Some(0) {
            answer(to, "403 No", "", &problem("quotaExceeded"));
            return true;
        }
        tube.allowed = tube.allowed.map(|allowed| allowed - 1);
        tube.videos.push(Video {
            about: String::from_utf8(request.body.clone()).unwrap(),
            ..Video::default()
        });
        let number = tube.videos.len() - 1;
        let place = format!("Location: http://127.0.0.1:{port}/video/{number}\r\n");
        answer(to, "200 OK", &place, "");
        return true;
    }
    let number: usize = path.strip_prefix("/video/").unwrap().parse().unwrap();
    if method == "DELETE" {
        tube.videos[number].dropped = true;
        answer(to, "499 Gone", "", "");
        return true;
    }
    assert_eq!(method, "PUT");
    let (range, total) = field("content-range")
        .strip_prefix("bytes ")
        .and_then(|range| range.split_once('/'))
        .unwrap();
    let mut data = &request.body[..];
    let mut trouble = None;
    if range != "*" {
        let (from, last) = range.split_once('-').unwrap();
        let (from, last): (usize, usize) = (from.parse().unwrap(), last.parse().unwrap());
        assert_eq!(last + 1 - from, data.len());
        assert_eq!(from, tube.videos[number].data.len(), "a gap in the video");
        if total.parse() != Ok(last + 1) {
            assert_eq!(data.len() % (256 << 10), 0, "YouTube refuses this size");
            let first = *tube.videos[number].piece.get_or_insert(data.len());
            assert_eq!(data.len(), first, "YouTube wants pieces of one size");
        }
        trouble = tube.trouble.pop();
        match trouble {
            Some(Trouble::Half) => data = &data[..data.len() / 2],
            Some(Trouble::Broken) => return false,
            Some(Trouble::Busy) => {
                answer(to, "503 Busy", "", "");
                return true;
            }
            Some(Trouble::Expired) => {
                answer(to, "401 Who", "", "");
                return true;
            }
            Some(Trouble::Lost) => {
                answer(to, "404 Lost", "", "");
                return true;
            }
            _ => {}
        }
    }
    let (privacy, changes) = (tube.privacy, tube.changes.clone());
    let video = &mut tube.videos[number];
    assert!(!video.whole || range == "*", "there is nothing to add");
    video.early += usize::from(range != "*" && total == "*");
    video.data.extend_from_slice(data);
    video.whole = total.parse() == Ok(video.data.len());
    if trouble == Some(Trouble::NoAnswer) {
        return false;
    }
    if video.whole {
        if let Some((file, account)) = changes {
            fs::write(file, account).unwrap();
        }
        let chosen = ["unlisted", "private", "public"]
            .into_iter()
            .find(|name| video.about.contains(&format!("\"{name}\"")));
        let given = privacy.or(chosen).unwrap();
        let body = format!(
            r#"{{"id":"video-{number:05}","status":{{"uploadStatus":"uploaded","privacyStatus":"{given}"}}}}"#
        );
        answer(to, "200 OK", "", &body);
    } else {
        let has = match video.data.len() {
            0 => String::new(),
            length => format!("Range: bytes=0-{}\r\n", length - 1),
        };
        answer(to, "308 More", &has, "");
    }
    true
}

#[test]
fn a_video_is_uploaded_while_it_is_made() {
    let server = Server::connected();
    let data = server.file("data.bin", 9_000_000);
    // The last one comes first.
    server.tube().trouble = vec![
        Trouble::NoAnswer,
        Trouble::Expired,
        Trouble::Busy,
        Trouble::Half,
        Trouble::Broken,
    ];
    let said = server.succeed(&[
        "encode",
        "data.bin",
        "my video.mp4",
        "--no-password",
        "--youtube",
        "--verify",
    ]);
    let link = "https://www.youtube.com/watch?v=video-00000";
    assert!(said.contains(link), "{said}");
    // Ready here is not ready there.
    assert!(said.contains("YouTube is still working on"), "{said}");
    {
        let tube = server.tube();
        let [video] = &tube.videos[..] else {
            panic!("there are {} videos", tube.videos.len())
        };
        assert!(video.whole && !video.dropped);
        assert!(tube.trouble.is_empty(), "not everything was tried");
        assert!(
            video.early > 0,
            "nothing was sent before the video was ready"
        );
        assert!(video.about.contains(r#""title":"my video""#));
        assert!(video.about.contains(r#""privacyStatus":"unlisted""#));
        assert!(video.data == fs::read(server.path("my video.mp4")).unwrap());
    }
    assert!(server.restore(0) == data);
}

#[test]
fn stealth_videos_are_uploaded_too() {
    let server = Server::connected();
    let data = server.file("data.bin", 60_000);
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=640x360:r=30:d=3",
        ])
        .args(["-f", "lavfi", "-i", "sine=d=3", "-pix_fmt", "yuv420p"])
        .arg(server.path("scene.mp4"))
        .status();
    assert!(made.unwrap().success());
    // The second way uses x264.
    for (number, more) in [&[][..], &["--h264"]].into_iter().enumerate() {
        let name = format!("{number}.mp4");
        let mut arguments = vec!["encode", "data.bin", &name, "--no-password"];
        arguments.extend(["--stealth", "scene.mp4", "--youtube=private"]);
        arguments.extend(more);
        let said = server.succeed(&arguments);
        assert!(said.contains("(private)"), "{said}");
        let same = server.tube().videos[number].data == fs::read(server.path(&name)).unwrap();
        assert!(same, "{more:?}");
        assert!(server.restore(number) == data, "{more:?}");
        // One upload was enough, and it has the sound.
        assert_eq!(server.tube().videos.len(), number + 1);
        let sound = Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-i"])
            .arg(server.path("arrived.mp4"))
            .args(["-map", "0:a", "-f", "s16le", "-ac", "1", "-"])
            .output()
            .unwrap();
        assert!(sound.status.success(), "{more:?}");
        // As long as the pictures: 1008 of them, 30 every second.
        assert!(sound.stdout.len() > 33 * 2 * 44100, "{more:?}");
    }
}

#[test]
fn a_lost_upload_starts_again() {
    let server = Server::connected();
    let data = server.file("data.bin", 100_000);
    server.tube().trouble = vec![Trouble::Lost];
    server.tube().privacy = Some("private");
    let said = server.succeed(&["encode", "data.bin", "a.mp4", "--no-password", "--youtube"]);
    assert!(
        said.contains("made this video private instead of unlisted"),
        "{said}"
    );
    assert!(server.restore(1) == data);
}

#[test]
fn a_job_that_stops_leaves_nothing_on_youtube() {
    let server = Server::connected();
    server.file("data.bin", 40_000_000);
    let mut child = server
        .command(&["encode", "data.bin", "a.mp4", "--no-password", "--youtube"])
        .env("FILE2VIDEO_WORKER", "1")
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"\n").unwrap();
    let started = Instant::now();
    let arrived = || {
        let tube = server.tube();
        tube.videos
            .first()
            .is_some_and(|video| !video.data.is_empty())
    };
    while !arrived() {
        assert!(started.elapsed() < Duration::from_secs(60));
        assert!(child.try_wait().unwrap().is_none(), "it was ready already");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(stdin);
    assert!(!child.wait().unwrap().success());
    let tube = server.tube();
    assert!(tube.videos[0].dropped && !tube.videos[0].whole);
    assert!(!server.path("a.mp4").exists());
}

#[test]
fn the_window_can_follow_everything() {
    let server = Server::connected();
    let data = server.file("data.bin", 40_000_000);
    server.tube().trouble = vec![Trouble::Half];
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password"];
    let mut child = server
        .command(&[&arguments[..], &["--verify", "--youtube"]].concat())
        .env("FILE2VIDEO_WORKER", "1")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"\n").unwrap();
    let output = child.wait_with_output().unwrap();
    drop(stdin);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    let place = |text: &str| {
        said.find(text)
            .unwrap_or_else(|| panic!("no {text}: {said}"))
    };
    let (make, check) = (place("@phase\tmake"), place("@phase\tcheck"));
    assert!(make < check && check < place("@done"), "{said}");
    // The numbers of reading back come after that starts.
    assert!(said[check..].contains("@live\tData"), "{said}");
    let size = server.tube().videos[0].data.len().to_string();
    let last = said
        .lines()
        .rfind(|line| line.starts_with("@tube"))
        .unwrap();
    let fields: Vec<&str> = last.split('\t').collect();
    assert!(fields[2].parse::<u64>().unwrap() > size.parse().unwrap());
    assert_eq!(fields[3..5], [&size, &size], "{last}");
    // One piece came in two parts, and still is one.
    let count = size.parse::<u64>().unwrap().div_ceil(16 << 20);
    let pieces = format!("Pieces\t{count} of {count},");
    for text in [
        "Busy with\tready",
        &pieces,
        "100.0%",
        "sent again",
        "Who can see it",
    ] {
        assert!(last.contains(text), "{text}: {last}");
    }
    assert!(said.contains("@detail\tYouTube\tUploaded\t"), "{said}");
    assert!(server.restore(0) == data);
}

#[test]
fn parts_are_not_uploaded_twice() {
    let server = Server::connected();
    let data = server.file("data.bin", 300_000);
    server.tube().allowed = Some(1);
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password"];
    let arguments = [&arguments[..], &["--split", "200000", "--youtube"]].concat();
    let said = server.fail(&arguments);
    assert!(
        said.contains("quotaExceeded") && said.contains("tomorrow"),
        "{said}"
    );
    assert_eq!(server.tube().videos.len(), 1);
    server.tube().allowed = None;
    let said = server.succeed(&arguments);
    assert_eq!(server.tube().videos.len(), 2, "{said}");
    for number in 0..2 {
        let link = format!("watch?v=video-{number:05}");
        assert!(said.contains(&link), "{said}");
        let name = format!("part{number}.mp4");
        fs::write(server.path(&name), &server.tube().videos[number].data).unwrap();
    }
    server.succeed(&["decode", "part1.mp4", "part0.mp4", "restored.bin"]);
    assert!(fs::read(server.path("restored.bin")).unwrap() == data);
}

#[test]
fn another_account_gets_all_parts() {
    let server = Server::connected();
    server.file("data.bin", 300_000);
    server.tube().allowed = Some(1);
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password"];
    let arguments = [&arguments[..], &["--split", "200000", "--youtube"]].concat();
    server.fail(&arguments);
    server.tube().allowed = None;
    // The record of the first part stays, as when that upload ended after
    // somebody connected again.
    let account = fs::read_to_string(server.path("youtube.json")).unwrap();
    let account = account.replacen('{', r#"{"connection":"new","#, 1);
    fs::write(server.path("youtube.json"), account).unwrap();
    server.succeed(&arguments);
    assert_eq!(server.tube().videos.len(), 3);
}

#[test]
fn a_video_that_is_ready_can_be_uploaded() {
    let server = Server::connected();
    let data = server.file("data.bin", 50_000);
    server.succeed(&["encode", "data.bin", "a.mp4", "--no-password", "--online"]);
    let output = server.run(&["upload", "a.mp4", "--privacy", "public", "--json"]);
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{said}");
    assert!(said.contains(r#""privacy":"public""#), "{said}");
    assert!(said.contains("watch?v=video-00000"), "{said}");
    assert!(server.restore(0) == data);
    // This one would be destroyed.
    server.succeed(&["encode", "data.bin", "b.mp4", "--no-password"]);
    let said = server.fail(&["upload", "b.mp4"]);
    assert!(said.contains("does not survive YouTube"), "{said}");
}

#[test]
fn no_video_is_made_when_the_user_has_to_do_something_first() {
    let server = Server::connected();
    server.file("data.bin", 1000);
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password", "--youtube"];
    for (status, reason, advice) in [
        ("401 No", "youtubeSignupRequired", "/create_channel"),
        ("403 No", "accessNotConfigured", "youtube.googleapis.com"),
    ] {
        server.tube().refuses = Some((status, reason));
        let said = server.fail(&arguments);
        assert!(said.contains(advice), "{said}");
        assert!(!server.path("a.mp4").exists(), "{reason}");
    }
    // Waiting until tomorrow is not needed to have the video.
    server.tube().refuses = Some(("403 No", "quotaExceeded"));
    let said = server.fail(&arguments);
    assert!(said.contains("is ready, but is not on YouTube"), "{said}");
    assert!(server.path("a.mp4").exists());
    server.tube().refuses = None;
    server.succeed(&["upload", "a.mp4"]);
}

#[test]
fn another_website_still_gets_what_youtube_refuses() {
    let server = Server::connected();
    let data = server.file("data.bin", 300_000);
    let key = r#"{"key":"0123456789abcdef0123456789abcdef01234567","channel":null}"#;
    fs::write(server.path("rumble.json"), key).unwrap();
    let rumble = server::start(|request, _, to| {
        assert!(request.body.len() > 300_000);
        let text = r#"{"success":true,"url_monetized":"https://rumble.com/v1abc-a.html"}"#;
        server::answer(to, "200 OK", "", text);
        true
    });
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password"];
    let run = || {
        let _ = fs::remove_file(server.path("a.mp4"));
        let output = server
            .command(&[&arguments[..], &["--youtube", "--rumble", "--json"]].concat())
            .env("FILE2VIDEO_TEST_RUMBLE", rumble.to_string())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(said.contains("https://rumble.com/v1abc-a.html"), "{said}");
        let json = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.success(), said, json)
    };
    // Both at the same time.
    let (good, said, json) = run();
    assert!(good && said.contains("a.mp4 is on YouTube"), "{said}");
    for website in ["youtube", "rumble"] {
        assert!(json.contains(website), "{json}");
    }
    assert!(server.restore(0) == data);
    // Without a channel the video is still useful.
    server.tube().refuses = Some(("401 No", "youtubeSignupRequired"));
    let (good, said, _) = run();
    assert!(!good && said.contains("no YouTube channel yet"), "{said}");
    assert!(said.contains("is ready, but is not on YouTube"), "{said}");
    // Also for a website where the user uploads it.
    fs::remove_file(server.path("a.mp4")).unwrap();
    let said = server.fail(&[&arguments[..], &["--youtube", "--site", "rutube"]].concat());
    assert!(said.contains("is ready, but is not on YouTube"), "{said}");
    assert!(server.path("a.mp4").exists());
}

#[test]
fn a_late_refusal_stops_the_work() {
    let server = Server::connected();
    server.file("data.bin", 40_000_000);
    server.tube().refuses = Some(("401 No", "youtubeSignupRequired"));
    // The job starts with the video before that.
    server.tube().slow = Duration::from_secs(4);
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password", "--youtube"];
    let said = server.fail(&arguments);
    assert!(said.contains("no YouTube channel yet"), "{said}");
    assert!(!said.contains("is ready"), "{said}");
    assert!(!server.path("a.mp4").exists());
}

#[test]
fn a_video_that_is_made_is_still_checked_after_a_refusal() {
    let server = Server::connected();
    let data = server.file("data.bin", 10_000_000);
    server.tube().refuses = Some(("401 No", "youtubeSignupRequired"));
    let (release, hold) = channel();
    server.tube().hold = Some(hold);
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password", "--youtube"];
    let mut child = server
        .command(&[&arguments[..], &["--verify"]].concat())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut release = Some(release);
    let mut said = String::new();
    for line in BufReader::new(child.stderr.take().unwrap()).lines() {
        said += &line.unwrap();
        said.push('\n');
        if said.contains("Wrote ") {
            // The refusal comes while the video is read back.
            release = None;
        }
    }
    assert!(release.is_none(), "{said}");
    assert!(!child.wait().unwrap().success(), "{said}");
    assert!(said.contains("is ready, but is not on YouTube"), "{said}");
    assert!(!said.contains("does not give the file back"), "{said}");
    server.succeed(&["decode", "a.mp4", "restored.bin"]);
    assert!(fs::read(server.path("restored.bin")).unwrap() == data);
}

#[test]
fn the_user_is_asked_once_to_make_a_channel() {
    let server = Server::connected();
    server.file("data.bin", 1000);
    for name in ["a.mp4", "b.mp4"] {
        server.succeed(&["encode", "data.bin", name, "--no-password", "--online"]);
    }
    server.tube().refuses = Some(("401 No", "youtubeSignupRequired"));
    let mut child = server
        .command(&["upload", "a.mp4", "b.mp4"])
        .env("FILE2VIDEO_WORKER", "1")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"\n").unwrap();
    let output = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{said}");
    assert_eq!(said.matches("@page\thttps").count(), 1, "{said}");
    for name in ["a.mp4", "b.mp4"] {
        let left = format!("{name} is ready, but is not on YouTube");
        assert!(said.contains(&left), "{said}");
    }
}

#[test]
fn an_upload_of_an_earlier_part_also_gives_the_answer() {
    let server = Server::connected();
    let data = server.file("data.bin", 300_000);
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password"];
    let arguments = [&arguments[..], &["--split", "200000", "--youtube"]].concat();
    // Both videos are made, but neither is uploaded.
    server.tube().allowed = Some(0);
    server.fail(&arguments);
    server.tube().allowed = None;
    let parts = || {
        let files = fs::read_dir(server.folder.path()).unwrap().flatten();
        let names = files.map(|file| file.file_name().into_string().unwrap());
        let mut names: Vec<_> = names.filter(|name| name.ends_with(".mp4")).collect();
        names.sort();
        names
    };
    let all = parts();
    assert_eq!(all.len(), 2, "{all:?}");
    fs::remove_file(server.path(&all[1])).unwrap();
    server.tube().refuses = Some(("401 No", "youtubeSignupRequired"));
    let again = [&arguments[..], &["--missing", "again"]].concat();
    let said = server.fail(&again);
    assert!(said.contains("no YouTube channel yet"), "{said}");
    assert_eq!(parts(), all[..1], "{said}");
    server.tube().refuses = None;
    server.succeed(&again);
    let sent = server.tube().videos.len();
    for number in 0..sent {
        let name = format!("got{number}.mp4");
        fs::write(server.path(&name), &server.tube().videos[number].data).unwrap();
    }
    assert_eq!(sent, 2);
    server.succeed(&["decode", "got0.mp4", "got1.mp4", "restored.bin"]);
    assert!(fs::read(server.path("restored.bin")).unwrap() == data);
}

#[test]
fn a_job_goes_on_when_the_user_made_a_channel() {
    let server = Server::connected();
    let data = server.file("data.bin", 1000);
    server.tube().refuses = Some(("401 No", "youtubeSignupRequired"));
    let mut child = server
        .command(&["encode", "data.bin", "a.mp4", "--no-password", "--youtube"])
        .env("FILE2VIDEO_WORKER", "1")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"\n").unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut until = |start: &str| {
        lines
            .find_map(|line| line.ok().filter(|line| line.starts_with(start)))
            .expect(start)
    };
    assert!(until("@page").ends_with("/create_channel"));
    // It waits before the work.
    std::thread::sleep(Duration::from_millis(500));
    assert!(!server.path("a.mp4").exists());
    server.tube().refuses = None;
    assert_eq!(until("@page"), "@page\t");
    // Either can be first.
    let more: Vec<String> = lines.map(Result::unwrap).collect();
    for start in ["@link", "@done"] {
        assert!(more.iter().any(|line| line.starts_with(start)), "{start}");
    }
    assert!(child.wait().unwrap().success());
    drop(stdin);
    assert_eq!(server.tube().videos.len(), 1);
    assert!(server.restore(0) == data);
}

#[test]
fn the_command_line_tells_how_to_register_at_google() {
    let server = Server::start();
    let home = server.path("home");
    fs::create_dir_all(home.join("Downloads")).unwrap();
    let mut command = server.command(&["youtube", "connect"]);
    command.env("HOME", &home).env("USERPROFILE", &home);
    let output = command.output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success(), "{said}");
    for text in [
        "/personal",
        "youtube.googleapis.com",
        "Desktop app",
        "--client",
    ] {
        assert!(said.contains(text), "{said}");
    }
}

#[test]
fn an_account_is_connected_and_forgotten() {
    let server = Server::start();
    let said = server.fail(&["youtube", "status"]);
    assert!(said.contains("not connected"), "{said}");
    server.file("data.bin", 1000);
    let said = server.fail(&["encode", "data.bin", "a.mp4", "--no-password", "--youtube"]);
    assert!(said.contains("not connected"), "{said}");
    assert!(!server.path("a.mp4").exists());

    let client = r#"{"installed":{"client_id":"me.apps","client_secret":"s","project_id":"mine"}}"#;
    fs::write(server.path("client.json"), client).unwrap();
    // Left by an earlier account.
    fs::write(server.path("uploads.json"), "[]").unwrap();
    let mut child = server
        .command(&["youtube", "connect", "--client", "client.json"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let page = lines
        .find_map(|line| line.ok().filter(|line| line.starts_with("http://")))
        .unwrap();
    let field = |name: &str| {
        let (_, query) = page.split_once('?').unwrap();
        let mut fields = query.split('&').filter_map(|field| field.split_once('='));
        fields.find(|(key, _)| *key == name).unwrap().1.to_owned()
    };
    assert_eq!(field("client_id"), "me.apps");
    assert_eq!(field("code_challenge_method"), "S256");
    let port = field("redirect_uri")
        .rsplit_once("%3A")
        .unwrap()
        .1
        .to_owned();
    let visit = |path: &str| {
        let mut browser = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        write!(browser, "GET {path} HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        let mut page = String::new();
        browser.read_to_string(&mut page).unwrap();
        page
    };
    // Another page cannot connect its own account.
    assert!(visit("/?state=guess&code=other").contains("404"));
    let state = field("state");
    let page = visit(&format!("/?state={state}&code=the%2Fcode"));
    assert!(page.contains("is connected to YouTube"), "{page}");
    assert!(child.wait().unwrap().success());
    assert!(server.tube().forms[0].contains("code_verifier="));
    let saved = fs::read_to_string(server.path("youtube.json")).unwrap();
    assert!(saved.contains(r#""connection":""#));
    assert!(!server.path("uploads.json").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = fs::metadata(server.path("youtube.json")).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
    server.succeed(&["youtube", "status"]);
    // Connecting checked the account at once. That may not begin a video:
    // YouTube Studio keeps showing one that was taken back.
    assert_eq!(server.tube().checks, 1);
    assert!(server.tube().videos.is_empty());
    // The advice leads to the right project.
    server.tube().refuses = Some(("403 No", "accessNotConfigured"));
    let said = server.fail(&["encode", "data.bin", "a.mp4", "--no-password", "--youtube"]);
    assert!(said.contains("googleapis.com?project=mine"), "{said}");
    fs::write(server.path("uploads.json"), "[]").unwrap();
    server.succeed(&["youtube", "disconnect"]);
    // Which files are on YouTube is nobody's business any more.
    assert!(!server.path("uploads.json").exists());
    // The registration at Google stays, but the permission does not.
    let left = fs::read_to_string(server.path("youtube.json")).unwrap();
    assert!(left.contains("me.apps") && !left.contains("stays"));
    let said = server.fail(&["youtube", "status"]);
    assert!(said.contains("not connected"), "{said}");
    assert!(server.tube().forms.last().unwrap().contains("token=stays"));
}

/// Connects an account; gives whether that worked, and what it said.
fn connect(server: &Server, options: &[&str]) -> (bool, String) {
    let client = r#"{"installed":{"client_id":"me.apps","client_secret":"s","project_id":"mine"}}"#;
    fs::write(server.path("client.json"), client).unwrap();
    let start = ["youtube", "connect", "--client", "client.json"];
    let mut child = server
        .command(&[&start[..], options].concat())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let page = lines
        .find_map(|line| line.ok().filter(|line| line.starts_with("http://")))
        .unwrap();
    let after = |start: &str| {
        let (_, rest) = page.split_once(start).unwrap();
        rest.split('&').next().unwrap().to_owned()
    };
    let (state, here) = (after("&state="), after("redirect_uri="));
    let (_, port) = here.rsplit_once("%3A").unwrap();
    let mut browser = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    let line = format!("GET /?state={state}&code=the%2Fcode HTTP/1.1");
    write!(browser, "{line}\r\nHost: a\r\n\r\n").unwrap();
    browser.read_to_string(&mut String::new()).unwrap();
    let said: Vec<String> = lines.map(Result::unwrap).collect();
    (child.wait().unwrap().success(), said.join("\n"))
}

#[test]
fn connecting_says_what_is_missing() {
    let server = Server::start();
    server.tube().refuses = Some(("403 No", "accessNotConfigured"));
    let (good, said) = connect(&server, &[]);
    assert!(!good, "{said}");
    assert!(said.contains("googleapis.com?project=mine"), "{said}");
    assert!(server.tube().videos.is_empty());
}

#[test]
fn connecting_ends_when_youtube_has_no_useful_answer() {
    let server = Server::start();
    server.tube().refuses = Some(("503 No", "backendError"));
    let started = Instant::now();
    let (good, said) = connect(&server, &["--no-browser"]);
    assert!(good && said.contains("Connected to YouTube"), "{said}");
    assert!(said.contains("backendError"), "{said}");
    // There is one limit for all attempts together.
    server.tube().slow = Duration::from_millis(4500);
    let before = server.tube().checks;
    let (good, said) = connect(&server, &[]);
    assert!(good, "{said}");
    assert_eq!(server.tube().checks, before + 1);
    server.tube().slow = Duration::ZERO;
    // And when it says nothing at all.
    let (release, hold) = channel();
    server.tube().hold = Some(hold);
    let (good, said) = connect(&server, &[]);
    assert!(good && said.contains("Connected to YouTube"), "{said}");
    assert!(said.contains("the first upload checks it again"), "{said}");
    assert!(started.elapsed() < Duration::from_secs(60));
    drop(release);
}

#[test]
fn nothing_is_remembered_for_an_account_that_is_gone() {
    let server = Server::connected();
    server.file("data.bin", 50_000);
    server.succeed(&["encode", "data.bin", "a.mp4", "--no-password", "--online"]);
    server.succeed(&["upload", "a.mp4"]);
    assert!(server.path("uploads.json").exists());
    fs::remove_file(server.path("uploads.json")).unwrap();
    // Now somebody disconnects before the upload is ready.
    let file = server.path("youtube.json");
    let connected = fs::read(&file).unwrap();
    let account = r#"{"client_id":"me","client_secret":"s"}"#;
    server.tube().changes = Some((file.clone(), account));
    server.succeed(&["upload", "a.mp4"]);
    assert!(!server.path("uploads.json").exists());
    // Or connects another account, which has uploaded something already.
    fs::write(&file, connected).unwrap();
    let list = r#"[{"connection":"new"}]"#;
    fs::write(server.path("uploads.json"), list).unwrap();
    let account =
        r#"{"client_id":"me","client_secret":"s","refresh_token":"stays","connection":"new"}"#;
    server.tube().changes = Some((file, account));
    server.succeed(&["upload", "a.mp4"]);
    let left = fs::read_to_string(server.path("uploads.json")).unwrap();
    assert_eq!(left, list);
}

#[test]
fn disconnecting_again_removes_what_was_left() {
    let server = Server::connected();
    // This is not a file, so it cannot be removed like one.
    fs::create_dir(server.path("uploads.json")).unwrap();
    let said = server.fail(&["youtube", "disconnect"]);
    assert!(said.contains("uploads.json"), "{said}");
    let left = fs::read_to_string(server.path("youtube.json")).unwrap();
    assert!(!left.contains("stays"));
    fs::remove_dir(server.path("uploads.json")).unwrap();
    // The same is left when an upload is stopped while it writes this.
    fs::write(server.path("uploads.json"), "[]").unwrap();
    server.succeed(&["youtube", "disconnect"]);
    assert!(!server.path("uploads.json").exists());
}

/// Makes something that behaves like yt-dlp and gives this video.
#[cfg(unix)]
fn imitation(server: &Server, video: &std::path::Path) -> PathBuf {
    let path = server.path("yt-dlp");
    let script = format!(
        r#"#!/bin/sh
for last; do :; done
echo "$last" >> links.txt
case "$last" in *private*) echo "ERROR: [youtube] x: Private video. Sign in" >&2; exit 1;; esac
echo "@progress 10 NA 100.5"
cp "{}" file2video-x.mp4
echo "@ready 1920x1080 vp9 file2video-x.mp4"
"#,
        video.display()
    );
    common::make_script(&path, script);
    path
}

#[cfg(unix)]
#[test]
fn a_link_is_downloaded_and_restored() {
    let server = Server::start();
    let data = server.file("data.bin", 50_000);
    fs::write(server.path("password"), "secret").unwrap();
    let password = ["--password-file", "password"];
    server.succeed(&[&["encode", "data.bin", "a.mp4", "--online"], &password[..]].concat());
    let program = imitation(&server, &server.path("a.mp4"));
    let link = "https://youtu.be/abcdefghijk?si=track";
    let run = |arguments: &[&str]| {
        let mut command = server.command(arguments);
        let output = command.env("FILE2VIDEO_YT_DLP", &program).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), said)
    };
    // Without the password the download stays for the next time.
    let (worked, said) = run(&["decode", link, "b.bin", "--no-download"]);
    assert!(!worked && said.contains("file2video-x.mp4"), "{said}");
    assert!(server.path("file2video-x.mp4").exists());
    let (worked, said) = run(&[&["decode", link, "b.bin"], &password[..]].concat());
    assert!(worked, "{said}");
    assert!(fs::read(server.path("b.bin")).unwrap() == data);
    assert!(!server.path("file2video-x.mp4").exists());
    // Only the name of the video goes to the other program.
    let links = fs::read_to_string(server.path("links.txt")).unwrap();
    assert!(
        links
            .lines()
            .all(|line| line == "https://www.youtube.com/watch?v=abcdefghijk")
    );

    let (worked, said) = run(&["decode", "https://youtu.be/private1234", "c.bin"]);
    assert!(!worked && said.contains("make it unlisted"), "{said}");
    let (worked, said) = run(&["decode", "https://example.com/a", "c.bin"]);
    assert!(
        !worked && said.contains("not a link to a video on YouTube"),
        "{said}"
    );
}

/// Like YouTube while it works on a new video: every look at it takes the next
/// of these versions, and the last one stays.
#[cfg(unix)]
fn slow_imitation(server: &Server, looks: &[&str]) -> PathBuf {
    let path = server.path("yt-dlp");
    for (number, look) in looks.iter().enumerate() {
        fs::write(server.path(&format!("look{number}")), look).unwrap();
    }
    let folder = server.folder.path().display();
    let last = looks.len() - 1;
    let script = format!(
        r#"#!/bin/sh
here="{folder}"
case " $* " in
*" --dump-json "*)
    number=$(cat "$here/looks" 2>/dev/null || echo 0)
    echo "look $number" >> "$here/asked"
    [ "$number" -lt {last} ] && echo $((number + 1)) > "$here/looks"
    look=$(cat "$here/look$number")
    case "$look" in ERROR*) echo "$look" >&2; exit 1;; esac
    echo "$look";;
*" --output=start."*)
    echo "start" >> "$here/asked"
    if rm "$here/broken" 2>/dev/null; then echo "ERROR: HTTP Error 403" >&2; exit 1; fi
    cp "$here/small.mp4" start.mp4;;
*)
    echo "download" >> "$here/asked"
    if rm "$here/broken" 2>/dev/null; then echo "ERROR: HTTP Error 403" >&2; exit 1; fi
    cp "$here/a.mp4" file2video-x.mp4
    echo "@ready 1920x1080 vp9 file2video-x.mp4";;
esac
"#
    );
    common::make_script(&path, script);
    path
}

#[cfg(unix)]
const BUSY: &str = "ERROR: [youtube] x: Video unavailable. We're processing this video.";
#[cfg(unix)]
const SMALL: &str = r#"{"duration":60,"formats":[{"format_id":"18","width":640,"height":360,"vcodec":"avc1","tbr":500}]}"#;
#[cfg(unix)]
const LARGE: &str = r#"{"duration":60,"formats":[{"format_id":"18","width":640,"height":360,"vcodec":"avc1"},{"format_id":"248","width":1920,"height":1080,"vcodec":"vp9"}]}"#;

#[cfg(unix)]
#[test]
fn restoring_waits_until_youtube_is_ready() {
    let server = Server::start();
    let data = server.file("data.bin", 50_000);
    server.succeed(&["encode", "data.bin", "a.mp4", "--online", "--no-password"]);
    let small = Command::new("ffmpeg")
        .args(["-v", "error", "-i", "a.mp4", "-vf", "scale=-2:360"])
        .args(["-c:v", "libx264", "-b:v", "500k", "small.mp4"])
        .current_dir(server.folder.path())
        .status();
    assert!(small.unwrap().success());
    let program = slow_imitation(&server, &[BUSY, SMALL, SMALL, LARGE]);
    let run = |arguments: &[&str]| {
        let mut command = server.command(arguments);
        let output = command.env("FILE2VIDEO_YT_DLP", &program).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{said}");
        let asked = fs::read_to_string(server.path("asked")).unwrap();
        fs::remove_file(server.path("asked")).unwrap();
        (said, asked)
    };
    let link = "https://youtu.be/abcdefghijk";
    let (said, asked) = run(&["decode", link, "b.bin"]);
    // The small version was enough to know how large the original is, once.
    assert_eq!(asked, "look 0\nlook 1\nstart\nlook 2\nlook 3\ndownload\n");
    for text in [
        "YouTube is still working on this video",
        "YouTube has now: nothing yet",
        "YouTube has now: 360p. Your file needs: 1080p",
        "min left; this is an estimate",
        "YouTube is ready with the video",
    ] {
        assert!(said.contains(text), "{text}: {said}");
    }
    assert!(fs::read(server.path("b.bin")).unwrap() == data);
    // It is ready now, so nobody has to wait. Reading the start fails once,
    // which says nothing about the size. The wait and the work share threads.
    fs::write(server.path("broken"), "").unwrap();
    let (said, asked) = run(&["decode", link, "c.bin", "--threads", "2"]);
    assert!(!said.contains("still working"), "{said}");
    assert_eq!(asked, "look 3\nstart\nstart\ndownload\n");
    fs::remove_file(server.path("looks")).unwrap();
    let (said, asked) = run(&["decode", link, "d.bin", "--no-wait"]);
    assert_eq!(asked, "download\n", "{said}");
}

#[cfg(unix)]
#[test]
fn an_unknown_size_is_not_guessed() {
    // With a wide picture, 1080p has somewhat fewer rows.
    for height in [1078, 1080] {
        let server = Server::start();
        let look = LARGE.replace("1080", &height.to_string());
        // There is no small.mp4, so reading the start fails every time.
        let program = slow_imitation(&server, &[&look]);
        let output = server
            .command(&["decode", "https://youtu.be/abcdefghijk", "b.bin"])
            .arg("--no-download")
            .env("FILE2VIDEO_YT_DLP", &program)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let asked = fs::read_to_string(server.path("asked")).unwrap();
        assert_eq!(asked, "look 0\nstart\nstart\nstart\n", "{height}");
    }
}

#[cfg(unix)]
#[test]
fn somebody_can_stop_waiting() {
    let server = Server::start();
    server.file("data.bin", 50_000);
    server.succeed(&["encode", "data.bin", "a.mp4", "--online", "--no-password"]);
    let program = slow_imitation(&server, &[BUSY]);
    let start = || {
        server
            .command(&["verify", "https://youtu.be/abcdefghijk"])
            .env("FILE2VIDEO_YT_DLP", &program)
            .env("FILE2VIDEO_WORKER", "1")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    for goes_on in [true, false] {
        let mut child = start();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"\n").unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        lines
            .find(|line| line.as_ref().is_ok_and(|line| line.starts_with("@wait\t")))
            .unwrap()
            .unwrap();
        if goes_on {
            // The first download fails, and the next one does not wait again.
            fs::write(server.path("broken"), "").unwrap();
            stdin.write_all(b"now\n").unwrap();
        } else {
            drop(stdin);
        }
        let said: Vec<String> = lines.map(Result::unwrap).collect();
        assert_eq!(child.wait().unwrap().success(), goes_on, "{said:?}");
        let asked = fs::read_to_string(server.path("asked")).unwrap();
        let downloads = if goes_on { "download\ndownload\n" } else { "" };
        let looks = asked.strip_suffix(downloads).unwrap();
        assert!(looks.lines().all(|line| line == "look 0"), "{asked}");
        fs::remove_file(server.path("asked")).unwrap();
    }
}
