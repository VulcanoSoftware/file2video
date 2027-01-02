//! Uploads to and downloads from an imitation of Odysee on this computer.

#[cfg(unix)]
mod common;
mod server;

use server::{Request, answer};
use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// What goes wrong with a piece of a video.
#[derive(Clone, Copy, PartialEq)]
enum Trouble {
    /// Only half of it arrives.
    Half,
    /// It arrives, but the answer does not.
    NoAnswer,
    Busy,
    /// The permission ended.
    Expired,
    /// The whole upload is forgotten.
    Lost,
}

#[derive(Default)]
struct Video {
    about: String,
    size: usize,
    data: Vec<u8>,
}

struct Site {
    /// Whether Odysee knows the email address.
    known: bool,
    /// How often somebody looks before the link in the email is pressed.
    clicks: Option<usize>,
    channels: &'static str,
    videos: Vec<Video>,
    trouble: Vec<Trouble>,
    /// What was published, and how often somebody asks before that is ready.
    published: Vec<serde_json::Value>,
    busy: usize,
    /// Why nothing can be published.
    refuses: Option<&'static str>,
    /// It publishes, but does not say so.
    silent: bool,
    /// The same, but already when it is asked to publish.
    mute: bool,
    /// The login ends when it should publish, or when it makes a link.
    ended: Option<&'static str>,
    /// It answers something empty when it should publish, or later.
    empty: (bool, Option<&'static str>),
    /// It makes no link for others.
    secret: bool,
    asked: Vec<String>,
}

struct Server {
    port: u16,
    site: Arc<Mutex<Site>>,
    folder: tempfile::TempDir,
}

const ONE: &str = r#"[{"name":"@me","claim_id":"c1"}]"#;
const ID: &str = "e7d93d772bd87e2b62d5ab993c1c3ced86ebb396";

impl Server {
    fn start() -> Self {
        let site = Arc::new(Mutex::new(Site {
            known: true,
            clicks: Some(2),
            channels: ONE,
            videos: Vec::new(),
            trouble: Vec::new(),
            published: Vec::new(),
            busy: 2,
            refuses: None,
            silent: false,
            mute: false,
            ended: None,
            empty: (false, None),
            secret: false,
            asked: Vec::new(),
        }));
        let shared = site.clone();
        let port = server::start(move |request, port, to| handle(request, port, &shared, to));
        let folder = tempfile::tempdir().unwrap();
        Self { port, site, folder }
    }

