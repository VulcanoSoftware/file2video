//! Waiting until YouTube is ready with a new video.
//!
//! YouTube first makes small versions, which have lost the data, and can take
//! hours for the one in full quality. It tells nobody but the owner how far it
//! is, and never how large a video was. But every picture of a video for
//! websites says that, in a way that also survives in small versions. So this
//! reads the start of the largest version that is there, and waits for the one
//! that is as large as the original.
//!
//! How long that takes is a guess. It gets better with every wait, because
//! this remembers how fast YouTube was.

use crate::fetch::{self, Failure, PROGRESS, Programs};
use crate::online::{self, LARGEST};
use crate::sites::Link;
use crate::video::{self, human_duration};
use crate::{details, web, worker};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Smaller versions have lost the data of every video that is larger.
const USEFUL: usize = 1080;
/// A website rounds the sides of a video.
const ROUNDING: usize = 8;
/// The part of a version that says how large the original was, in seconds.
const START: f64 = 12.0;
/// After a longer time without a look, for example because the computer slept,
/// nobody knows when YouTube was ready.
const BLIND: Duration = Duration::from_secs(900);
/// How often reading the start of a version may fail.
const READS: u32 = 3;
/// How often looking may fail before this gives up.
const TRIES: u32 = 10;

/// What YouTube has of a video now.
#[derive(Debug, Default, PartialEq)]
struct Look {
    /// The largest version: its width, height and name. None when YouTube has
    /// not made any yet.
    best: Option<(usize, usize, String)>,
    /// How much of that version has to be downloaded for its start.
    start: u64,
    /// In seconds.
    length: f64,
    /// Seconds since 1970.
    uploaded: Option<u64>,
}

impl Look {
    /// From what yt-dlp says about a video.
    fn understand(about: &Value) -> Self {
        let number = |value: &Value| value.as_f64().unwrap_or(0.0);
        let length = number(&about["duration"]);
        let versions = about["formats"].as_array().into_iter().flatten();
        let best = versions
            .filter(|version| {
                version["vcodec"]
                    .as_str()
                    .is_some_and(|codec| codec != "none")
            })
            .filter_map(|version| {
                let side = |name: &str| version[name].as_f64().filter(|&side| side >= 1.0);
                let (width, height) = (side("width")? as usize, side("height")? as usize);
                let name = version["format_id"].as_str()?;
                Some((width, height, name, version))
            })
            .max_by(|one, other| {
                // The clearest one of that size.
                let key = |(width, height, _, version): &(usize, usize, &str, &Value)| {
                    (*width.min(height), number(&version["tbr"]))
                };
                let (one, other) = (key(one), key(other));
                one.0.cmp(&other.0).then(one.1.total_cmp(&other.1))
            });
        let start = best.map_or(0, |(.., version)| {
            // Kilobits per second.
            let rate = Some(number(&version["tbr"])).filter(|&rate| rate > 0.0);
            let pictures = rate.unwrap_or(5000.0) * 125.0 * START;
            // A version with sound begins with the places of all pictures.
            (pictures + length * 1500.0) as u64
        });
        Self {
            best: best.map(|(width, height, name, _)| (width, height, name.to_owned())),
            start: start.clamp(1 << 20, 64 << 20),
            length,
            // This can have a fraction too.
            uploaded: about["timestamp"].as_f64().map(|time| time as u64),
        }
    }

    /// The shortest side of the largest version, as websites name it.
    fn side(&self) -> usize {
        self.best
            .as_ref()
            .map_or(0, |(width, height, _)| *width.min(height))
    }

    /// How long ago it was uploaded.
    fn age(&self) -> Option<Duration> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Some(now.saturating_sub(Duration::from_secs(self.uploaded?)))
    }
}

/// What to do after a look.
#[derive(Debug, PartialEq)]
enum Next {
    Download,
    Wait,
    /// It takes so long that a larger version will probably never come.
    GiveUp,
}

/// Whether a version with this shortest side can be restored. `needed` is that
/// of the original, if that is known.
fn enough(side: usize, needed: Option<usize>) -> bool {
    // Without a size in it, the video is none for websites, or too small to
    // read.
    side + ROUNDING >= needed.unwrap_or(USEFUL)
}

fn next(side: usize, needed: Option<usize>, age: Duration, most: Duration) -> Next {
    if enough(side, needed) {
        Next::Download
    } else if age > most {
        Next::GiveUp
    } else {
        Next::Wait
    }
}

