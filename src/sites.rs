//! What file2video knows about websites with videos.
//!
//! Everything that differs between them is in this one table: how a link looks,
//! how long and how large a video may be, and where to upload one. Adding a
//! website that yt-dlp can download from takes one more row, and one more
//! function that understands its links.

use crate::online;
use crate::web::{escape, unescape};
use crate::youtube::{self, Privacy};
use anyhow::{Context, Result};
use clap::ValueEnum;
use std::fmt::{self, Display, Formatter};
use std::str::FromStr;

/// How a video holds data that is not made for websites.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    /// The bytes are the pixels.
    Direct,
    Cells,
    /// The layers over a background.
    Dense,
    Robust,
    /// The older layer over a background.
    Pairs,
}

/// About how much larger such a video is than its file, at most. `parity` is
/// what somebody chose.
pub fn growth(way: Way, h264: bool, parity: Option<u8>) -> f64 {
    let usual = match way {
        Way::Direct => 1.08,
        Way::Cells => 4.0,
        Way::Dense if h264 => 2.8,
        Way::Dense => 1.4,
        Way::Robust => 5.0,
        Way::Pairs => 20.0,
    };
    let parity = parity.or((way == Way::Direct).then_some(crate::direct::PARITY as u8));
    usual * 255.0 / f64::from(255 - parity.unwrap_or(0).min(254))
}

const GB: u64 = 1_000_000_000;
const HOUR: u64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum Site {
    #[value(name = "youtube")]
    YouTube,
    Odysee,
    Rumble,
    /// VK Video.
    Vk,
    Rutube,
    Bilibili,
    #[value(alias = "nicovideo")]
    Niconico,
}

/// What a website accepts, and what somebody has to know about it.
pub struct About {
    pub name: &'static str,
    /// The longest video, in seconds.
    pub longest: u64,
    /// The largest video, in bytes.
    pub largest: u64,
    /// The shortest side of the largest picture that certainly comes back.
    pub side: usize,
    /// Where somebody uploads a video.
    pub page: &'static str,
    /// Shown before somebody makes a video for it.
    pub note: &'static str,
}

impl Site {
    /// The limits of December 2026, for an account without a subscription.
    pub fn about(self) -> About {
        match self {
            Self::YouTube => About {
                name: "YouTube",
                longest: online::LONGEST,
                largest: 256 * GB,
                side: 2160,
                page: "https://www.youtube.com/upload",
                note: "It accepts videos of 12 hours, after you confirmed your phone number.",
            },
            Self::Odysee => About {
                name: "Odysee",
                // Nothing is said about it.
                longest: u64::MAX,
                largest: 16 << 30,
                side: 2160,
                page: "https://odysee.com/$/upload",
                note: "Odysee gives back exactly the video that you uploaded, so it can be small. What you upload is also written down on a public blockchain for ever, with its name. Use a password.",
            },
            Self::Rumble => About {
                name: "Rumble",
                // Said to be more, but Rumble does not write it down.
                longest: 4 * HOUR,
                largest: 15 * GB,
                side: 1080,
                page: "https://rumble.com/upload.php",
                note: "Upload the video yourself, and choose \"Unlisted\" there unless everybody may see it. Or let file2video do it, with a key that you ask Rumble for; then everybody can see the video.",
            },
            Self::Vk => About {
                name: "VK Video",
                longest: 12 * HOUR,
                largest: 256 * GB,
                side: 1080,
                page: "https://vkvideo.ru/",
                note: "Let everybody with the link see the video, or file2video cannot download it again without your login.",
            },
            Self::Rutube => About {
                name: "Rutube",
                longest: 5 * HOUR,
                largest: 25 * GB,
                side: 1080,
                page: "https://studio.rutube.ru/",
                note: "Rutube has no way to upload for programs, so you upload the video yourself. It looks at every video before others can see it, and can refuse it.",
            },
            Self::Bilibili => About {
                name: "Bilibili",
                longest: 10 * HOUR,
                largest: 8 * GB,
                side: 1080,
                page: "https://member.bilibili.com/platform/upload/video/frame",
                note: "Bilibili only lets Chinese companies upload with a program, so you upload the video yourself. People look at every video, and may well refuse one like this. Restoring in full quality needs your login.",
            },
            Self::Niconico => About {
                name: "Niconico",
                longest: 6 * HOUR,
                largest: 6 * GB,
                side: 1080,
                page: "https://www.nicovideo.jp/",
                note: "Niconico has no way to upload for programs, so you upload the video yourself. Restoring in full quality may need your login.",
            },
        }
    }

