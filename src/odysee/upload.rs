//! Sending a video to Odysee and publishing it.
//!
//! The video goes in pieces with the TUS protocol (<https://tus.io>), so a
//! connection that breaks continues where it was. Then Odysee writes it down
//! on its blockchain, under a channel of the user.

use super::account::{Account, Channel};
use super::{CHANNEL, api};
use crate::mp4::read_at;
use crate::sites::Visible;
use crate::uploads::{IsThere, MayBeThere, Place, Rows, TRIES, again, random, rest, title};
use crate::web::{self, Answer, escape};
use crate::{details, worker};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TUS: &str = "1.0.0";
/// Odysee wants at least 5 MB, except for the last one.
const PIECE: usize = 16 << 20;
/// How long the internet may be gone, and how long Odysee may be busy with
/// publishing.
const PATIENCE: Duration = Duration::from_secs(3600);
/// What Odysee gives to a video that it should not announce to anybody.
const FAR_AWAY: u64 = 2_147_483_647;
/// A deposit in the coin of Odysee, which stays yours. This is the least that
/// Odysee takes.
const DEPOSIT: &str = "0.001";

/// An account that is ready for videos.
pub struct Ready {
    account: Account,
    channel: Channel,
}

pub fn open() -> Result<Ready> {
    let account = Account::open()?;
    let channel = account.channel()?;
    Ok(Ready { account, channel })
}

impl Place for Ready {
    fn send(&self, path: &Path, file: &File, visible: Visible, rows: &mut Rows) -> Result<String> {
        video(&self.account, &self.channel, path, file, visible, rows)
    }
}

fn video(
    account: &Account,
    channel: &Channel,
    path: &Path,
    file: &File,
    visible: Visible,
    rows: &mut Rows,
) -> Result<String> {
    let size = file.metadata()?.len();
    let (name, title) = names(path, visible)?;
    let mut lost = 0;
    let place = loop {
        if let Some(place) = send(account, file, size, &name, rows)? {
            break place;
        }
        lost += 1;
        ensure!(lost < TRIES, "Odysee lost the upload several times");
        eprintln!("Odysee lost the upload; it starts again.");
    };
    details::step("Odysee publishes the video");
    rows.busy = "waiting until Odysee published the video";
    rows.show(size, size);
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_secs());
    let unlisted = visible == Visible::Unlisted;
    let params = json!({
        "name": name,
        "title": title,
        "description": "",
        "bid": DEPOSIT,
        "channel_id": channel.id,
        "file_path": place.trim_end_matches('/'),
        "languages": ["en"],
        "locations": [],
        "license": "None",
        "tags": if unlisted { vec!["c:unlisted"] } else { vec![] },
        "release_time": if unlisted { FAR_AWAY } else { now },
        "blocking": true,
        "preview": false,
        "allow_duplicate_name": true,
    });
    let work = api::publish(account.login(), &params).context(MayBeThere(
        "Odysee has the video, but did not say whether it publishes it; look at your uploads there before you try again".into(),
    ))??;
    let made = wait(account, &work)?.map_err(refused)?;
    let claim = &made["outputs"][0];
    let word = |value: &Value| {
        let text = value.as_str().filter(|text| !text.is_empty());
        text.map(str::to_owned)
    };
    let id = word(&claim["claim_id"]).with_context(|| IsThere {
        link: None,
        problem: "Odysee published it, but gave no link; look at your uploads there".into(),
    })?;
    let name = word(&claim["name"]).unwrap_or(name);
    let mut link = format!(
        "https://odysee.com/@{}:{}/{}:{}",
        escape(channel.name.trim_start_matches('@')),
        escape(&channel.id),
        escape(&name),
        escape(&id)
    );
    if unlisted {
        link += &key(account, channel, &id).with_context(|| IsThere {
            link: Some(link.clone()),
            problem: format!(
                "there is no link for others yet; open {link} with your account and press \"Share\""
            ),
        })?;
    }
    Ok(link)
}

/// What a link needs so that others can see an unlisted video.
fn key(account: &Account, channel: &Channel, id: &str) -> Result<String> {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    let params = json!({"channel_id": channel.id, "hexdata": hex});
    let signed = again(|| api::call("channel_sign", account.login(), &params))?;
    let time = match &signed["signing_ts"] {
        Value::String(time) => time.clone(),
        time => time.to_string(),
    };
    let key = signed["signature"].as_str().context("no signature")?;
    Ok(format!(
        "?signature={}&signature_ts={}",
        escape(key),
        escape(&time)
    ))
}

