//! Connecting a YouTube account.
//!
//! The user logs in once, in the browser, and never types a password here.
//! Google then sends the browser to this program, which listens on this
//! computer for a moment, with a code for permission to upload and nothing
//! else. Google also wants to know which program asks (the client). Every user
//! registers their own, with the steps in `setup.rs`, and gives the file that
//! comes out of that once.

use super::{setup, upload, web};
use crate::worker;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Only sending videos: this cannot see or change anything else.
const PERMISSION: &str = "https://www.googleapis.com/auth/youtube.upload";
/// How long somebody may take to log in.
const PATIENCE: Duration = Duration::from_secs(600);
/// A login works for an hour; a little less leaves time to use it.
const FRESH: Duration = Duration::from_secs(50 * 60);
/// The window looks for this.
pub const NOT_CONNECTED: &str = "file2video is not connected to YouTube";

/// Who this program is at Google.
#[derive(Clone, Debug, PartialEq)]
struct Client {
    id: String,
    secret: String,
    /// The project at Google that it is part of.
    project: Option<String>,
}

impl Client {
    /// The one that was used before. It stays when the account is forgotten,
    /// because making another one is a lot of work.
    fn known() -> Option<Self> {
        let text = Zeroizing::new(fs::read_to_string(file()).ok()?);
        Self::from(&serde_json::from_str(&text).ok()?)
    }

    /// The file that the Google Cloud Console gives.
    fn read(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let json: Value = serde_json::from_str(&text).unwrap_or_default();
        ensure!(
            json["web"].is_null(),
            "{} is for a website; make a client of the type \"Desktop app\" in the Google Cloud Console",
            path.display()
        );
        Self::from(&json["installed"]).with_context(|| {
            format!(
                "{} is not the file of a \"Desktop app\" client from the Google Cloud Console",
                path.display()
            )
        })
    }

    fn from(json: &Value) -> Option<Self> {
        Some(Self {
            id: json["client_id"].as_str()?.to_owned(),
            secret: json["client_secret"].as_str().unwrap_or("").to_owned(),
            project: json["project_id"].as_str().map(str::to_owned),
        })
    }
}

/// Whether somebody can connect without giving a file from Google again.
pub fn has_client() -> bool {
    Client::known().is_some()
}

/// Whether this is a file with which somebody can connect.
pub fn is_client(path: &Path) -> bool {
    Client::read(path).is_ok()
}

/// The project at Google of the client in this file, or else of the one that
/// is used now.
pub fn project(path: Option<&Path>) -> Option<String> {
    let client = path.map_or_else(Client::known, |path| Client::read(path).ok());
    client?.project
}

fn file() -> PathBuf {
    crate::download::settings_dir().join("youtube.json")
}

/// Whether an account was connected. It may have expired in the meantime.
pub fn is_connected() -> bool {
    Account::load().is_some()
}

/// Whether this connection is still the one that is remembered.
pub fn is_current(connection: Option<&str>) -> bool {
    Account::load().is_some_and(|account| account.connection.as_deref() == connection)
}

/// Writes down who the program is, and the permission if there is one.
fn save(client: &Client, account: Option<&Account>) -> Result<()> {
    let folder = crate::download::settings_dir();
    let save = || -> Result<()> {
        crate::download::make_folder(&folder)?;
        // On Linux and macOS nobody else can read a temporary file, and on
        // Windows nobody else can read this folder.
        let mut file = tempfile::NamedTempFile::new_in(&folder)?;
        let mut text = json!({"client_id": client.id, "client_secret": client.secret});
        if let Some(project) = &client.project {
            text["project_id"] = project.as_str().into();
        }
        if let Some(account) = account {
            text["refresh_token"] = account.refresh.as_str().into();
            text["connection"] = account.connection.as_deref().into();
        }
        file.write_all(Zeroizing::new(text.to_string()).as_bytes())?;
        file.persist(self::file())?;
        Ok(())
    };
    save().with_context(|| format!("could not remember the account in {}", folder.display()))
}

/// The permission to upload.
pub struct Account {
    client: Client,
    refresh: Zeroizing<String>,
    /// Another one every time that somebody connects, because this program may
    /// not see which account it is.
    pub connection: Option<String>,
    /// What to send along, and since when.
    login: Option<(Zeroizing<String>, Instant)>,
    /// When small requests have to be done, if somebody waits for them.
    pub deadline: Option<Instant>,
}