    pub fn name(self) -> &'static str {
        self.about().name
    }

    /// Whether the video comes back exactly as it was. All others compress it
    /// again, which only the videos of `--online` survive.
    pub fn keeps(self) -> bool {
        self == Self::Odysee
    }

    /// Whether this program can send videos that are ready there.
    pub fn uploads(self) -> bool {
        matches!(self, Self::Odysee | Self::Rumble | Self::Vk)
    }

    /// Whether a login can give a better video, or one that others cannot see.
    pub fn knows_visitors(self) -> bool {
        !matches!(self, Self::YouTube | Self::Odysee)
    }
}

impl Display for Site {
    /// As on the command line.
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let value = self.to_possible_value().expect("no website is hidden");
        f.write_str(value.get_name())
    }
}

/// Several websites, such as all those that one video goes to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sites(u8);

impl Sites {
    /// Always in the same order.
    pub fn iter(self) -> impl Iterator<Item = Site> {
        let all = Site::value_variants().iter().copied();
        all.filter(move |&site| self.contains(site))
    }

    pub fn contains(self, site: Site) -> bool {
        self.0 & (1 << site as u8) != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The same websites, with or without this one.
    pub fn set(self, site: Site, on: bool) -> Self {
        let bit = Self::from(site).0;
        Self(if on { self.0 | bit } else { self.0 & !bit })
    }

    /// Whether all of them keep a video exactly as it is.
    pub fn keeps(self) -> bool {
        self.iter().all(Site::keeps)
    }

    /// The longest video that all of them accept, in seconds.
    pub fn longest(self) -> u64 {
        let all = self.iter().map(|site| site.about().longest);
        all.min().unwrap_or(u64::MAX)
    }

    /// The largest video that all of them accept, in bytes.
    pub fn largest(self) -> u64 {
        let all = self.iter().map(|site| site.about().largest);
        all.min().unwrap_or(u64::MAX)
    }

    /// The shortest side of the largest picture that comes back from all.
    pub fn side(self) -> usize {
        let all = self.iter().map(|site| site.about().side);
        all.min().unwrap_or(online::LARGEST)
    }

    /// Their names, as in a sentence.
    pub fn names(self) -> String {
        let mut names: Vec<&str> = self.iter().map(Site::name).collect();
        let last = names.pop().unwrap_or_default();
        match names.is_empty() {
            true => last.to_owned(),
            false => format!("{} and {last}", names.join(", ")),
        }
    }
}

impl From<Site> for Sites {
    fn from(site: Site) -> Self {
        Self(1 << site as u8)
    }
}

impl FromIterator<Site> for Sites {
    fn from_iter<T: IntoIterator<Item = Site>>(sites: T) -> Self {
        let bits = sites.into_iter().map(|site| Self::from(site).0);
        Self(bits.fold(0, |all, bit| all | bit))
    }
}

impl Display for Sites {
    /// As on the command line.
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let names: Vec<String> = self.iter().map(|site| site.to_string()).collect();
        f.write_str(&names.join(","))
    }
}

impl FromStr for Sites {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        let sites = text.split(',');
        sites
            .map(|site| Site::from_str(site.trim(), true))
            .collect()
    }
}

/// Who can see a video that this program uploads.
#[derive(Clone, Copy, Debug, Default, PartialEq, ValueEnum)]
pub enum Visible {
    /// Everybody who has the link. The website only gets a meaningless name.
    #[default]
    Unlisted,
    /// Everybody, with the name of the file as the title.
    Public,
}

impl Display for Visible {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Unlisted => "unlisted",
            Self::Public => "public",
        })
    }
}