/// How long YouTube usually works on a video of `length` seconds. Once, in
/// January 2027, 3.7 hours of 2160p took "a few hours".
fn usual(length: f64, side: usize, pace: f64) -> Duration {
    let share = match side {
        0..=480 => 0.1,
        481..=720 => 0.2,
        721..=1080 => 0.4,
        1081..=1440 => 0.7,
        _ => 1.0,
    };
    Duration::from_secs_f64(120.0 + length.clamp(0.0, 1e6) * share * pace)
}

/// How fast YouTube was the last times, next to `usual`.
struct Pace;

impl Pace {
    fn file() -> PathBuf {
        fetch::tools().join("pace")
    }

    fn limited(pace: f64) -> f64 {
        if pace.is_finite() {
            pace.clamp(0.1, 10.0)
        } else {
            1.0
        }
    }

    fn read() -> f64 {
        let text = fs::read_to_string(Self::file()).unwrap_or_default();
        Self::limited(text.trim().parse().unwrap_or(1.0))
    }

    /// Learns from a video that took this long.
    fn learn(took: Duration, usual: Duration) {
        let pace = Self::read();
        let now = Self::limited(pace * took.as_secs_f64() / usual.as_secs_f64());
        // Only a better guess, so nothing depends on it.
        let _ = fs::write(Self::file(), format!("{:.3}", (pace + now) / 2.0));
    }
}

/// What people see while this waits.
fn rows(look: &Look, needed: Option<usize>, pause: Duration) -> Vec<(&'static str, String)> {
    let name = |side: usize| match side {
        0 => "nothing yet".to_owned(),
        2160 => "2160p (4K)".to_owned(),
        side => format!("{side}p"),
    };
    let mut rows = vec![
        ("YouTube has now", name(look.side())),
        (
            "Your file needs",
            needed.map_or("known when a larger version is there".to_owned(), name),
        ),
    ];
    if let Some(age) = look.age() {
        rows.push(("Uploaded", format!("{} ago", human_duration(age.as_secs()))));
    }
    if look.length > 0.0 {
        rows.push(("Length of the video", human_duration(look.length as u64)));
    }
    rows.push(("Looks again in", human_duration(pause.as_secs())));
    rows
}

/// What is left of the usual time, for people.
fn left(age: Duration, usual: Option<Duration>) -> String {
    match usual.map(|usual| usual.checked_sub(age)) {
        None => "YouTube does not tell how long this takes".to_owned(),
        Some(None) => "It takes longer than usual, so it can be ready any moment".to_owned(),
        Some(Some(left)) => format!(
            "About {} min left; this is an estimate, because YouTube does not tell",
            left.as_secs().div_ceil(60).max(1)
        ),
    }
}

/// One link that has to be ready.
pub struct Waiter<'a> {
    pub programs: &'a Programs,
    pub link: &'a Link,
    /// Reads the pictures.
    pub tools: &'a video::Tools,
}