impl Account {
    fn load() -> Option<Self> {
        let text = Zeroizing::new(fs::read_to_string(file()).ok()?);
        let json: Value = serde_json::from_str(&text).ok()?;
        Some(Self {
            client: Client::from(&json)?,
            refresh: Zeroizing::new(json["refresh_token"].as_str()?.to_owned()),
            connection: json["connection"].as_str().map(str::to_owned),
            login: None,
            deadline: None,
        })
    }

    /// Opens the account that was connected, and checks that it still works.
    pub fn open() -> Result<Self> {
        let mut account = Self::load().with_context(|| {
            format!("{NOT_CONNECTED}; do that once with \"file2video youtube connect\"")
        })?;
        account.login()?;
        Ok(account)
    }

    /// How long a small request may take now.
    pub fn time(&self) -> Duration {
        let left = self
            .deadline
            .map(|end| end.saturating_duration_since(Instant::now()));
        // Nothing at all could mean that there is no limit.
        left.map_or(web::FORM_TIME, |left| {
            left.clamp(Duration::from_millis(1), web::FORM_TIME)
        })
    }

    /// What to send along to show who is asking.
    pub fn login(&mut self) -> Result<Zeroizing<String>> {
        if let Some((login, since)) = &self.login
            && since.elapsed() < FRESH
        {
            return Ok(login.clone());
        }
        let answer = web::post_within(
            self.time(),
            &web::tokens(),
            &[
                ("client_id", &self.client.id),
                ("client_secret", &self.client.secret),
                ("refresh_token", &self.refresh),
                ("grant_type", "refresh_token"),
            ],
        )?;
        ensure!(
            answer.reason() != "invalid_grant",
            "{NOT_CONNECTED} any more: the permission expired or was taken away; connect again with \"file2video youtube connect\". If this happens every week, press \"Publish app\" at {}",
            setup::AUDIENCE
        );
        let login = token(&answer, "access_token")
            .with_context(|| format!("Google refused the login: {}", answer.problem()))?;
        self.login = Some((login.clone(), Instant::now()));
        Ok(login)
    }

    /// Asks for a new login the next time.
    pub fn renew(&mut self) {
        self.login = None;
    }
}

fn token(answer: &web::Answer, name: &str) -> Option<Zeroizing<String>> {
    if answer.status != 200 {
        return None;
    }
    let json = answer.json();
    Some(Zeroizing::new(json[name].as_str()?.to_owned()))
}

/// Letters that nobody can guess.
fn random() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)
        .ok()
        .context("no random numbers")?;
    Ok(base64(&bytes))
}

/// The kind of base64 that fits in an address, without `=` at the end.
fn base64(data: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for group in data.chunks(3) {
        let mut bits = [0; 4];
        bits[1..=group.len()].copy_from_slice(group);
        let bits = u32::from_be_bytes(bits);
        for at in 0..=group.len() {
            out.push(LETTERS[(bits >> (18 - 6 * at)) as usize & 63].into());
        }
    }
    out
}

/// The client to connect with: the file that somebody gives, the one from the
/// last time, or the one that was just downloaded.
fn choose(client: Option<&Path>) -> Result<Client> {
    if let Some(path) = client {
        return Client::read(path);
    }
    if let Some(client) = Client::known() {
        return Ok(client);
    }
    let path = setup::downloads().and_then(|folder| setup::find(&folder));
    let Some(path) = path else {
        eprintln!("{}\n", setup::text());
        bail!("file2video is not registered at Google yet; follow the steps above");
    };
    eprintln!("Using {}", path.display());
    Client::read(&path)
}

