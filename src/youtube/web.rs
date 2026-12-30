//! The addresses of Google, and sending requests to them.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::io::Read;
use std::sync::LazyLock;
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

/// Where somebody logs in.
pub const LOGIN: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKENS: &str = "https://oauth2.googleapis.com/token";
const REVOKE: &str = "https://oauth2.googleapis.com/revoke";
const UPLOAD: &str = "https://youtube.googleapis.com/upload/youtube/v3/videos";

/// The tests have their own server, which can only be this computer.
fn test_server() -> Option<String> {
    let port: u16 = std::env::var("FILE2VIDEO_TEST_YOUTUBE")
        .ok()?
        .parse()
        .ok()?;
    Some(format!("http://127.0.0.1:{port}"))
}

/// Whether nothing may leave this computer.
pub fn is_test() -> bool {
    test_server().is_some()
}

fn address(real: &str, test: &str) -> String {
    test_server().map_or_else(|| real.to_owned(), |server| server + test)
}

pub fn login() -> String {
    address(LOGIN, "/login")
}

pub fn tokens() -> String {
    address(TOKENS, "/token")
}

pub fn revoke() -> String {
    address(REVOKE, "/revoke")
}

pub fn upload() -> String {
    address(UPLOAD, "/upload")
}

/// Whether the login may be sent to this address, which came from the network.
pub fn is_google(address: &str) -> bool {
    if let Some(server) = test_server() {
        return address.starts_with(&(server + "/"));
    }
    let host = address
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next());
    host.is_some_and(|host| host.ends_with(".googleapis.com") && !host.contains(['@', ':', '\\']))
}

/// How long a connection may be silent.
const SILENCE: Duration = Duration::from_secs(120);

fn agent(redirects: u32, silence: Duration) -> Agent {
    // The certificates of the computer, because some companies have their own.
    // Very small Linux systems have none.
    let known = ["/etc/ssl", "/etc/pki", "/system/etc/security"];
    let own = !cfg!(target_os = "linux")
        || std::env::var_os("SSL_CERT_FILE").is_some()
        || known.iter().any(|path| std::path::Path::new(path).is_dir());
    let tls = TlsConfig::builder()
        .root_certs(match own {
            true => RootCerts::PlatformVerifier,
            false => RootCerts::WebPki,
        })
        .build();
    Agent::config_builder()
        .tls_config(tls)
        .user_agent("file2video")
        // The caller looks at the status, and YouTube uses 308 for something
        // that has nothing to do with another address.
        .http_status_as_error(false)
        .max_redirects(redirects)
        .max_redirects_will_error(false)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_send_body(Some(Duration::from_secs(600)))
        .timeout_recv_response(Some(silence))
        // Files can take long, but something has to arrive now and then.
        .timeout_per_read(Some(silence))
        .build()
        .new_agent()
}

/// For Google.
pub fn api() -> &'static Agent {
    static AGENT: LazyLock<Agent> = LazyLock::new(|| agent(0, SILENCE));
    &AGENT
}

/// The start of a file on another website, which may send us to another place.
pub fn open(address: &str) -> Result<impl Read> {
    static AGENT: LazyLock<Agent> = LazyLock::new(|| agent(10, SILENCE));
    let answer = AGENT
        .get(address)
        .call()
        .with_context(|| format!("could not download {address}"))?;
    let status = answer.status().as_u16();
    ensure!(
        status == 200,
        "could not download {address} (HTTP {status})"
    );
    Ok(answer.into_body().into_reader())
}

pub struct Answer {
    pub status: u16,
    pub range: Option<String>,
    pub location: Option<String>,
    pub text: String,
}

impl Answer {
    pub fn read(answer: ureq::http::Response<ureq::Body>) -> Result<Self> {
        let header = |name: &str| {
            let value = answer.headers().get(name)?;
            Some(value.to_str().ok()?.to_owned())
        };
        Ok(Self {
            status: answer.status().as_u16(),
            range: header("range"),
            location: header("location"),
            text: answer
                .into_body()
                .with_config()
                .limit(1 << 20)
                .read_to_string()
                .context("could not read the answer of Google")?,
        })
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_default()
    }

