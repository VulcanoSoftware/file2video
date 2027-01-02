//! Everything about YouTube. Each file does one thing:
//!
//! - `web.rs`: the addresses of Google, and sending requests to them.
//! - `account.rs`: connecting a YouTube account, once, in the browser.
//! - `setup.rs`: the steps to register at Google, which every user does once.
//! - `upload.rs`: sending a video, also while it is still being made.
//!
//! Uploading uses the official API, which rarely changes. `fetch.rs`, next to
//! this folder, gets a video from a link.

pub mod account;
mod meter;
pub mod setup;
mod upload;
mod web;

pub use upload::{API_OFF, NO_CHANNEL, NOT_THERE, Uploads, follows};

use anyhow::{Result, bail};
use clap::ValueEnum;
use std::fmt::{self, Display, Formatter};

/// Who can see a video on YouTube.
#[derive(Clone, Copy, Debug, Default, PartialEq, ValueEnum)]
pub enum Privacy {
    /// Everybody who has the link.
    #[default]
    Unlisted,
    /// Only you, when you are logged in. file2video cannot download it again.
    Private,
    /// Everybody.
    Public,
}

impl Privacy {
    /// As YouTube calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unlisted => "unlisted",
            Self::Private => "private",
            Self::Public => "public",
        }
    }
}

impl Display for Privacy {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The address of a video.
pub fn link(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// The name of the video in a link to YouTube, in any of its forms. The rest of
/// the link is not used: a program only ever gets this name.
pub fn video_id(text: &str) -> Result<String> {
    let find = || {
        let (_, rest) = text.split_once("://").unwrap_or(("", text));
        let (place, rest) = rest.split_once('/')?;
        let place = place.to_ascii_lowercase();
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let query = query.split('#').next()?;
        let mut parts = path.split(['/', '#']);
        let site = place.strip_prefix("www.").unwrap_or(&place);
        let id = match (site, parts.next()?) {
            ("youtu.be", id) => id,
            (
                "youtube.com" | "m.youtube.com" | "music.youtube.com" | "studio.youtube.com",
                first,
            ) => match first {
                "watch" => query.split('&').find_map(|part| part.strip_prefix("v="))?,
                "shorts" | "live" | "embed" | "v" | "video" => parts.next()?,
                _ => return None,
            },
            _ => return None,
        };
        let known = |letter: u8| letter.is_ascii_alphanumeric() || b"-_".contains(&letter);
        (id.len() == 11 && id.bytes().all(known)).then(|| id.to_owned())
    };
    match find() {
        Some(id) => Ok(id),
        None => bail!("{text} is not a link to a video on YouTube"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_link_is_understood() {
        for link in [
            "https://www.youtube.com/watch?v=jNQXAC9IVRw",
            "https://youtube.com/watch?list=PL1&v=jNQXAC9IVRw&t=3s",
            "http://m.youtube.com/watch?v=jNQXAC9IVRw#there",
            "https://youtu.be/jNQXAC9IVRw",
            "https://youtu.be/jNQXAC9IVRw?si=abc",
            "youtu.be/jNQXAC9IVRw",
            "www.youtube.com/watch?v=jNQXAC9IVRw",
            "https://www.youtube.com/shorts/jNQXAC9IVRw",
            "https://studio.youtube.com/video/jNQXAC9IVRw/edit",
            &link("jNQXAC9IVRw"),
        ] {
            assert_eq!(video_id(link).unwrap(), "jNQXAC9IVRw", "{link}");
        }
    }

    #[test]
    fn other_addresses_are_refused() {
        for link in [
            "https://example.com/watch?v=jNQXAC9IVRw",
            "https://youtube.com.example.com/watch?v=jNQXAC9IVRw",
            "https://www.youtube.com/watch?v=--exec=nothing",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/@somebody",
            "https://youtu.be/",
            "https://",
        ] {
            assert!(video_id(link).is_err(), "{link}");
        }
    }
}