/// Whether somebody wrote a web address instead of the name of a file.
pub fn is_address(text: &str) -> bool {
    let start = |name: &str| {
        text.get(..name.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(name))
    };
    start("https://") || start("http://") || start("www.") || start("youtu.be/")
}

/// A link to a video.
#[derive(Debug, PartialEq)]
pub struct Link {
    pub site: Site,
    /// Not what somebody typed, but made again from the parts that matter: a
    /// program only ever gets this.
    pub address: String,
}

/// The parts of what somebody typed.
struct Typed<'a> {
    host: String,
    path: Vec<&'a str>,
    query: &'a str,
}

impl<'a> Typed<'a> {
    fn new(text: &'a str) -> Option<Self> {
        let (_, rest) = text.split_once("://").unwrap_or(("", text));
        let rest = rest.split('#').next()?;
        let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (host, path) = rest.split_once('/')?;
        let host = host.to_ascii_lowercase();
        Some(Self {
            host: host.strip_prefix("www.").unwrap_or(&host).to_owned(),
            path: path.split('/').filter(|part| !part.is_empty()).collect(),
            query,
        })
    }

    /// A value behind the question mark, when it only has letters, digits,
    /// `-` and `_`.
    fn value(&self, name: &str) -> Option<&'a str> {
        let mut values = self
            .query
            .split('&')
            .filter_map(|part| part.split_once('='));
        let (_, value) = values.find(|(known, _)| *known == name)?;
        is_word(value).then_some(value)
    }
}

fn is_word(text: &str) -> bool {
    let known = |letter: u8| letter.is_ascii_alphanumeric() || b"-_".contains(&letter);
    !text.is_empty() && text.bytes().all(known)
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|letter| letter.is_ascii_digit())
}

impl Link {
    pub fn parse(text: &str) -> Result<Self> {
        let find = || {
            let typed = Typed::new(text)?;
            let (site, address) = match typed.host.as_str() {
                "odysee.com" | "lbry.tv" => (Site::Odysee, odysee(&typed)?),
                "rumble.com" => (Site::Rumble, rumble(&typed)?),
                "vk.com" | "m.vk.com" | "new.vk.com" | "vk.ru" | "m.vk.ru" | "vkvideo.ru"
                | "m.vkvideo.ru" => (Site::Vk, vk(&typed)?),
                "rutube.ru" | "m.rutube.ru" => (Site::Rutube, rutube(&typed)?),
                "bilibili.com" | "m.bilibili.com" => (Site::Bilibili, bilibili(&typed)?),
                "nicovideo.jp" | "sp.nicovideo.jp" | "embed.nicovideo.jp" | "nico.ms" => {
                    (Site::Niconico, niconico(&typed)?)
                }
                _ => {
                    let id = youtube::video_id(text).ok()?;
                    (Site::YouTube, youtube::link(&id))
                }
            };
            Some(Self { site, address })
        };
        find().with_context(|| {
            format!(
                "{text} is not a link to a video on YouTube, Odysee, Rumble, VK Video, Rutube, Bilibili or Niconico"
            )
        })
    }
}

/// `@channel:1/video:2`, `video:2`, or `$/embed/video/2`.
fn odysee(typed: &Typed) -> Option<String> {
    /// A name with maybe an identifier.
    fn part(text: &str) -> Option<String> {
        // A plus is not a space here.
        let text = unescape(&text.replace('+', "%2B"));
        let (name, id) = match text.split_once([':', '#']) {
            Some((name, id)) => (name, Some(id)),
            None => (text.as_str(), None),
        };
        let (at, name) = match name.strip_prefix('@') {
            Some(name) => ("@", name),
            None => ("", name),
        };
        let wrong = |letter: char| "$@:/?#&\\".contains(letter) || letter.is_control();
        if name.is_empty() || name.contains(wrong) {
            return None;
        }
        let name = escape(name);
        match id {
            None => Some(format!("{at}{name}")),
            Some(id) => is_claim(id).then(|| format!("{at}{name}:{id}")),
        }
    }
    let is_claim_part = |text: &&str| is_claim(text);
    let path = match typed.path.as_slice() {
        ["$", "embed" | "download", rest @ ..] => rest,
        ["$", ..] => return None,
        all => all,
    };
    let path = match path {
        // The old form.
        [name, id] if !name.starts_with('@') => {
            let id = Some(id).filter(|id| is_claim_part(id))?;
            part(&format!("{name}:{id}"))?
        }
        [video] if !video.starts_with('@') => part(video)?,
        [channel, video] if !video.starts_with('@') => {
            format!("{}/{}", part(channel)?, part(video)?)
        }
        // A channel is not a video.
        _ => return None,
    };
    let mut address = format!("https://odysee.com/{path}");
    // The key of a video that is only for people with the link.
    if let (Some(key), Some(time)) = (typed.value("signature"), typed.value("signature_ts")) {
        address += &format!("?signature={key}&signature_ts={time}");
    }
    Some(address)
}