/// The name in the link, and the title. What is written on the blockchain
/// stays there, so an unlisted video says nothing about the file.
fn names(path: &Path, visible: Visible) -> Result<(String, String)> {
    let random = random(6)?;
    let title = title(path, visible);
    if visible == Visible::Unlisted {
        return Ok((format!("video-{random}"), title));
    }
    let known = |letter: char| letter.is_ascii_alphanumeric();
    let words = title.split(|letter| !known(letter));
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let short: String = words.join("-").chars().take(60).collect();
    let name = format!("{short}-{random}");
    Ok((name.trim_start_matches('-').to_owned(), title))
}

/// Waits until the video is published.
fn wait(account: &Account, work: &str) -> Result<Result<Value>> {
    let started = Instant::now();
    let doubt = || {
        MayBeThere("Odysee has the video, but did not say whether it published it; look at your uploads there before you try again".into())
    };
    loop {
        // Odysee goes on without us, also when somebody stops this.
        let state = again(|| api::published(account.login(), work)).context(doubt())?;
        if let Some(result) = state {
            return Ok(result);
        }
        ensure!(
            started.elapsed() < PATIENCE,
            MayBeThere(format!(
                "Odysee is still busy with the video; look at your uploads there before you try again, or at {CHANNEL}"
            ))
        );
        rest(Duration::from_secs(3)).context(doubt())?;
    }
}

/// Why Odysee did not publish a video.
fn refused(error: anyhow::Error) -> anyhow::Error {
    let text = format!("{error:#}");
    if text.to_lowercase().contains("not enough funds") {
        return anyhow::anyhow!(
            "Odysee wants a small deposit in its own coin ({DEPOSIT} LBC and a fee), and your account has too little. Upload one video on the website of Odysee, or look at your wallet there ({text})"
        );
    }
    anyhow::anyhow!("Odysee could not publish the video: {text}")
}

/// How Odysee reacted to a piece.
enum Reaction {
    /// It has this many bytes.
    Has(u64),
    /// It does not know this upload any more.
    Lost,
    /// The permission ended.
    Expired,
    Trouble(anyhow::Error),
}

fn reaction(answer: Result<Answer>) -> Reaction {
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => return Reaction::Trouble(error),
    };
    match (answer.status, answer.offset) {
        (200 | 204, Some(offset)) => Reaction::Has(offset),
        (401, _) => Reaction::Expired,
        (403 | 404 | 410, _) => Reaction::Lost,
        (status, _) => Reaction::Trouble(anyhow::anyhow!("HTTP {status}")),
    }
}

/// Sends all pieces, and gives the address of the whole. `None` when Odysee
/// lost them.
fn send(
    account: &Account,
    file: &File,
    size: u64,
    name: &str,
    rows: &mut Rows,
) -> Result<Option<String>> {
    rows.busy = "asking Odysee for a place for the video";
    rows.show(0, size);
    let about = format!(
        "filename {},filetype {}",
        base64(format!("{name}.mp4").as_bytes()),
        base64(b"video/mp4")
    );
    let (place, mut token) = again(|| {
        let (location, token) = api::place(account.login())?;
        let answer = web::api()
            .post(&location)
            .header("Authorization", format!("Bearer {token}"))
            .header("Tus-Resumable", TUS)
            .header("Upload-Length", size.to_string())
            .header("Upload-Metadata", &about)
            .send_empty()
            .context("could not reach Odysee")?;
        let answer = Answer::read(answer)?;
        ensure!(
            answer.status == 201,
            "Odysee takes no video now (HTTP {})",
            answer.status
        );
        let given = answer.location.context("Odysee gave no address")?;
        Ok((absolute(&location, &given)?, token))
    })?;
    let mut buffer = Vec::new();
    let mut at = 0;
    let mut asking = false;
    let mut renewed = false;
    let mut moved = Instant::now();
    let mut pause = Duration::from_secs(1);
    while at < size {
        worker::check()?;
        let request = |login: &str| format!("Bearer {login}");
        let answer = if asking {
            rows.busy = "asking Odysee what it has";
            let answer = web::api()
                .head(&place)
                .header("Authorization", request(&token))
                .header("Tus-Resumable", TUS)
                .call();
            answer
                .context("could not reach Odysee")
                .and_then(Answer::read)
        } else {
            rows.busy = "sending the video";
            buffer.resize((size - at).min(PIECE as u64) as usize, 0);
            read_at(file, &mut buffer, at).context("could not read the video")?;
            let mut body = Body {
                data: &buffer,
                sent: 0,
                at,
                size,
                rows,
            };
            let answer = web::api()
                .patch(&place)
                .header("Authorization", request(&token))
                .header("Tus-Resumable", TUS)
                .header("Upload-Offset", at.to_string())
                .header("Content-Length", buffer.len().to_string())
                .content_type("application/offset+octet-stream")
                .send(ureq::SendBody::from_reader(&mut body));
            answer
                .context("the connection with Odysee broke")
                .and_then(Answer::read)
        };
        worker::check()?;
        match reaction(answer) {
            Reaction::Has(has) => {
                // After a problem it can have less than was sent.
                let good = has <= size && (asking || has > at && has <= at + buffer.len() as u64);
                if !good {
                    return Ok(None);
                }
                if has > at {
                    moved = Instant::now();
                    pause = Duration::from_secs(1);
                    renewed = false;
                }
                at = has;
                asking = false;
                rows.show(at, size);
            }
            Reaction::Lost => return Ok(None),
            Reaction::Expired => {
                ensure!(!renewed, "Odysee does not take the video any more");
                renewed = true;
                token = again(|| api::place(account.login()))?.1;
                asking = true;
            }
            Reaction::Trouble(error) => {
                if moved.elapsed() > PATIENCE {
                    return Err(error.context("the connection with Odysee does not come back"));
                }
                crate::log::note(format_args!("Odysee: {error:#}; trying again"));
                rows.problems += 1;
                rows.busy = "trying again after a problem";
                rows.show(at, size);
                rest(pause)?;
                pause = (2 * pause).min(Duration::from_secs(60));
                asking = true;
            }
        }
    }
    Ok(Some(place))
}

