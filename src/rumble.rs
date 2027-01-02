//! Uploading to Rumble.
//!
//! Rumble has an official way for programs
//! (<https://player.rumble.com/developers/Rumble-Upload-API.html>): one form
//! with the video, and a key. Rumble gives that key by hand, to people who ask
//! for it, and every video becomes visible to everybody.

use crate::sites::{Link, Site, Visible};
use crate::uploads::{self, IsThere, MayBeThere, Place, Rows, Sent, TRIES};
use crate::web::{self, Answer};
use crate::{details, worker};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::fs::File;
use std::path::Path;
use std::time::Duration;
use zeroize::Zeroizing;

/// Where somebody asks for a key.
pub const ASK: &str = "https://player.rumble.com/developers/Rumble-Upload-API.html";
pub const MAIL: &str = "bd@rumble.com";
const UPLOAD: &str = "https://rumble.com/api/simple-upload.php";
/// "Not for sale": the other choices give Rumble rights to sell the video.
const LICENSE: &str = "0";

const UNKNOWN: &str =
    "Rumble did not say whether it has the video; look at your videos there before you try again";

pub struct Account {
    key: Zeroizing<String>,
    /// The number of the channel, when the account has several.
    channel: Option<String>,
}

impl Account {
    pub fn open() -> Result<Self> {
        let load = || {
            let json = uploads::load(Site::Rumble)?;
            Some(Self {
                key: Zeroizing::new(json["key"].as_str()?.to_owned()),
                channel: json["channel"].as_str().map(str::to_owned),
            })
        };
        load().with_context(|| {
            format!(
                "{}; do that once with \"file2video rumble connect\"",
                uploads::not_connected(Site::Rumble)
            )
        })
    }
}

/// Remembers the key. Rumble has no way to try it without a video.
pub fn connect(channel: Option<u64>) -> Result<()> {
    if !worker::active() {
        eprintln!("Rumble gives a key for uploads to people who ask for it at {MAIL} ({ASK}).");
    }
    let key = uploads::ask("The key from Rumble: ")?;
    ensure!(
        key.len() >= 20 && key.bytes().all(|letter| letter.is_ascii_graphic()),
        "this is not a key from Rumble, which has 40 letters and digits"
    );
    let channel = channel.map(|channel| channel.to_string());
    uploads::save(
        Site::Rumble,
        &json!({"key": key.as_str(), "channel": channel}),
    )?;
    eprintln!("Remembered the key. The first upload shows whether Rumble accepts it.");
    uploads::account_changed(Site::Rumble);
    Ok(())
}

pub fn disconnect() -> Result<()> {
    uploads::forget(Site::Rumble)?;
    eprintln!("Forgot the key of Rumble on this computer. Ask {MAIL} to end it there too.");
    uploads::account_changed(Site::Rumble);
    Ok(())
}

pub fn status() -> Result<()> {
    let account = Account::open()?;
    let channel = account
        .channel
        .map(|channel| format!(", channel {channel}"));
    eprintln!(
        "There is a key for Rumble{}. Only an upload shows whether it still works.",
        channel.unwrap_or_default()
    );
    Ok(())
}

impl Place for Account {
    fn send(&self, path: &Path, file: &File, visible: Visible, rows: &mut Rows) -> Result<String> {
        let title = uploads::title(path, visible);
        let mut fields = vec![
            ("access_token", self.key.as_str()),
            ("title", &title),
            ("description", "A file in a video, made with file2video."),
            ("license_type", LICENSE),
        ];
        fields.extend(self.channel.as_deref().map(|id| ("channel_id", id)));
        let address = web::test_server("RUMBLE")
            .map_or_else(|| UPLOAD.to_owned(), |server| server + "/upload");
        let mut tries = 0;
        loop {
            match uploads::post_file(&address, &fields, "video", file, rows)? {
                Sent::Answered(answer) => {
                    details::step("Rumble has the video");
                    return link(&answer);
                }
                Sent::Unknown(error) => {
                    return Err(error.context(MayBeThere(UNKNOWN.into())));
                }
                Sent::Broken(error) => {
                    tries += 1;
                    rows.problems += 1;
                    if tries == TRIES {
                        return Err(error.context("could not send the video to Rumble"));
                    }
                    eprintln!("The connection with Rumble broke; the upload starts again.");
                    uploads::rest(Duration::from_secs(5))?;
                }
            }
        }
    }
}