/// The identifier of a video on Odysee, or the start of it.
fn is_claim(id: &str) -> bool {
    let known = |letter: u8| matches!(letter, b'0'..=b'9' | b'a'..=b'f');
    (1..=40).contains(&id.len()) && id.bytes().all(known)
}

/// `v1abc-title.html` or `embed/v1abc`.
fn rumble(typed: &Typed) -> Option<String> {
    let page = |name: &str| {
        let known = |letter: u8| letter.is_ascii_alphanumeric() || b"-_.".contains(&letter);
        name.starts_with('v') && name.bytes().all(known)
    };
    match typed.path.as_slice() {
        ["embed", id] => {
            let id = id.rsplit('.').next()?;
            let known = id.bytes().all(|letter| letter.is_ascii_alphanumeric());
            (known && !id.is_empty()).then(|| format!("https://rumble.com/embed/{id}/"))
        }
        [name] if page(name) && !name.starts_with("videos") => {
            Some(format!("https://rumble.com/{name}"))
        }
        _ => None,
    }
}

/// `video-12_34`, `...?z=video-12_34`, or `video_ext.php?oid=-12&id=34`.
fn vk(typed: &Typed) -> Option<String> {
    let numbers = |owner: &str, video: &str| {
        let digits = owner.strip_prefix('-').unwrap_or(owner);
        is_number(digits) && is_number(video)
    };
    if typed.path == ["video_ext.php"] {
        let (owner, video) = (typed.value("oid")?, typed.value("id")?);
        if !numbers(owner, video) {
            return None;
        }
        let key = typed.value("hash");
        let key = key.map_or(String::new(), |key| format!("&hash={key}"));
        return Some(format!(
            "https://vk.com/video_ext.php?oid={owner}&id={video}{key}"
        ));
    }
    let known = |text: &str| {
        let kind = ["video", "clip"]
            .into_iter()
            .find(|kind| text.starts_with(kind))?;
        let (owner, video) = text[kind.len()..].split_once('_')?;
        numbers(owner, video).then(|| format!("{kind}{owner}_{video}"))
    };
    let shown = typed.query.split('&').find_map(|part| {
        let value = unescape(part.strip_prefix("z=")?);
        known(value.split('/').next()?)
    });
    let video = shown.or_else(|| typed.path.iter().find_map(|part| known(part)))?;
    // The key of a video that is only for people with the link.
    let key = typed.value("list");
    let key = key.map_or(String::new(), |key| format!("?list={key}"));
    Some(format!("https://vk.com/{video}{key}"))
}

/// `video/<id>/`, `video/private/<id>/?p=<key>`, or `play/embed/<id>`.
fn rutube(typed: &Typed) -> Option<String> {
    let (["video" | "shorts" | "embed", id] | ["video", "private", id] | ["play", "embed", id]) =
        typed.path.as_slice()
    else {
        return None;
    };
    let known = |letter: u8| letter.is_ascii_lowercase() || letter.is_ascii_digit();
    if id.len() != 32 || !id.bytes().all(known) {
        return None;
    }
    Some(match typed.value("p") {
        Some(key) => format!("https://rutube.ru/video/private/{id}/?p={key}"),
        None => format!("https://rutube.ru/video/{id}/"),
    })
}