/// An address that may be written without the start.
fn absolute(from: &str, given: &str) -> Result<String> {
    let address = if given.starts_with('/') {
        let (kind, rest) = from.split_once("://").context("no address")?;
        let host = rest.split('/').next().unwrap_or_default();
        format!("{kind}://{host}{given}")
    } else {
        given.to_owned()
    };
    if !api::is_odysee(&address) {
        bail!("Odysee did not say where to send the video");
    }
    Ok(address)
}

fn base64(data: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for group in data.chunks(3) {
        let bits = (0..3).fold(0, |bits, at| {
            bits << 8 | usize::from(group.get(at).copied().unwrap_or(0))
        });
        for at in 0..4 {
            out.push(match at <= group.len() {
                true => LETTERS[bits >> (18 - 6 * at) & 63].into(),
                false => '=',
            });
        }
    }
    out
}

/// A piece that can stop halfway, and that tells how far it is.
struct Body<'a> {
    data: &'a [u8],
    sent: usize,
    at: u64,
    size: u64,
    rows: &'a mut Rows,
}

impl Read for Body<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        worker::check()?;
        let left = &self.data[self.sent..];
        let count = left.len().min(buffer.len()).min(1 << 16);
        buffer[..count].copy_from_slice(&left[..count]);
        self.sent += count;
        self.rows.traffic += count as u64;
        self.rows
            .now_and_then(self.at + self.sent as u64, self.size);
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_as_everybody_writes_it() {
        for (text, right) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("\u{ff}\u{fe}?>", "w7/Dvj8+"),
        ] {
            assert_eq!(base64(text.as_bytes()), right);
        }
    }

    #[test]
    fn an_unlisted_video_says_nothing_about_the_file() {
        let path = Path::new("/tmp/My tax & letters.part1.mp4");
        let (name, title) = names(path, Visible::Unlisted).unwrap();
        assert!(name.starts_with("video-") && title == "Video", "{name}");
        let (name, title) = names(path, Visible::Public).unwrap();
        assert!(name.starts_with("My-tax-letters-part1-"), "{name}");
        assert_eq!(title, "My tax & letters.part1");
        let (name, _) = names(Path::new("\u{e9}\u{e9}.mp4"), Visible::Public).unwrap();
        assert_eq!(name.len(), 12);
        let link = format!("https://odysee.com/@a:1/{name}:2");
        assert!(crate::sites::Link::parse(&link).is_ok());
    }

    #[test]
    fn an_address_may_be_short() {
        let from = "https://uploads.odysee.com/v1/uploads/";
        let place = "https://uploads.odysee.com/v1/uploads/abc";
        assert_eq!(absolute(from, "/v1/uploads/abc").unwrap(), place);
        assert_eq!(absolute(from, place).unwrap(), place);
        assert!(absolute(from, "https://example.com/abc").is_err());
    }
}