impl Waiter<'_> {
    /// Returns when the video can be downloaded, or when waiting has no use.
    /// False when this could not find out anything.
    pub fn wait(&self) -> Result<bool, Failure> {
        worker::hurried();
        details::step("Looking whether YouTube is ready with the video");
        let mut look = match self.look() {
            Ok(look) => look,
            Err(error) => {
                worker::check().map_err(|error| Failure::Final(error.into()))?;
                crate::log::note(format_args!("No look at YouTube: {:#}", error.into_error()));
                // The download says what is wrong.
                return Ok(false);
            }
        };
        let (started, pace) = (Instant::now(), Pace::read());
        let (mut needed, mut read, mut waited, mut failed) = (None, 0, false, 0);
        let mut last = Duration::ZERO;
        loop {
            let side = look.side();
            let age = look.age().unwrap_or_default().max(started.elapsed());
            // Nobody waits for a video that is there for a long time.
            let most = (3 * usual(look.length, LARGEST, pace)).max(Duration::from_secs(2 * 3600));
            if needed.is_none() && side > read && side < LARGEST && age <= most {
                match self.original(&look) {
                    Ok(side_of_original) => (needed, read) = (side_of_original, side),
                    // A larger version comes, and otherwise the next look
                    // tries it again.
                    Err(Failure::Other(error)) if !enough(side, None) => {
                        crate::log::note(format_args!("Could not read the start: {error:#}"));
                    }
                    // Without it, nobody knows whether this version is enough.
                    Err(error) => return Err(error),
                }
            }
            let usual = (look.length > 0.0).then(|| {
                let long = look.length > online::LONG[1] as f64;
                let guess = if long { LARGEST } else { USEFUL };
                usual(look.length, needed.unwrap_or(guess), pace)
            });
            match next(side, needed, age, most) {
                Next::Download => {
                    if waited {
                        eprintln!("YouTube is ready with the video.");
                        if let (Some(age), Some(usual)) = (look.age(), usual)
                            && age.saturating_sub(last) < BLIND
                        {
                            Pace::learn(age, usual);
                        }
                    }
                    return Ok(true);
                }
                Next::GiveUp => {
                    if let Some(needed) = needed {
                        eprintln!(
                            "Warning: YouTube has {side}p after all this time, and not the {needed}p of the original. Trying it with that."
                        );
                    }
                    return Ok(true);
                }
                Next::Wait => {}
            }
            let news = !std::mem::replace(&mut waited, true);
            if news {
                eprintln!(
                    "YouTube is still working on this video. The download starts by itself when that is ready. Use --no-wait to try it now."
                );
            }
            if !self.rest(&look, needed, age, usual)? {
                eprintln!("Not waiting for YouTube any longer.");
                return Ok(true);
            }
            last = age;
            match self.look() {
                Ok(new) => (look, failed) = (new, 0),
                Err(Failure::Other(error)) if failed < TRIES => {
                    failed += 1;
                    eprintln!("Warning: could not look at YouTube: {error:#}. Trying again.");
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Waits for the next look, and tells how it goes. False when somebody
    /// does not want to wait any more.
    fn rest(
        &self,
        look: &Look,
        needed: Option<usize>,
        age: Duration,
        usual: Option<Duration>,
    ) -> Result<bool, Failure> {
        // Websites do not like programs that ask all the time.
        let tenth = usual
            .and_then(|usual| usual.checked_sub(age))
            .map(|left| left / 10);
        let pause = tenth
            .unwrap_or(Duration::from_secs(120))
            .clamp(Duration::from_secs(60), Duration::from_secs(300));
        let pause = if web::is_test() { pause / 100 } else { pause };
        let now: Vec<_> = rows(look, needed, pause);
        let now = now[..2]
            .iter()
            .map(|(name, value)| format!("{name}: {value}"));
        eprintln!(
            "{}. {}.",
            now.collect::<Vec<_>>().join(". "),
            left(age, usual)
        );
        let since = Instant::now();
        let mut told = None;
        while let Some(rest) = pause.checked_sub(since.elapsed()) {
            worker::check().map_err(|error| Failure::Final(error.into()))?;
            if worker::hurried() {
                return Ok(false);
            }
            if told.replace(rest.as_secs()) != Some(rest.as_secs()) {
                worker::waiting(age + since.elapsed(), usual, &rows(look, needed, rest));
            }
            std::thread::sleep(rest.min(Duration::from_millis(100)));
        }
        Ok(true)
    }

    fn look(&self) -> Result<Look, Failure> {
        let mut arguments = self.programs.arguments(self.link);
        arguments.push("--dump-json".into());
        let mut about = None;
        let run = self
            .programs
            .run(self.link, arguments, &std::env::temp_dir(), |line| {
                if line.starts_with('{') {
                    about = serde_json::from_str(line).ok();
                }
                true
            })?;
        match about {
            Some(about) if run.worked => Ok(Look::understand(&about)),
            _ if run.said.iter().any(|line| is_busy(line)) => Ok(Look::default()),
            _ => Err(fetch::problem(&run.said, self.link.site)),
        }
    }

    /// The shortest side of the original, when the best version tells that.
    fn original(&self, look: &Look) -> Result<Option<usize>, Failure> {
        let mut tries = 1;
        loop {
            match self.read(look) {
                Err(Failure::Other(error)) if tries < READS => {
                    crate::log::note(format_args!("Could not read the start: {error:#}"));
                    tries += 1;
                }
                result => return result,
            }
        }
    }

    fn read(&self, look: &Look) -> Result<Option<usize>, Failure> {
        let Some((width, height, name)) = &look.best else {
            return Ok(None);
        };
        let folder = tempfile::tempdir().map_err(|error| Failure::Other(error.into()))?;
        let mut arguments = self.programs.arguments(self.link);
        arguments.extend([
            format!("--format={name}"),
            "--no-part".into(),
            "--output=start.%(ext)s".into(),
        ]);
        let run = self
            .programs
            .run(self.link, arguments, folder.path(), |line| {
                let done = line.strip_prefix(PROGRESS).and_then(fetch::progress);
                done.is_none_or(|(done, _)| done < look.start)
            })?;
        if !run.worked {
            return Err(fetch::problem(&run.said, self.link.site));
        }
        let files = fs::read_dir(folder.path()).into_iter().flatten().flatten();
        let mut files = files.map(|file| file.path());
        let found = files.find_map(|file| {
            online::detect(self.tools, &file, *width, *height, false)
                .ok()
                .flatten()
        });
        worker::check().map_err(|error| Failure::Final(error.into()))?;
        let side = found.map(|header| header.width.min(header.height));
        crate::log::note(format_args!(
            "The original is {side:?}, says {width}x{height}"
        ));
        Ok(side)
    }
}

/// Whether this is how YouTube says that it has no version at all yet.
fn is_busy(line: &str) -> bool {
    line.starts_with("ERROR: ") && line.to_lowercase().contains("processing this video")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn the_largest_version_counts() {
        let version = |name: &str, width: usize, height: usize, rate: f64, codec: &str| json!({"format_id": name, "width": width, "height": height, "tbr": rate, "vcodec": codec});
        let look = Look::understand(&json!({
            "duration": 100.5,
            "timestamp": 1_798_761_600.0,
            "formats": [
                {"format_id": "sb0", "width": 4000, "height": 4000, "vcodec": "none"},
                {"format_id": "140", "vcodec": "none", "width": null, "height": null},
                version("136", 1280, 720, 900.0, "avc1"),
                version("247", 1280, 720, 1500.0, "vp9"),
                version("18", 640, 360, 9000.0, "avc1"),
            ],
        }));
        assert_eq!(look.best, Some((1280, 720, "247".to_owned())));
        assert_eq!((look.side(), look.length), (720, 100.5));
        assert_eq!(look.uploaded, Some(1_798_761_600));
        // Upright.
        let about = json!({"formats": [version("a", 360, 640, 1.0, "avc1")]});
        assert_eq!(Look::understand(&about).side(), 360);
        // A version without a size says nothing.
        let about = json!({"formats": [{"format_id": "a", "vcodec": "avc1"}]});
        assert_eq!(Look::understand(&about).side(), 0);
    }

    #[test]
    fn only_the_full_quality_is_ready() {
        let now = |side, needed| next(side, needed, HOUR, 2 * HOUR);
        assert_eq!(now(1080, Some(2160)), Next::Wait);
        assert_eq!(now(2160, Some(2160)), Next::Download);
        assert_eq!(now(720, Some(720)), Next::Download);
        // YouTube makes every size even, for example.
        assert_eq!(now(1078, Some(1080)), Next::Download);
        // Nobody knows how large it was.
        assert_eq!(now(0, None), Next::Wait);
        assert_eq!(now(720, None), Next::Wait);
        assert_eq!(now(1080, None), Next::Download);
        // An old video does not get any better.
        assert_eq!(next(360, Some(1080), 3 * HOUR, 2 * HOUR), Next::GiveUp);
    }

    #[test]
    fn the_time_that_is_left_is_an_estimate() {
        let long = usual(3.7 * 3600.0, 2160, 1.0);
        assert!(long > 3 * HOUR && long < 5 * HOUR);
        assert!(usual(60.0, 1080, 1.0) < Duration::from_secs(600));
        assert!(usual(3600.0, 1080, 2.0) > usual(3600.0, 1080, 1.0));
        assert!(left(HOUR, Some(2 * HOUR)).contains("About 60 min left; this is an estimate"));
        assert!(left(3 * HOUR, Some(2 * HOUR)).contains("longer than usual"));
        assert!(left(HOUR, None).contains("does not tell"));
        // Whatever is in the file.
        assert_eq!(Pace::limited(f64::NAN), 1.0);
        assert_eq!(Pace::limited(1e9), 10.0);
    }

    #[test]
    fn a_video_without_any_version_is_not_gone() {
        assert!(is_busy(
            "ERROR: [youtube] abc: Video unavailable. We're processing this video. Check back later."
        ));
        assert!(!is_busy("ERROR: [youtube] abc: Video unavailable"));
    }
}