    /// Google's own word for what went wrong.
    pub fn reason(&self) -> String {
        let json = self.json();
        let reason = json["error"]["errors"][0]["reason"].as_str();
        let reason = reason.or(json["error"]["status"].as_str());
        reason
            .or(json["error"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    /// What went wrong, for people.
    pub fn problem(&self) -> String {
        let json = self.json();
        let message = json["error"]["message"].as_str();
        let message = message.or(json["error_description"].as_str());
        let (reason, status) = (self.reason(), self.status);
        match message {
            Some(message) if reason.is_empty() => format!("{message} (HTTP {status})"),
            Some(message) => format!("{message} ({reason}, HTTP {status})"),
            None if reason.is_empty() => format!("HTTP {status}"),
            None => format!("{reason}, HTTP {status}"),
        }
    }
}

/// Writes text so that it can be part of an address or a form.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte.into());
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Undoes `escape`.
pub fn unescape(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [byte, after @ ..] = rest {
        rest = after;
        let code = after
            .get(..2)
            .filter(|code| *byte == b'%' && code.iter().all(|letter| letter.is_ascii_hexdigit()));
        let code = code.and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(code) => {
                out.push(code);
                rest = &after[2..];
            }
            None => out.push(if *byte == b'+' { b' ' } else { *byte }),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn form(fields: &[(&str, &str)]) -> String {
    let fields = fields
        .iter()
        .map(|(name, value)| format!("{name}={}", escape(value)));
    fields.collect::<Vec<_>>().join("&")
}

/// Sends a form. The fields can be secret, so errors never show them.
pub fn post(address: &str, fields: &[(&str, &str)]) -> Result<Answer> {
    let answer = api()
        .post(address)
        .content_type("application/x-www-form-urlencoded")
        .send(form(fields))
        .context("could not reach Google; is there internet?")?;
    Answer::read(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_connection_ends() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            // The start of an answer, and then nothing.
            let _ = client.read(&mut [0; 1024]);
            client
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf")
                .unwrap();
            let _ = wait.recv();
        });
        let answer = agent(0, Duration::from_millis(300)).get(&address).call();
        assert!(Answer::read(answer.unwrap()).is_err());
        drop(done);
        server.join().unwrap();
    }

    #[test]
    fn text_survives_an_address() {
        for text in ["a b&c=d", "4/0AbC-_~", "%41+é", "100%", "%"] {
            assert_eq!(unescape(&escape(text)), text);
        }
        for text in ["%", "%4", "%zz", "%é"] {
            assert_eq!(unescape(text), text);
        }
    }

    #[test]
    fn the_login_only_goes_to_google() {
        assert!(is_google(
            "https://youtube.googleapis.com/upload?upload_id=1"
        ));
        for other in [
            "http://youtube.googleapis.com/upload",
            "https://googleapis.com.example.com/",
            "https://example.com/.googleapis.com",
            "https://a@example.com?.googleapis.com",
            "https://example.com:1@x.googleapis.com/",
            "",
        ] {
            assert!(!is_google(other), "{other}");
        }
    }

    #[test]
    fn problems_have_a_reason() {
        let answer = |status, text: &str| Answer {
            status,
            range: None,
            location: None,
            text: text.to_owned(),
        };
        let quota =
            r#"{"error":{"code":403,"message":"Too many","errors":[{"reason":"quotaExceeded"}]}}"#;
        assert_eq!(answer(403, quota).reason(), "quotaExceeded");
        assert_eq!(
            answer(403, quota).problem(),
            "Too many (quotaExceeded, HTTP 403)"
        );
        let login = r#"{"error":"invalid_grant","error_description":"Expired"}"#;
        assert_eq!(answer(400, login).reason(), "invalid_grant");
        assert_eq!(answer(502, "<html>").problem(), "HTTP 502");
    }
}
