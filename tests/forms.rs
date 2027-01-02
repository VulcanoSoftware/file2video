//! Uploads to imitations of VK Video and Rumble, which get a whole video in
//! one form.

mod server;

use server::{Request, answer};
use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Default)]
struct Site {
    /// The answers to the next uploads; a normal one when there are no more.
    answers: Vec<Reply>,
    /// What VK was asked, and with what.
    asked: Vec<String>,
    /// What came with a video, and the video itself.
    forms: Vec<String>,
    videos: Vec<Vec<u8>>,
    /// An error that VK gives to a question.
    refuses: Option<(&'static str, u32)>,
    /// VK makes a video, but does not say where it goes.
    nowhere: bool,
    /// VK does not say that it removed a video.
    keeps: bool,
    /// Closing this stops the program while it waits for the next answer.
    stop: Option<ChildStdin>,
    /// VK gives no permission for videos.
    no_videos: bool,
}

enum Reply {
    /// The connection ends after everything arrived.
    Silence,
    Text(&'static str, &'static str),
}

struct Server {
    port: u16,
    site: Arc<Mutex<Site>>,
    folder: tempfile::TempDir,
}

const KEY: &str = "0123456789abcdef0123456789abcdef01234567";

impl Server {
    /// With accounts at both websites.
    fn start() -> Self {
        let site = Arc::new(Mutex::new(Site::default()));
        let shared = site.clone();
        let port = server::start(move |request, port, to| handle(request, port, &shared, to));
        let folder = tempfile::tempdir().unwrap();
        let server = Self { port, site, folder };
        let vk = r#"{"app":"51234567","login":"me"}"#;
        fs::write(server.path("vk.json"), vk).unwrap();
        let rumble = format!(r#"{{"key":"{KEY}","channel":"12"}}"#);
        fs::write(server.path("rumble.json"), rumble).unwrap();
        fs::write(server.path("my secret.bin"), server::noise(3_000)).unwrap();
        server
    }

    fn site(&self) -> MutexGuard<'_, Site> {
        self.site.lock().unwrap()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// Runs the program, and gives what it said when it ends as it should.
    fn run(&self, good: bool, arguments: &[&str], typed: &str) -> String {
        self.run_as(false, good, arguments, typed)
    }

    /// As the window does it, or as somebody in a terminal.
    fn run_as(&self, window: bool, good: bool, arguments: &[&str], typed: &str) -> String {
        let mut child = Command::new(env!("CARGO_BIN_EXE_file2video"))
            .args(arguments)
            .current_dir(self.folder.path())
            .env("FILE2VIDEO_TEST_VK", self.port.to_string())
            .env("FILE2VIDEO_TEST_RUMBLE", self.port.to_string())
            .env("FILE2VIDEO_SETTINGS", self.folder.path())
            .env_remove("FILE2VIDEO_WORKER")
            .envs(window.then_some(("FILE2VIDEO_WORKER", "1")))
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // It may not read this.
        let _ = stdin.write_all(typed.as_bytes());
        // The window keeps it open, because closing it stops the work.
        let _open = window.then_some(stdin);
        let output = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(output.status.success(), good, "{arguments:?}: {said}");
        assert!(!said.contains(KEY) && !said.contains("vk1.a"), "{said}");
        said
    }

    fn encode(&self, good: bool, options: &[&str]) -> String {
        let start = ["encode", "my secret.bin", "my secret.mp4", "--no-password"];
        self.run(good, &[&start[..], options].concat(), "")
    }

    /// Restores what arrived.
    fn restores(&self, video: usize) {
        fs::write(self.path("arrived.mp4"), &self.site().videos[video]).unwrap();
        let _ = fs::remove_file(self.path("back.bin"));
        self.run(true, &["decode", "arrived.mp4", "back.bin"], "");
        let (back, right) = (self.path("back.bin"), self.path("my secret.bin"));
        assert!(fs::read(back).unwrap() == fs::read(right).unwrap());
    }
}

/// The fields before the video, and the video.
fn form(request: &Request, field: &str) -> (String, Vec<u8>) {
    let kind = &request.fields["content-type"];
    let border = kind.split_once("boundary=").unwrap().1;
    let find = |text: &str, from: usize| {
        let at = request.body[from..]
            .windows(text.len())
            .position(|part| part == text.as_bytes());
        from + at.unwrap_or_else(|| panic!("no {text}"))
    };
    let file = find(&format!("name=\"{field}\"; filename=\"video.mp4\""), 0);
    let start = find("\r\n\r\n", file) + 4;
    let last = format!("\r\n--{border}--\r\n");
    let end = request.body.len() - last.len();
    assert_eq!(&request.body[end..], last.as_bytes());
    let fields = String::from_utf8(request.body[..file].to_vec()).unwrap();
    (fields, request.body[start..end].to_vec())
}

fn handle(request: &Request, port: u16, site: &Mutex<Site>, to: &mut TcpStream) -> bool {
    let path = request.line.split(' ').nth(1).unwrap();
    assert!(request.line.starts_with("POST "));
    let mut site = site.lock().unwrap();
    let field = match path {
        "/upload" => Some("video"),
        "/spot" => Some("video_file"),
        _ => None,
    };
    if let Some(field) = field {
        let (fields, video) = form(request, field);
        site.forms.push(fields);
        site.videos.push(video);
        if let Some(stop) = site.stop.take() {
            drop(stop);
            // The program needs a moment to see that.
            std::thread::sleep(Duration::from_millis(500));
        }
        match site.answers.pop() {
            Some(Reply::Silence) => return false,
            Some(Reply::Text(status, text)) => answer(to, status, "", text),
            None if field == "video" => {
                let text = r#"{"success":true,"video_id":"abc","url_monetized":"https://rumble.com/v1abc-my-secret.html?mref=x"}"#;
                answer(to, "200 OK", "", text);
            }
            None => answer(to, "200 OK", "", r#"{"size":1,"video_id":77}"#),
        }
        return true;
    }
    let method = &path[1..];
    let text = String::from_utf8(request.body.clone()).unwrap();
    assert!(text.contains("v=5.199"));
    site.asked.push(format!("{method}?{text}"));
    if let Some((refused, code)) = site.refuses
        && refused == method
    {
        let text = format!(r#"{{"error":{{"error_code":{code},"error_msg":"No way"}}}}"#);
        answer(to, "200 OK", "", &text);
        return true;
    }
    let response = match method {
        "users.get" => r#"[{"first_name":"Some","last_name":"Body"}]"#.to_owned(),
        "account.getAppPermissions" if site.no_videos => "65536".to_owned(),
        "account.getAppPermissions" => "65552".to_owned(),
        "video.save" if site.nowhere => r#"{"owner_id":-5,"video_id":77}"#.to_owned(),
        "video.save" => format!(
            r#"{{"upload_url":"http://127.0.0.1:{port}/spot","owner_id":-5,"video_id":77,"access_key":"aaaa"}}"#
        ),
        "video.edit" => r#"{"success":1,"access_key":"bbbb"}"#.to_owned(),
        "video.delete" if site.keeps => "0".to_owned(),
        "video.delete" => "1".to_owned(),
        _ => panic!("{method}"),
    };
    answer(to, "200 OK", "", &format!(r#"{{"response":{response}}}"#));
    true
}

#[test]
fn a_video_goes_to_vk_and_comes_back() {
    let server = Server::start();
    let said = server.encode(true, &["--vk"]);
    assert!(
        said.contains("https://vkvideo.ru/video-5_77?list=bbbb"),
        "{said}"
    );
    server.restores(0);
    let site = server.site();
    let save = site.asked.iter().find(|asked| asked.contains("save"));
    let save = save.unwrap();
    // An unlisted video says nothing about the file.
    assert!(
        save.contains("name=Video&privacy_view=by_link&wallpost=0"),
        "{save}"
    );
    assert!(!site.forms[0].contains("secret") && !site.forms[0].contains("access_token"));
    drop(site);
    let public = ["upload", "--to", "vk", "--privacy", "public"];
    let said = server.run(true, &[&public[..], &["my secret.mp4"]].concat(), "");
    assert!(said.contains("https://vkvideo.ru/video-5_77\n"), "{said}");
    let asked = server.site().asked.join("\n");
    assert!(asked.contains("name=my%20secret&privacy_view=all"));
}

#[test]
fn vk_can_refuse_a_video() {
    let server = Server::start();
    // The empty video of a try that did not work goes away.
    server.site().answers = vec![Reply::Text("500 Busy", "")];
    server.encode(true, &["--vk"]);
    let count = |server: &Server, name: &str| {
        let site = server.site();
        site.asked
            .iter()
            .filter(|asked| asked.starts_with(name))
            .count()
    };
    assert_eq!(count(&server, "video.save"), 2);
    assert_eq!(count(&server, "video.delete"), 1);

    let upload = ["upload", "--to", "vk", "my secret.mp4"];
    server.site().answers = vec![Reply::Silence];
    let said = server.run(false, &upload, "");
    assert!(
        said.contains("it is not certain whether it is on VK Video"),
        "{said}"
    );
    assert!(said.contains("look at your videos there"), "{said}");
    // Nobody knows whether that one arrived, so it stays, and there is no
    // second one.
    assert_eq!(count(&server, "video.delete"), 1);
    assert_eq!(server.site().videos.len(), 3);

    server.site().answers = vec![Reply::Text("200 OK", "")];
    let said = server.run_as(true, false, &upload, "\n");
    assert!(said.contains("it is not certain whether"), "{said}");
    assert!(said.contains("@maybe\tvk\tmy secret.mp4\n"), "{said}");
    assert!(!said.contains("@absent"), "{said}");
    assert_eq!(count(&server, "video.delete"), 1);

    // Without a place there is no second try, and nothing stays behind.
    let saved = count(&server, "video.save");
    server.site().nowhere = true;
    let said = server.run_as(true, false, &upload, "\n");
    assert!(said.contains("@absent\tvk\tmy secret.mp4\n"), "{said}");
    assert!(said.contains("is ready, but is not on VK Video"), "{said}");
    assert_eq!(count(&server, "video.save"), saved + 1);
    assert_eq!(count(&server, "video.delete"), 2);
    server.site().nowhere = false;

    // When an empty video stays, more tries would only leave more of them.
    for keeps in [false, true] {
        let saved = count(&server, "video.save");
        server.site().refuses = (!keeps).then_some(("video.delete", 1));
        server.site().keeps = keeps;
        server.site().answers = vec![Reply::Text("500 Busy", "")];
        let said = server.run(false, &upload, "");
        assert!(said.contains("may keep an empty video"), "{said}");
        assert_eq!(count(&server, "video.save"), saved + 1);
    }

    // Then everybody might see it.
    server.site().refuses = Some(("video.edit", 204));
    let said = server.run(false, &upload, "");
    assert!(said.contains("look at its settings there"), "{said}");
    assert!(said.contains("is on VK Video, but"), "{said}");
    assert!(!said.contains("Upload it later"), "{said}");
}

#[test]
fn a_link_that_came_just_in_time_is_not_lost() {
    for (site, link, silent) in [
        ("rumble", "https://rumble.com/v1abc-my-secret.html", false),
        ("vk", "https://vkvideo.ru/video-5_77", false),
        // Without an answer, the video may be there as well.
        ("rumble", "", true),
        ("vk", "", true),
    ] {
        let server = Server::start();
        server.encode(true, &["--online"]);
        fs::copy(server.path("my secret.mp4"), server.path("b.mp4")).unwrap();
        let privacy = if site == "vk" { "unlisted" } else { "public" };
        // The server waits until it knows how to stop the program.
        let mut shared = server.site();
        if silent {
            shared.answers = vec![Reply::Silence];
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_file2video"))
            .args(["upload", "--to", site, "--privacy", privacy])
            .args(["my secret.mp4", "b.mp4"])
            .current_dir(server.folder.path())
            .env("FILE2VIDEO_TEST_VK", server.port.to_string())
            .env("FILE2VIDEO_TEST_RUMBLE", server.port.to_string())
            .env("FILE2VIDEO_SETTINGS", server.folder.path())
            .env("FILE2VIDEO_WORKER", "1")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"\n").unwrap();
        shared.stop = Some(stdin);
        drop(shared);
        let output = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{said}");
        let linked = format!("@link\t{site}\tmy secret.mp4\t");
        let right = format!("{linked}{link}\n");
        assert_eq!(said.contains(&linked), !silent, "{said}");
        assert!(silent || said.contains(&right), "{said}");
        assert!(said.contains(&format!("@maybe\t{site}\tmy secret.mp4\n")));
        assert!(!said.contains("@absent"), "{said}");
        assert!(said.contains("cancelled"), "{said}");
        // The other one stays here.
        assert_eq!(server.site().videos.len(), 1);
    }
}

#[test]
fn no_video_is_made_when_vk_does_not_want_it() {
    let server = Server::start();
    server.site().refuses = Some(("users.get", 5));
    let said = server.encode(false, &["--vk"]);
    assert!(
        said.contains("not connected to VK Video any more"),
        "{said}"
    );
    server.site().refuses = None;
    server.site().no_videos = true;
    let said = server.encode(false, &["--vk"]);
    assert!(said.contains("does not let your app upload"), "{said}");
    assert!(!server.path("my secret.mp4").exists());
}

#[test]
fn vk_is_connected_with_the_address_of_a_page() {
    let server = Server::start();
    server.run(true, &["vk", "disconnect"], "");
    assert!(!server.path("vk.json").exists());
    let said = server.run(false, &["vk", "connect"], "");
    assert!(said.contains("dev.vk.com"), "{said}");
    let connect = ["vk", "connect", "--app", "51234567"];
    let page = "https://oauth.vk.com/blank.html#";
    let said = server.run(false, &connect, &format!("{page}error=access_denied\n"));
    assert!(said.contains("access_denied"), "{said}");
    assert!(!server.path("vk.json").exists());
    let address = format!("{page}access_token=vk1.a.new&expires_in=0&user_id=1\n");
    let said = server.run(true, &connect, &address);
    assert!(said.contains("client_id=51234567"), "{said}");
    assert!(said.contains("as Some Body"), "{said}");
    let account = fs::read_to_string(server.path("vk.json")).unwrap();
    // Without the text, which would show the login.
    assert!(account.contains(r#""login":"vk1.a.new""#));
    server.run(true, &["vk", "status"], "");
    // The number of the app is known now.
    server.run(true, &["vk", "connect"], &address);
}

#[test]
fn a_video_goes_to_rumble_and_comes_back() {
    let server = Server::start();
    let said = server.encode(true, &["--rumble"]);
    assert!(
        said.contains("https://rumble.com/v1abc-my-secret.html\n"),
        "{said}"
    );
    server.restores(0);
    let form = server.site().forms[0].replace("\r\n", "|");
    for (name, value) in [
        ("access_token", KEY),
        ("title", "my secret"),
        ("license_type", "0"),
        ("channel_id", "12"),
    ] {
        assert!(
            form.contains(&format!("name=\"{name}\"||{value}|")),
            "{name}"
        );
    }
    // Everybody would see it, so that must be a choice.
    let said = server.run(false, &["upload", "--to", "rumble", "my secret.mp4"], "");
    assert!(said.contains("everybody can see"), "{said}");
    assert_eq!(server.site().videos.len(), 1);
}

#[test]
fn a_video_goes_to_several_websites_at_once() {
    let server = Server::start();
    let said = server.encode(true, &["--vk=public", "--rumble", "--site", "rutube,vk"]);
    let links = [
        "https://rumble.com/v1abc-my-secret.html",
        "https://vkvideo.ru/video-5_77",
    ];
    for link in links {
        assert!(said.contains(link), "{said}");
    }
    // Only Rutube is left for the user.
    assert!(said.contains("Upload to Rutube: "), "{said}");
    assert!(!said.contains("Upload to VK Video: "), "{said}");
    assert_eq!(server.site().videos.len(), 2);
    server.restores(0);
    server.restores(1);

    // One that refuses does not stop the other.
    server.site().refuses = Some(("video.save", 204));
    let both = ["upload", "--to", "vk,rumble=public", "my secret.mp4"];
    let said = server.run(false, &both, "");
    assert!(said.contains(links[0]), "{said}");
    assert!(said.contains("is ready, but is not on VK Video"), "{said}");
    assert!(!said.contains("is not on Rumble"), "{said}");
    assert_eq!(server.site().videos.len(), 3);

    // The user still hears how to upload it to another website.
    fs::remove_file(server.path("my secret.mp4")).unwrap();
    let said = server.encode(false, &["--vk", "--site", "rutube"]);
    assert!(said.contains("is ready, but is not on VK Video"), "{said}");
    assert!(said.contains("Upload to Rutube: "), "{said}");

    // With both, each has its own problem.
    server.site().answers = vec![Reply::Text("403 No", "")];
    let said = server.run(false, &both, "");
    for name in ["VK Video", "Rumble"] {
        assert!(said.contains(&format!("is ready, but is not on {name}")));
    }

    // Nothing starts when one of the accounts is missing, or is given twice.
    let asked = server.site().videos.len();
    server.run(false, &["upload", "--to", "vk,vk", "my secret.mp4"], "");
    server.site().refuses = None;
    server.run(true, &["rumble", "disconnect"], "");
    let said = server.run(false, &both, "");
    assert!(said.contains("not connected to Rumble"), "{said}");
    assert_eq!(server.site().videos.len(), asked);
}

#[test]
fn a_website_does_not_silently_miss_videos_that_were_moved() {
    let server = Server::start();
    fs::write(server.path("my secret.bin"), server::noise(200_000)).unwrap();
    let options = ["--vk", "--split", "25000"];
    // Stop the job when the first video is ready.
    let resume = server.path("my secret.mp4.file2video-resume");
    let ready = || fs::read_to_string(&resume).is_ok_and(|text| text.contains("\ndone"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_file2video"))
        .args(["encode", "my secret.bin", "my secret.mp4", "--no-password"])
        .args(options)
        .current_dir(server.path(""))
        .env("FILE2VIDEO_TEST_VK", server.port.to_string())
        .env("FILE2VIDEO_SETTINGS", server.path(""))
        .env_remove("FILE2VIDEO_WORKER")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    while !ready() && child.try_wait().unwrap().is_none() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(ready(), "it was too fast for this test");
    assert!(server.site().videos.is_empty());
    let first = fs::read_dir(server.path("")).unwrap();
    let mut names = first.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let name = names.find(|name| name.contains(".part1of") || name.contains(".part01of"));
    let first = name.unwrap();
    let count: usize = first
        .split_once("of")
        .unwrap()
        .1
        .replace(".mp4", "")
        .parse()
        .unwrap();
    fs::rename(server.path(&first), server.path("moved.mp4")).unwrap();
    let said = server.encode(false, &[&options[..], &["--missing", "moved"]].concat());
    assert!(
        said.contains(&format!("were not sent to VK Video: {first}. ")),
        "{said}"
    );
    assert!(
        said.contains("file2video upload --to vk=unlisted\""),
        "{said}"
    );
    assert_eq!(server.site().videos.len(), count - 1);
    server.run(true, &["upload", "--to", "vk=unlisted", "moved.mp4"], "");
    assert_eq!(server.site().videos.len(), count);
}

#[test]
fn rumble_can_refuse_a_video() {
    let server = Server::start();
    let refused = |reply: Reply| {
        server.site().answers = vec![reply];
        server.encode(false, &["--rumble"])
    };
    let said = refused(Reply::Text("403 No", ""));
    assert!(said.contains("does not accept the key"), "{said}");
    let _ = fs::remove_file(server.path("my secret.mp4"));
    let said = refused(Reply::Text(
        "200 OK",
        r#"{"success":false,"errors":["Too long"]}"#,
    ));
    assert!(said.contains("Too long"), "{said}");
    let _ = fs::remove_file(server.path("my secret.mp4"));
    // It can be there already, so it does not go twice.
    let said = refused(Reply::Silence);
    assert!(said.contains("look at your videos there"), "{said}");
    assert_eq!(server.site().videos.len(), 3);
}

#[test]
fn the_key_of_rumble_is_remembered() {
    let server = Server::start();
    server.run(true, &["rumble", "disconnect"], "");
    let said = server.encode(false, &["--rumble"]);
    assert!(said.contains("not connected to Rumble"), "{said}");
    server.run(false, &["rumble", "connect"], "no key\n");
    server.run(
        true,
        &["rumble", "connect", "--channel", "7"],
        &format!("{KEY}\n"),
    );
    let account = fs::read_to_string(server.path("rumble.json")).unwrap();
    assert!(account.contains(KEY) && account.contains(r#""channel":"7""#));
    let said = server.run(true, &["rumble", "status"], "");
    assert!(said.contains("channel 7"), "{said}");
}

#[test]
fn a_compact_video_is_not_for_a_website_that_compresses_it() {
    let server = Server::start();
    server.encode(true, &[]);
    let said = server.run(false, &["upload", "--to", "vk", "my secret.mp4"], "");
    assert!(said.contains("does not survive VK Video"), "{said}");
    assert!(server.site().asked.is_empty());
}

#[test]
fn a_website_gets_no_video_that_it_destroys() {
    let server = Server::start();
    let source = "testsrc2=size=640x360:rate=30:duration=1";
    let made = Command::new("ffmpeg")
        .current_dir(server.path(""))
        .args(["-loglevel", "error", "-f", "lavfi", "-i", source])
        .args(["-pix_fmt", "yuv420p", "bg.mp4"])
        .status();
    assert!(made.unwrap().success());
    for (options, survives) in [
        (&["--cells"][..], Some(false)),
        (&["--stealth-dense"], Some(false)),
        (&["--stealth-block", "2"], Some(false)),
        (&["--stealth-block", "8"], Some(true)),
        (&[], Some(true)),
        (&["--online"], None),
    ] {
        let name = "kind.mp4";
        let _ = std::fs::remove_file(server.path(name));
        let cells = options.first() == Some(&"--cells");
        let start = ["encode", "my secret.bin", name, "--no-password"];
        let layer = if cells {
            &[][..]
        } else {
            &["--stealth", "bg.mp4"]
        };
        server.run(true, &[&start, layer, options].concat(), "");
        let upload = ["upload", name, "--to", "vk"];
        let before = server.site().videos.len();
        let said = server.run(survives != Some(false), &upload, "");
        let after = before + usize::from(survives != Some(false));
        assert_eq!(server.site().videos.len(), after, "{options:?}: {said}");
        let text = said.contains("does not survive VK Video");
        assert_eq!(text, survives == Some(false), "{options:?}: {said}");
        let warns = said.contains("Warning: VK Video compresses");
        assert_eq!(warns, survives == Some(true), "{options:?}: {said}");
        if cells {
            // Without FFmpeg nobody can see that, so it stays here as well.
            let without = [&["--ffmpeg", "no-such-ffmpeg"], &upload[..]].concat();
            let said = server.run(false, &without, "");
            assert!(said.contains("FFmpeg"), "{said}");
            assert_eq!(server.site().videos.len(), before, "{said}");
        }
    }
}