/// `video/BV...`, with the number of the part when there are several.
fn bilibili(typed: &Typed) -> Option<String> {
    let ["video", id] = typed.path.as_slice() else {
        return None;
    };
    let kind = id.get(..2)?;
    let known = id.bytes().all(|letter| letter.is_ascii_alphanumeric());
    let known = known && id.len() > 2 && ["av", "bv"].contains(&kind.to_ascii_lowercase().as_str());
    let part = typed.value("p").filter(|part| is_number(part));
    let part = part.map_or(String::new(), |part| format!("?p={part}"));
    known.then(|| format!("https://www.bilibili.com/video/{id}{part}"))
}

/// `watch/sm123`, or `nico.ms/sm123`.
fn niconico(typed: &Typed) -> Option<String> {
    let id = match typed.path.as_slice() {
        ["watch" | "shorts", id] => id,
        [id] if typed.host == "nico.ms" => id,
        _ => return None,
    };
    let digits = id.trim_start_matches(|letter: char| letter.is_ascii_lowercase());
    let known = is_number(digits) && matches!(id.len() - digits.len(), 0 | 2);
    known.then(|| format!("https://www.nicovideo.jp/watch/{id}"))
}

/// A website for `upload`, and who can see the videos there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct To {
    pub site: Site,
    /// What `--privacy` says when this is not there.
    pub privacy: Option<Privacy>,
}

impl FromStr for To {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        let (site, privacy) = match text.split_once('=') {
            Some((site, privacy)) => (site, Some(privacy)),
            None => (text, None),
        };
        let wrong = |_| "give a website such as odysee, or odysee=public".to_owned();
        Ok(Self {
            site: Site::from_str(site, true).map_err(wrong)?,
            privacy: privacy
                .map(|privacy| Privacy::from_str(privacy, true).map_err(wrong))
                .transpose()?,
        })
    }
}

/// A browser that somebody uses, for websites that only show a video to people
/// who are logged in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub enum Browser {
    Firefox,
    Chrome,
    Edge,
    Brave,
    Chromium,
    Opera,
    Safari,
    Vivaldi,
}

impl Browser {
    pub fn name(self) -> &'static str {
        match self {
            Self::Firefox => "Firefox",
            Self::Chrome => "Chrome",
            Self::Edge => "Edge",
            Self::Brave => "Brave",
            Self::Chromium => "Chromium",
            Self::Opera => "Opera",
            Self::Safari => "Safari",
            Self::Vivaldi => "Vivaldi",
        }
    }
}