/// Lets the user log in, and remembers it. `client` is a file from the Google
/// Cloud Console, which is only needed the first time.
pub fn connect(client: Option<&Path>) -> Result<()> {
    let client = choose(client)?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).context("could not wait for the browser")?;
    listener.set_nonblocking(true)?;
    let here = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    // Only an answer to this question counts, and the code in it is worth
    // nothing to anybody who does not know `verifier`.
    let (state, verifier) = (random()?, Zeroizing::new(random()?));
    let address = format!(
        "{}?{}",
        web::login(),
        web::form(&[
            ("client_id", &client.id),
            ("redirect_uri", &here),
            ("response_type", "code"),
            ("scope", PERMISSION),
            ("state", &state),
            (
                "code_challenge",
                &base64(&Sha256::digest(verifier.as_bytes()))
            ),
            ("code_challenge_method", "S256"),
            ("access_type", "offline"),
            ("prompt", "consent"),
        ])
    );
    crate::details::step(if crate::web::is_by_hand() {
        "Open the link in the browser where you want to log in with Google"
    } else {
        "Log in with Google, in the browser that opens"
    });
    worker::send("page", &[&address]);
    let shown = crate::web::show_page(&address);
    eprintln!(
        "{} this page, on this computer:\n\n{address}\n",
        if shown {
            "Log in with Google in your browser. If it does not open, go to"
        } else {
            "To log in with Google, open"
        }
    );
    let (mut browser, code) = wait(&listener, &state)?;
    // That page is done.
    worker::send("page", &[&""]);
    let finish = || -> Result<Account> {
        let answer = web::post(
            &web::tokens(),
            &[
                ("client_id", &client.id),
                ("client_secret", &client.secret),
                ("code", &code?),
                ("code_verifier", &verifier),
                ("redirect_uri", &here),
                ("grant_type", "authorization_code"),
            ],
        )?;
        let refresh = token(&answer, "refresh_token")
            .with_context(|| format!("Google refused the login: {}", answer.problem()))?;
        // Somebody can untick the permission.
        let json = answer.json();
        let given = json["scope"].as_str().unwrap_or(PERMISSION);
        ensure!(
            given.split(' ').any(|scope| scope == PERMISSION),
            "Google did not give permission to upload videos; try again and allow that"
        );
        Ok(Account {
            client,
            refresh,
            connection: Some(random()?),
            login: None,
            deadline: None,
        })
    };
    let result = finish().and_then(|account| {
        save(&account.client, Some(&account))?;
        // Of an earlier connection; this one does not use it anyway.
        if let Err(error) = upload::forget_all() {
            crate::log::note(format_args!("{error:#}"));
        }
        Ok(account)
    });
    reply(
        &mut browser,
        "200 OK",
        match &result {
            Ok(_) => {
                "file2video is connected to YouTube. You can close this page and go back to file2video."
            }
            Err(_) => "This did not work. Go back to file2video to see why.",
        },
    );
    let account = result?;
    drop(browser);
    crate::details::step("Checking your YouTube account");
    super::upload::check(account)?;
    worker::send("done", &[&worker::exact(&file())]);
    eprintln!(
        "Connected to YouTube.\n\nIs your phone number confirmed at {}? {}",
        setup::PHONE,
        setup::WHY_PHONE
    );
    Ok(())
}

/// Waits until the browser comes back with the code.
fn wait(listener: &TcpListener, state: &str) -> Result<(TcpStream, Result<String>)> {
    let started = Instant::now();
    loop {
        worker::check()?;
        ensure!(
            started.elapsed() < PATIENCE,
            "nobody logged in within ten minutes; try again"
        );
        let mut browser = match listener.accept() {
            Ok((browser, _)) => browser,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(error) => return Err(error).context("could not wait for the browser"),
        };
        match asked(&mut browser).and_then(|path| code(&path, state)) {
            Some(code) => return Ok((browser, code)),
            // Browsers also ask for an icon.
            None => reply(&mut browser, "404 Not Found", "There is nothing here."),
        }
    }
}

/// The path that the browser asks for.
fn asked(browser: &mut TcpStream) -> Option<String> {
    browser.set_nonblocking(false).ok()?;
    let patience = Some(Duration::from_secs(5));
    browser.set_read_timeout(patience).ok()?;
    browser.set_write_timeout(patience).ok()?;
    let started = Instant::now();
    let mut data = Vec::new();
    let mut buffer = [0; 1024];
    while !data.windows(4).any(|end| end == b"\r\n\r\n") {
        let count = browser.read(&mut buffer).ok()?;
        if count == 0 || data.len() > 1 << 14 || started.elapsed() > Duration::from_secs(5) {
            return None;
        }
        data.extend_from_slice(&buffer[..count]);
    }
    let text = String::from_utf8_lossy(&data);
    let mut words = text.lines().next()?.split(' ');
    let path = words.nth(1).filter(|_| text.starts_with("GET "))?;
    Some(path.to_owned())
}