/// The link in the answer of Rumble.
fn link(answer: &Answer) -> Result<String> {
    let json = answer.json();
    if answer.status == 403 {
        bail!(
            "{}: Rumble does not accept the key ({})",
            uploads::not_connected(Site::Rumble),
            problem(&json, answer.status)
        );
    }
    let good = answer.status == 200 && json["success"] == true;
    let refused = match answer.status {
        400..500 => true,
        500.. => false,
        _ => json["success"] == false || said(&json).is_some(),
    };
    ensure!(
        good || !refused,
        "Rumble did not take the video: {}",
        problem(&json, answer.status)
    );
    if !good {
        // An empty answer, for example.
        let error = anyhow::anyhow!("{}", problem(&json, answer.status));
        return Err(error.context(MayBeThere(UNKNOWN.into())));
    }
    let given = json["url_monetized"].as_str().map(Link::parse);
    if let Some(Ok(link)) = given {
        return Ok(link.address);
    }
    // The page that other websites show inside theirs.
    let id = json["video_id"].as_str();
    let id = id.map(|id| Link::parse(&format!("https://rumble.com/embed/v{id}/")));
    match id {
        Some(Ok(link)) => Ok(link.address),
        _ => bail!(IsThere {
            link: None,
            problem: "Rumble gave no link; look at your videos there".into(),
        }),
    }
}

fn problem(json: &Value, status: u16) -> String {
    said(json).unwrap_or_else(|| format!("HTTP {status}"))
}

/// What went wrong, in the words of Rumble.
fn said(json: &Value) -> Option<String> {
    let mut said = Vec::new();
    collect(&json["errors"], &mut said);
    collect(&json["error"], &mut said);
    collect(&json["message"], &mut said);
    said.dedup();
    (!said.is_empty()).then(|| said.join(", "))
}

fn collect(value: &Value, into: &mut Vec<String>) {
    match value {
        Value::String(text) => into.push(text.clone()),
        Value::Array(all) => all.iter().for_each(|value| collect(value, into)),
        Value::Object(all) => all.values().for_each(|value| collect(value, into)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, text: &str) -> Answer {
        Answer {
            status,
            range: None,
            location: None,
            offset: None,
            text: text.to_owned(),
        }
    }

    #[test]
    fn the_answer_of_rumble_is_understood() {
        let good = r#"{"success":true,"video_id":"ttv81","url_monetized":"https://rumble.com/vwg19z-test-title.html?mref=a&mc=b"}"#;
        assert_eq!(
            link(&answer(200, good)).unwrap(),
            "https://rumble.com/vwg19z-test-title.html"
        );
        let bare = r#"{"success":true,"video_id":"ttv81"}"#;
        assert_eq!(
            link(&answer(200, bare)).unwrap(),
            "https://rumble.com/embed/vttv81/"
        );
        for (status, text) in [(200, ""), (200, "<html>"), (200, "{}"), (502, "{}")] {
            let error = link(&answer(status, text)).unwrap_err();
            assert!(error.downcast_ref::<MayBeThere>().is_some(), "{text}");
        }
        for (status, text, said) in [
            (403, "", "not connected to Rumble"),
            (
                200,
                r#"{"errors":[{"message":"Title too short"}]}"#,
                "Title too short",
            ),
            (
                200,
                r#"{"success":false,"errors":{"video":["bad"]}}"#,
                "bad",
            ),
            (400, "", "HTTP 400"),
        ] {
            let error = link(&answer(status, text)).unwrap_err();
            assert!(error.downcast_ref::<MayBeThere>().is_none(), "{text}");
            let error = format!("{error:#}");
            assert!(error.contains(said), "{error}");
        }
    }
}