    /// With an account that was connected before.
    fn connected() -> Self {
        let server = Self::start();
        fs::write(server.path("odysee.json"), r#"{"login":"me"}"#).unwrap();
        server
    }

    fn site(&self) -> MutexGuard<'_, Site> {
        self.site.lock().unwrap()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_file2video"));
        command
            .args(arguments)
            .current_dir(self.folder.path())
            .env("FILE2VIDEO_TEST_ODYSEE", self.port.to_string())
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

    fn file(&self, name: &str, size: usize) -> Vec<u8> {
        let data = server::noise(size);
        fs::write(self.path(name), &data).unwrap();
        data
    }

    /// Restores what arrived at Odysee.
    fn restore(&self, video: usize) -> Vec<u8> {
        fs::write(self.path("arrived.mp4"), &self.site().videos[video].data).unwrap();
        let _ = fs::remove_file(self.path("restored.bin"));
        self.succeed(&["decode", "arrived.mp4", "restored.bin"]);
        fs::read(self.path("restored.bin")).unwrap()
    }
}

/// Answers one request; false when the connection breaks.
fn handle(request: &Request, port: u16, site: &Mutex<Site>, to: &mut TcpStream) -> bool {
    let mut words = request.line.split(' ');
    let (method, path) = (words.next().unwrap(), words.next().unwrap());
    let field = |name: &str| request.fields.get(name).map_or("", String::as_str);
    let text = String::from_utf8_lossy(&request.body).into_owned();
    let mut site = site.lock().unwrap();
    if let Some(action) = path.strip_prefix("/accounts/") {
        assert_eq!(method, "POST");
        site.asked.push(format!("{action}?{text}"));
        let good = |data: &str| format!(r#"{{"success":true,"error":null,"data":{data}}}"#);
        let bad = r#"{"success":false,"error":"no","data":null}"#;
        if action == "user/new" {
            assert!(text.contains("app_id="));
            answer(to, "200 OK", "", &good(r#"{"auth_token":"me"}"#));
            return true;
        }
        assert!(text.contains("auth_token=me"), "{text}");
        match action {
            "user/exists" if !site.known => answer(to, "404 No", "", bad),
            // An account without a password.
            "user/exists" => answer(to, "412 No", "", bad),
            "user/signin" => answer(to, "409 No", "", bad),
            "user_email/resend_token" => {
                assert!(text.contains("email=me%2Bvideo%40example.com"), "{text}");
                answer(to, "200 OK", "", &good("true"));
            }
            "user/me" => {
                site.clicks = site.clicks.map(|clicks| clicks.saturating_sub(1));
                let ready = site.clicks == Some(0);
                answer(
                    to,
                    "200 OK",
                    "",
                    &good(&format!(r#"{{"id":1,"has_verified_email":{ready}}}"#)),
                );
            }
            "user/signout" => answer(to, "200 OK", "", &good("true")),
            _ => panic!("{action}"),
        }
        return true;
    }
    if let Some(action) = path.strip_prefix("/videos/") {
        if field("x-lbry-auth-token") != "me" || method == "POST" && site.ended == Some(action) {
            answer(to, "401 Who", "", r#"{"status":"auth_error"}"#);
            return true;
        }
        let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        match (method, action) {
            ("POST", "proxy?m=channel_list") => {
                let items = site.channels;
                let body = format!(r#"{{"jsonrpc":"2.0","result":{{"items":{items}}}}}"#);
                answer(to, "200 OK", "", &body);
            }
            ("POST", "proxy?m=channel_sign") => {
                let hex: String = ID.bytes().map(|byte| format!("{byte:02x}")).collect();
                assert_eq!(json["params"]["hexdata"], hex.as_str());
                assert_eq!(json["params"]["channel_id"], "c1");
                if site.secret {
                    answer(to, "200 OK", "", r#"{"error":{"message":"no"}}"#);
                    return true;
                }
                let body = r#"{"result":{"signature":"0af","signing_ts":"17"}}"#;
                answer(to, "200 OK", "", body);
            }
            ("POST", "asynqueries/uploads/") => {
                let body = format!(
                    r#"{{"status":"upload_token_created","payload":{{"token":"go","location":"http://127.0.0.1:{port}/uploads/"}}}}"#
                );
                answer(to, "200 OK", "", &body);
            }
            ("POST", "asynqueries/") => {
                assert_eq!(json["method"], "stream_create");
                site.published.push(json["params"].clone());
                if site.mute {
                    return false;
                }
                let body = match site.empty.0 {
                    true => "{}",
                    false => r#"{"status":"query_created","payload":{"query_id":"q7"}}"#,
                };
                answer(to, "201 Made", "", body);
            }
            ("GET", "asynqueries/q7") => {
                if site.silent {
                    answer(to, "500 Oops", "", "");
                } else if let Some(body) = site.empty.1 {
                    answer(to, "200 OK", "", body);
                } else if site.busy > 0 {
                    site.busy -= 1;
                    answer(to, "204 Busy", "", "");
                } else if let Some(reason) = site.refuses {
                    let body = format!(r#"{{"error":{{"code":-32500,"message":"{reason}"}}}}"#);
                    answer(to, "200 OK", "", &body);
                } else {
                    let name = &site.published.last().unwrap()["name"];
                    let body = format!(
                        r#"{{"result":{{"outputs":[{{"name":{name},"claim_id":"{ID}"}}]}}}}"#
                    );
                    answer(to, "200 OK", "", &body);
                }
            }
            _ => panic!("{}", request.line),
        }
        return true;
    }
    assert_eq!(field("tus-resumable"), "1.0.0");
    assert_eq!(field("authorization"), "Bearer go");
    if (method, path) == ("POST", "/uploads/") {
        site.videos.push(Video {
            about: field("upload-metadata").to_owned(),
            size: field("upload-length").parse().unwrap(),
            data: Vec::new(),
        });
        // A short address, as some servers give.
        let place = format!("Location: /uploads/{}\r\n", site.videos.len() - 1);
        answer(to, "201 Made", &place, "");
        return true;
    }
    let number: usize = path.strip_prefix("/uploads/").unwrap().parse().unwrap();
    let mut trouble = None;
    if method == "PATCH" {
        trouble = site.trouble.pop();
        assert_eq!(field("content-type"), "application/offset+octet-stream");
        let offset: usize = field("upload-offset").parse().unwrap();
        assert_eq!(offset, site.videos[number].data.len(), "a gap");
        let data = match trouble {
            Some(Trouble::Half) => &request.body[..request.body.len() / 2],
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
            _ => &request.body[..],
        };
        site.videos[number].data.extend_from_slice(data);
    } else {
        assert_eq!(method, "HEAD");
    }
    if trouble == Some(Trouble::NoAnswer) {
        return false;
    }
    let video = &site.videos[number];
    assert!(video.data.len() <= video.size);
    let offset = format!("Upload-Offset: {}\r\n", video.data.len());
    answer(to, "200 OK", &offset, "");
    true
}

#[test]
fn a_small_video_goes_to_odysee_and_comes_back() {
    let server = Server::connected();
    let data = server.file("my secret.bin", 1_000_000);
    let said = server.succeed(&[
        "encode",
        "my secret.bin",
        "my secret.mp4",
        "--no-password",
        "--odysee",
    ]);
    // Odysee keeps the video as it is, so it does not have to be a large one.
    assert_eq!(
        fs::read(server.path("my secret.mp4")).unwrap(),
        server.site().videos[0].data
    );
    assert!(server.site().videos[0].data.len() < 1_100_000);
    assert!(server.restore(0) == data);
    let site = server.site();
    let published = &site.published[0];
    let name = published["name"].as_str().unwrap().to_owned();
    // The blockchain never forgets, so it learns nothing.
    assert!(name.starts_with("video-") && !published.to_string().contains("secret"));
    assert!(!site.videos[0].about.is_empty());
    assert_eq!(published["title"], "Video");
    assert_eq!(published["tags"][0], "c:unlisted");
    assert_eq!(published["channel_id"], "c1");
    assert_eq!(
        published["file_path"],
        format!("http://127.0.0.1:{}/uploads/0", server.port)
    );
    let link = format!("https://odysee.com/@me:c1/{name}:{ID}?signature=0af&signature_ts=17");
    assert!(said.contains(&link), "{said}");
}

#[test]
fn a_public_video_has_a_name() {
    let server = Server::connected();
    server.file("holiday.bin", 20_000);
    server.succeed(&["encode", "holiday.bin", "holiday.mp4", "--no-password"]);
    let said = server.succeed(&[
        "upload",
        "--to",
        "odysee",
        "--privacy",
        "public",
        "holiday.mp4",
    ]);
    assert!(!said.contains("signature"), "{said}");
    let site = server.site();
    assert_eq!(site.published[0]["title"], "holiday");
    assert_eq!(site.published[0]["tags"].as_array().unwrap().len(), 0);
    drop(site);
    let said = server.fail(&[
        "upload",
        "--to",
        "odysee",
        "--privacy",
        "private",
        "holiday.mp4",
    ]);
    assert!(said.contains("no private videos"), "{said}");
    let said = server.fail(&["upload", "--to", "rutube", "holiday.mp4"]);
    assert!(said.contains("https://studio.rutube.ru/"), "{said}");
}

#[test]
fn nobody_knows_whether_a_silent_website_published() {
    let server = Server::connected();
    server.file("holiday.bin", 5_000);
    server.site().silent = true;
    let encode = ["encode", "holiday.bin", "holiday.mp4", "--no-password"];
    let doubts = |said: String| {
        for part in [
            "it is not certain whether it is on Odysee",
            "look at your uploads there before",
            "but only when it is not there",
        ] {
            assert!(said.contains(part), "{said}");
        }
    };
    doubts(server.fail(&[&encode[..], &["--odysee"]].concat()));
    assert_eq!(server.site().published.len(), 1);
    // The answer can also get lost earlier.
    let upload = ["upload", "--to", "odysee", "holiday.mp4"];
    server.site().silent = false;
    server.site().mute = true;
    doubts(server.fail(&upload));
    assert_eq!(server.site().published.len(), 2);
    server.site().mute = false;
    // An empty answer is not a no.
    for empty in [
        (true, None),
        (false, Some("{}")),
        (false, Some(r#"{"result":true}"#)),
        (false, Some(r#"{"result":{"outputs":[]}}"#)),
    ] {
        server.site().empty = empty;
        doubts(server.fail(&upload));
    }
    server.site().empty = (false, None);
    // This one is certainly there, so nobody should send it again.
    server.site().secret = true;
    let said = server.fail(&upload);
    assert!(said.contains("is on Odysee, but"), "{said}");
    assert!(said.contains("press \"Share\""), "{said}");
    assert!(!said.contains("Upload it later"), "{said}");
}

#[test]
fn odysee_goes_on_when_somebody_stops() {
    let server = Server::connected();
    server.file("data.bin", 5_000);
    server.succeed(&["encode", "data.bin", "a.mp4", "--no-password"]);
    server.site().busy = usize::MAX;
    let mut child = server
        .command(&["upload", "--to", "odysee", "a.mp4"])
        .env("FILE2VIDEO_WORKER", "1")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"\n").unwrap();
    while server.site().published.is_empty() {
        assert!(child.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    // Most of the time it waits before it asks again.
    std::thread::sleep(Duration::from_millis(200));
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("@maybe\todysee\ta.mp4\n"), "{said}");
    assert!(!said.contains("@absent"), "{said}");
}

#[test]
fn a_login_can_end_halfway() {
    let server = Server::connected();
    server.file("data.bin", 5_000);
    server.succeed(&["encode", "data.bin", "a.mp4", "--no-password"]);
    fs::copy(server.path("a.mp4"), server.path("b.mp4")).unwrap();
    let upload = ["upload", "--to", "odysee", "a.mp4", "b.mp4"];
    // Odysee did not even look at it, so that is certain.
    server.site().ended = Some("asynqueries/");
    let said = server.fail(&upload);
    assert!(
        said.contains("a.mp4 is ready, but is not on Odysee"),
        "{said}"
    );
    assert!(said.contains("not connected to Odysee any more"), "{said}");
    assert!(!said.contains("not certain"), "{said}");
    assert!(server.site().published.is_empty());
    // The first one is there, but the second one never started.
    server.site().ended = Some("proxy?m=channel_sign");
    let said = server.fail(&upload);
    assert!(said.contains("a.mp4 is on Odysee, but"), "{said}");
    assert!(
        said.contains("b.mp4 is ready, but is not on Odysee"),
        "{said}"
    );
    assert!(said.contains("Upload it later"), "{said}");
    assert_eq!(server.site().published.len(), 1);
}

#[test]
fn a_broken_connection_goes_on() {
    for trouble in [
        vec![Trouble::Half],
        vec![Trouble::NoAnswer],
        vec![Trouble::Busy, Trouble::Expired],
        vec![Trouble::Lost],
    ] {
        let server = Server::connected();
        let data = server.file("data.bin", 60_000);
        server.succeed(&["encode", "data.bin", "a.mp4", "--no-password"]);
        let lost = trouble.contains(&Trouble::Lost);
        server.site().trouble = trouble;
        server.succeed(&["upload", "--to", "odysee", "a.mp4"]);
        assert!(server.site().trouble.is_empty());
        assert_eq!(server.site().videos.len(), 1 + usize::from(lost));
        assert!(server.restore(usize::from(lost)) == data);
    }
}

#[test]
fn a_file_in_parts_gets_several_links() {
    let server = Server::connected();
    server.file("data.bin", 60_000);
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password"];
    let said = server.succeed(&[&arguments[..], &["--odysee", "--split", "30000"]].concat());
    assert_eq!(said.matches("is on Odysee").count(), 2, "{said}");
    assert_eq!(server.site().published.len(), 2);
}

#[test]
fn a_refusal_is_explained_and_the_video_stays() {
    let server = Server::connected();
    server.file("data.bin", 20_000);
    server.site().refuses = Some("Not enough funds to cover this transaction.");
    let said = server.fail(&["encode", "data.bin", "a.mp4", "--no-password", "--odysee"]);
    assert!(said.contains("is ready, but is not on Odysee"), "{said}");
    assert!(said.contains("small deposit"), "{said}");
    assert!(server.path("a.mp4").exists());
}

#[test]
fn no_video_is_made_without_an_account_or_a_channel() {
    let server = Server::start();
    server.file("data.bin", 20_000);
    let arguments = ["encode", "data.bin", "a.mp4", "--no-password", "--odysee"];
    let said = server.fail(&arguments);
    assert!(said.contains("not connected to Odysee"), "{said}");
    fs::write(server.path("odysee.json"), r#"{"login":"me"}"#).unwrap();
    server.site().channels = "[]";
    let said = server.fail(&arguments);
    assert!(said.contains("no channel yet"), "{said}");
    // The login ended in the meantime.
    fs::write(server.path("odysee.json"), r#"{"login":"old"}"#).unwrap();
    let said = server.fail(&arguments);
    assert!(said.contains("not connected to Odysee any more"), "{said}");
    assert!(!server.path("a.mp4").exists());
}

#[test]
fn an_account_is_connected_with_an_email() {
    let server = Server::start();
    server.site().channels =
        r#"[{"name":"@me","claim_id":"c1"},{"name":"@Other","claim_id":"c2"}]"#;
    let email = ["odysee", "connect", "--email", " me+video@example.com "];
    let said = server.succeed(&email);
    assert!(said.contains("Videos go to @me"), "{said}");
    let account = fs::read_to_string(server.path("odysee.json")).unwrap();
    assert!(account.contains(r#""login":"me""#) && !account.contains("example.com"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(server.path("odysee.json")).unwrap();
        assert_eq!(mode.permissions().mode() & 0o77, 0);
    }
    server.succeed(&["odysee", "connect", "--channel", "other"]);
    let said = server.succeed(&["odysee", "status"]);
    assert!(said.contains("@Other"), "{said}");
    let said = server.fail(&["odysee", "connect", "--channel", "nobody"]);
    assert!(said.contains("it has @me, @Other"), "{said}");
    server.succeed(&["odysee", "status"]);
    server.succeed(&["odysee", "disconnect"]);
    assert!(!server.path("odysee.json").exists());
    let asked = server.site().asked.last().cloned().unwrap();
    assert!(asked.starts_with("user/signout"), "{asked}");
    let said = server.fail(&["odysee", "status"]);
    assert!(said.contains("not connected"), "{said}");
}

#[test]
fn an_unknown_address_or_no_answer_connects_nothing() {
    let server = Server::start();
    let said = server.fail(&["odysee", "connect", "--email", "nobody"]);
    assert!(said.contains("not an email address"), "{said}");
    let email = ["odysee", "connect", "--email", "me+video@example.com"];
    server.site().known = false;
    let said = server.fail(&email);
    assert!(said.contains("https://odysee.com/$/signup"), "{said}");
    server.site().known = true;
    server.site().clicks = None;
    let said = server.fail(&email);
    assert!(said.contains("nobody pressed the link"), "{said}");
    assert!(!server.path("odysee.json").exists());
}

/// The kinds of videos that a website destroys are refused before the work.
#[test]
fn a_video_for_a_website_is_of_the_right_kind() {
    let server = Server::start();
    server.file("data.bin", 5_000);
    let said = server.succeed(&[
        "encode",
        "data.bin",
        "a.mp4",
        "--no-password",
        "--site",
        "niconico",
    ]);
    assert!(said.contains("for websites"), "{said}");
    assert!(
        said.contains("Upload to Niconico: https://www.nicovideo.jp/"),
        "{said}"
    );
    let said = server.succeed(&[
        "encode",
        "data.bin",
        "b.mp4",
        "--no-password",
        "--site",
        "odysee",
    ]);
    assert!(!said.contains("for websites"), "{said}");
    let said = server.fail(&[
        "encode",
        "data.bin",
        "c.mp4",
        "--no-password",
        "--stealth",
        "fire",
        "--stealth-dense",
        "--site",
        "rumble",
    ]);
    assert!(
        said.contains("Rumble compresses every video again"),
        "{said}"
    );
    let said = server.fail(&[
        "encode",
        "data.bin",
        "c.mp4",
        "--no-password",
        "--split",
        "rutube",
    ]);
    assert!(said.contains("only works with --online"), "{said}");
}

#[cfg(unix)]
#[test]
fn links_of_other_websites_are_downloaded() {
    let server = Server::start();
    let data = server.file("data.bin", 50_000);
    server.succeed(&["encode", "data.bin", "a.mp4", "--no-password"]);
    // It works in a folder of its own.
    let script = r#"#!/bin/sh
echo "$@" >> "$FILE2VIDEO_SETTINGS/asked.txt"
cp "$FILE2VIDEO_SETTINGS/a.mp4" file2video-x.mp4
echo "@ready NAxNA NA file2video-x.mp4"
"#;
    common::make_script(&server.path("yt-dlp"), script);
    let run = |arguments: &[&str]| {
        let mut command = server.command(arguments);
        command.env("FILE2VIDEO_YT_DLP", server.path("yt-dlp"));
        let output = command.output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{said}");
        said
    };
    let link = "https://odysee.com/@me:c1/video-1:e7?signature=0af&signature_ts=17&x=1";
    let said = run(&["decode", link, "b.bin"]);
    assert!(
        said.contains("Odysee gave a video of an unknown size."),
        "{said}"
    );
    assert!(fs::read(server.path("b.bin")).unwrap() == data);
    run(&[
        "verify",
        "https://nico.ms/sm9",
        "--login-from",
        "firefox",
        "--original",
        "data.bin",
    ]);
    let asked = fs::read_to_string(server.path("asked.txt")).unwrap();
    let asked: Vec<&str> = asked.lines().collect();
    assert!(
        asked[0].ends_with("-- https://odysee.com/@me:c1/video-1:e7?signature=0af&signature_ts=17")
    );
    assert!(!asked[0].contains("--cookies"));
    assert!(asked[1].contains("--cookies-from-browser=firefox"));
    assert!(asked[1].ends_with("-- https://www.nicovideo.jp/watch/sm9"));
}