/// The code in the answer of Google, or why there is none. `None` when it is
/// an answer to something else.
fn code(path: &str, state: &str) -> Option<Result<String>> {
    let (_, query) = path.strip_prefix('/')?.split_once('?')?;
    let field = |name: &str| {
        let mut fields = query.split('&').filter_map(|field| field.split_once('='));
        let value = fields.find_map(|(key, value)| (key == name).then_some(value))?;
        Some(web::unescape(value))
    };
    if field("state")? != state {
        return None;
    }
    Some(match (field("code"), field("error").as_deref()) {
        (Some(code), None) => Ok(code),
        (_, Some("access_denied")) => Err(anyhow::anyhow!(
            "Google did not give permission: it was refused in the browser, or this is another Google account than the one that registered file2video (if you did not use Google's \"Personal mode\": press \"Publish app\" at {})",
            setup::AUDIENCE
        )),
        (_, error) => Err(anyhow::anyhow!(
            "Google did not give permission ({})",
            error.unwrap_or("without a reason")
        )),
    })
}

fn reply(browser: &mut TcpStream, status: &str, text: &str) {
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>file2video</title><p style=\"font:1.2em sans-serif;margin:3em\">{text}</p>"
    );
    // The page is only nice to have.
    let _ = write!(
        browser,
        "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
    let _ = browser.flush();
}

/// Forgets the account, here and at Google.
pub fn disconnect() -> Result<()> {
    let Some(account) = Account::load() else {
        eprintln!("No YouTube account is connected.");
        // It can still be there, when removing it failed the last time.
        return upload::forget_all();
    };
    let answer = web::post(&web::revoke(), &[("token", &account.refresh)]);
    save(&account.client, None)?;
    let forgotten = upload::forget_all();
    worker::send("done", &[&worker::exact(&file())]);
    match answer {
        Ok(answer) if answer.status == 200 || answer.reason() == "invalid_token" => {
            eprintln!("Disconnected from YouTube.");
        }
        _ => eprintln!(
            "The account is removed from this computer, but Google could not be told. Take the permission away yourself at https://myaccount.google.com/connections"
        ),
    }
    forgotten
}

pub fn status() -> Result<()> {
    if !is_connected() {
        bail!("{NOT_CONNECTED}; do that once with \"file2video youtube connect\"");
    }
    Account::open()?;
    eprintln!("Connected to YouTube.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_the_kind_for_addresses() {
        for (data, text) in [
            ("", ""),
            ("f", "Zg"),
            ("fo", "Zm8"),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg"),
        ] {
            assert_eq!(base64(data.as_bytes()), text);
        }
        assert_eq!(base64(&[0xff, 0xef, 0xfe]), "_-_-");
        // The example of RFC 7636.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            base64(&Sha256::digest(verifier)),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn only_the_answer_to_our_question_counts() {
        let answer = |path| code(path, "abc");
        let good = answer("/?state=abc&code=4%2F0A&scope=x").unwrap();
        assert_eq!(good.unwrap(), "4/0A");
        assert!(answer("/?state=abc&error=access_denied").unwrap().is_err());
        assert!(answer("/?state=abc").unwrap().is_err());
        for other in ["/favicon.ico", "/?code=1", "/?state=abd&code=1", ""] {
            assert!(answer(other).is_none(), "{other}");
        }
    }

    #[test]
    fn the_file_of_google_is_read() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("client.json");
        let read = |text: &str| {
            fs::write(&path, text).unwrap();
            Client::read(&path)
        };
        let good = r#"{"installed":{"client_id":"a","client_secret":"b","project_id":"c"}}"#;
        let client = Client {
            id: "a".into(),
            secret: "b".into(),
            project: Some("c".into()),
        };
        assert_eq!(read(good).unwrap(), client);
        let web = read(r#"{"web":{"client_id":"a"}}"#).unwrap_err();
        assert!(web.to_string().contains("Desktop app"));
        assert!(read("{}").is_err() && read("nothing").is_err());
    }
}