impl Display for Browser {
    /// As on the command line, and as yt-dlp calls it.
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(&self.name().to_ascii_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_data_makes_a_video_larger() {
        let usual = growth(Way::Direct, false, None);
        assert!((1.09..1.1).contains(&usual));
        assert_eq!(growth(Way::Direct, true, Some(4)), usual);
        // Half of it is repair data then.
        assert!(growth(Way::Direct, false, Some(127)) > 2.1);
        assert!(growth(Way::Dense, true, None) > growth(Way::Dense, false, None));
    }

    #[test]
    fn links_of_every_website_are_understood() {
        let claim = "e7d93d772bd87e2b62d5ab993c1c3ced86ebb396";
        let embed = format!("https://lbry.tv/$/embed/Episode-1/{claim}");
        let episode = format!("https://odysee.com/Episode-1:{claim}");
        for (text, site, address) in [
            (
                "https://youtu.be/jNQXAC9IVRw?si=abc",
                Site::YouTube,
                "https://www.youtube.com/watch?v=jNQXAC9IVRw",
            ),
            (
                "https://odysee.com/@Some.One:5/my-video:e?t=3#x",
                Site::Odysee,
                "https://odysee.com/@Some.One:5/my-video:e",
            ),
            (
                "https://odysee.com/@a:1/b:2?signature=0af&signature_ts=17&r=x",
                Site::Odysee,
                "https://odysee.com/@a:1/b:2?signature=0af&signature_ts=17",
            ),
            (
                "https://odysee.com/@a:1/A+b%20\u{e9}:2",
                Site::Odysee,
                "https://odysee.com/@a:1/A%2Bb%20%C3%A9:2",
            ),
            (&embed, Site::Odysee, &episode),
            (
                "https://rumble.com/v5pv5f-a-title.html?mref=1",
                Site::Rumble,
                "https://rumble.com/v5pv5f-a-title.html",
            ),
            (
                "https://rumble.com/embed/u4.v5pv5f/?pub=4",
                Site::Rumble,
                "https://rumble.com/embed/v5pv5f/",
            ),
            (
                "https://vk.com/video-77521_162222515?list=ln-aB1",
                Site::Vk,
                "https://vk.com/video-77521_162222515?list=ln-aB1",
            ),
            (
                "https://vkvideo.ru/@name?z=video-1_2%2Fclub1",
                Site::Vk,
                "https://vk.com/video-1_2",
            ),
            (
                "https://vk.com/video_ext.php?oid=-1&id=2&hash=ab&hd=2",
                Site::Vk,
                "https://vk.com/video_ext.php?oid=-1&id=2&hash=ab",
            ),
            (
                "https://rutube.ru/video/3eac3b4561676c17df9132a9a1e62e3e/?r=plwd",
                Site::Rutube,
                "https://rutube.ru/video/3eac3b4561676c17df9132a9a1e62e3e/",
            ),
            (
                "https://rutube.ru/video/private/884fb55f07a97ab673c7d654553e0f48/?p=x2Qoj-A",
                Site::Rutube,
                "https://rutube.ru/video/private/884fb55f07a97ab673c7d654553e0f48/?p=x2Qoj-A",
            ),
            (
                "https://m.bilibili.com/video/BV13x41117TL/?spm=1&p=2",
                Site::Bilibili,
                "https://www.bilibili.com/video/BV13x41117TL?p=2",
            ),
            (
                "https://nico.ms/sm9",
                Site::Niconico,
                "https://www.nicovideo.jp/watch/sm9",
            ),
            (
                "www.nicovideo.jp/watch/sm22312215?ref=x",
                Site::Niconico,
                "https://www.nicovideo.jp/watch/sm22312215",
            ),
        ] {
            assert!(is_address(text), "{text}");
            let link = Link::parse(text).unwrap();
            assert_eq!((link.site, link.address.as_str()), (site, address));
            // What comes out is a link too.
            assert_eq!(Link::parse(address).unwrap(), link, "{text}");
        }
    }

    #[test]
    fn other_addresses_are_refused() {
        for text in [
            "https://example.com/v5pv5f",
            "https://odysee.com.example.com/a:1",
            "https://odysee.com/",
            "https://odysee.com/@channel:1",
            "https://odysee.com/$/upload",
            "https://odysee.com/a:xyz",
            "https://odysee.com/a%2Fb:1",
            "https://rumble.com/videos",
            "https://rumble.com/c/someone",
            "https://rumble.com/embed/--exec",
            "https://vk.com/id1",
            "https://vk.com/video-1_x",
            "https://rutube.ru/video/short/",
            "https://www.bilibili.com/video/--exec",
            "https://www.nicovideo.jp/watch/--exec",
            "https://www.nicovideo.jp/user/1",
            "https://b23.tv/abc",
            "https://",
            "www.",
            "",
        ] {
            assert!(Link::parse(text).is_err(), "{text}");
        }
        for file in ["video.mp4", "/tmp/https:/a.mp4", "C:\\www.mp4", "\u{e9}"] {
            assert!(!is_address(file), "{file}");
        }
    }

    #[test]
    fn every_website_can_be_chosen() {
        for site in Site::value_variants() {
            assert_eq!(Site::from_str(&site.to_string(), true), Ok(*site));
            let about = site.about();
            assert!(about.page.starts_with("https://"));
            assert!(online::SIDES.contains(&about.side));
        }
        for browser in Browser::value_variants() {
            let name = browser.to_string();
            assert_eq!(Browser::from_str(&name, false), Ok(*browser));
        }
    }
}
