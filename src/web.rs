//! Requests to websites, and pages in the browser of the user.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

/// The tests have their own servers, which can only be on this computer. This
/// gives the address of the one for this website.
pub fn test_server(site: &str) -> Option<String> {
    let port: u16 = std::env::var(format!("FILE2VIDEO_TEST_{site}"))
        .ok()?
        .parse()
        .ok()?;
    Some(format!("http://127.0.0.1:{port}"))
}

/// Whether nothing may leave this computer.
pub fn is_test() -> bool {
    let sites = ["YOUTUBE", "ODYSEE", "RUMBLE", "VK"];
    sites.into_iter().any(|site| test_server(site).is_some())
}

/// How long a connection may be silent.
const SILENCE: Duration = Duration::from_secs(120);

/// How long one request may take to send.
const PIECE: Duration = Duration::from_secs(600);

fn agent(redirects: u32, silence: Duration, sending: Duration) -> Agent {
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
        .timeout_send_body(Some(sending))
        .timeout_recv_response(Some(silence))
        // Files can take long, but something has to arrive now and then.
        .timeout_per_read(Some(silence))
        .build()
        .new_agent()
}

/// For a website where the user has an account: it never follows it to
/// another address, because the login would go along.
pub fn api() -> &'static Agent {
    static AGENT: LazyLock<Agent> = LazyLock::new(|| agent(0, SILENCE, PIECE));
    &AGENT
}

/// The same for a whole video in one request, which takes hours. The website
/// may need long to look at it before it answers.
pub fn sender() -> &'static Agent {
    static AGENT: LazyLock<Agent> =
        LazyLock::new(|| agent(0, 15 * SILENCE, Duration::from_secs(48 * 3600)));
    &AGENT
}

/// The start of a file on another website, which may send us to another place.
pub fn open(address: &str) -> Result<impl Read> {
    static AGENT: LazyLock<Agent> = LazyLock::new(|| agent(10, SILENCE, PIECE));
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
    /// How much a server has, for uploads in pieces.
    pub offset: Option<u64>,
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
            offset: header("upload-offset").and_then(|offset| offset.parse().ok()),
            text: answer
                .into_body()
                .with_config()
                .limit(1 << 20)
                .read_to_string()
                .context("could not read the answer")?,
        })
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_default()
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

/// Whether somebody wants to open pages without our help.
static BY_HAND: AtomicBool = AtomicBool::new(false);

/// From now on, `show_page` opens nothing.
pub fn open_by_hand() {
    BY_HAND.store(true, Ordering::Relaxed);
}

pub fn is_by_hand() -> bool {
    BY_HAND.load(Ordering::Relaxed)
}

/// Shows a page in the browser of the user.
pub fn show_page(address: &str) -> bool {
    if is_test() || is_by_hand() {
        return false;
    }
    let mut command = if cfg!(windows) {
        // `explorer` and `start` do not understand every address.
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else {
        Command::new("xdg-open")
    };
    let nothing = Stdio::null;
    command.arg(address).stdin(nothing());
    command.stdout(nothing()).stderr(nothing());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    std::thread::spawn(move || child.wait());
    true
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
        let answer = agent(0, Duration::from_millis(300), PIECE)
            .get(&address)
            .call();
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
}
