//! Says beforehand how large and how long a video becomes, and how much time
//! it takes to make.
//!
//! The length follows from the format. The size of the data does too, but the
//! background of a stealth video makes the rest a guess. The time is only shown
//! after a first video of the same kind on this computer.

use super::{Create, Style};
use crate::format::{CRYPTO_SIZE, Layout, META_SIZE, video_dimension};
use crate::parts::Split;
use crate::payload::Source;
use crate::sites::{self, Sites, Way};
use crate::video::{human_duration, size_text};
use crate::{bundle, direct, download, lattice, online, package, payload, scenery, stealth, video};
use anyhow::Result;
use eframe::egui;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// What must be read from a file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fact {
    /// The size of a file, and roughly what is left of it after compression.
    File {
        size: u64,
        part: f64,
    },
    /// The size of a picture of the background.
    Background {
        width: usize,
        height: usize,
    },
    Unknown,
}

/// One video can be both a file to store and the background.
type Key = (Role, PathBuf);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Role {
    File,
    Background,
}

/// Remembers what was read from the files. Reading happens on another thread,
/// because a disk can be slow.
pub struct Facts {
    known: HashMap<Key, Option<Fact>>,
    sender: Sender<(Key, Fact)>,
    receiver: Receiver<(Key, Fact)>,
    /// Bytes per second for every kind of video.
    speeds: HashMap<String, f64>,
    file: PathBuf,
}

const SPEEDS: &str = "file2video-speed.conf";
/// The start of a small file takes most of the time.
const ENOUGH: u64 = 2_000_000;

fn read_file(path: &Path) -> Result<Fact> {
    let package = package::from(&[path.to_owned()], Path::new(""))?;
    let source = Source {
        package: package.as_ref(),
        ..path.into()
    };
    let (size, part) = (source.total()?, source.estimate(true)?);
    let part = if part < payload::WORTH { part } else { 1.0 };
    Ok(Fact::File { size, part })
}

fn read_background(path: &Path) -> Result<Fact> {
    if scenery::named(path).is_some() {
        let (width, height) = scenery::SIZE;
        return Ok(Fact::Background { width, height });
    }
    let ffmpeg = bundle::ffmpeg()
        .or_else(download::cached)
        .unwrap_or_else(|| video::default_ffmpeg().into());
    let tools = video::Tools {
        ffmpeg,
        ffprobe: None,
        threads: 0,
        gpu: video::Gpu::Off,
    };
    let stream = crate::describe(&tools, path)?;
    Ok(Fact::Background {
        width: stream.width,
        height: stream.height,
    })
}

impl Facts {
    /// `folder` is where the speeds are kept.
    pub fn new(folder: &Path) -> Self {
        let (sender, receiver) = channel();
        let file = folder.join(SPEEDS);
        let speeds = fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let (kind, speed) = line.split_once(' ')?;
                let speed = speed.parse::<f64>().ok()?;
                (speed.is_finite() && speed > 0.0).then(|| (kind.to_owned(), speed))
            })
            .collect();
        Self {
            known: HashMap::new(),
            sender,
            receiver,
            speeds,
            file,
        }
    }

    /// Files may change while the window is open.
    pub fn forget(&mut self) {
        self.known.clear();
    }

    /// What is known about a file; the first question starts the reading.
    fn get(&mut self, role: Role, path: &Path, ctx: &egui::Context) -> Option<Fact> {
        while let Ok((key, fact)) = self.receiver.try_recv() {
            self.known.insert(key, Some(fact));
        }
        let key = (role, path.to_owned());
        if let Some(known) = self.known.get(&key) {
            return *known;
        }
        self.known.insert(key.clone(), None);
        let (sender, ctx) = (self.sender.clone(), ctx.clone());
        std::thread::spawn(move || {
            let fact = match role {
                Role::File => read_file(&key.1),
                Role::Background => read_background(&key.1),
            };
            let _ = sender.send((key, fact.unwrap_or(Fact::Unknown)));
            ctx.request_repaint();
        });
        None
    }

    /// Remembers how long a video took.
    pub fn learn(&mut self, kind: &str, bytes: u64, time: Duration) {
        if bytes < ENOUGH || time.is_zero() {
            return;
        }
        let speed = bytes as f64 / time.as_secs_f64();
        self.speeds.insert(kind.to_owned(), speed);
        let mut lines: Vec<String> = self
            .speeds
            .iter()
            .map(|(kind, speed)| format!("{kind} {speed:.0}\n"))
            .collect();
        lines.sort();
        // Only a guess gets lost when this fails.
        if let Some(folder) = self.file.parent() {
            let _ = crate::download::make_folder(folder);
        }
        let _ = fs::write(&self.file, lines.concat());
    }

    /// The size of everything that the next video gets.
    pub fn size(&mut self, create: &Create, ctx: &egui::Context) -> Option<u64> {
        let mut sum = 0;
        for path in create.inputs() {
            match self.get(Role::File, path, ctx)? {
                Fact::File { size, .. } => sum += size,
                _ => return None,
            }
        }
        Some(sum)
    }

    /// The size of the pictures of a stealth video.
    pub fn background(&mut self, create: &Create, ctx: &egui::Context) -> Option<(usize, usize)> {
        let path = create.background.as_ref();
        match self.get(
            Role::Background,
            path.filter(|_| create.style == Style::Stealth)?,
            ctx,
        )? {
            Fact::Background { width, height } => Some((width, height)),
            _ => None,
        }
    }

    /// The expectation for all chosen files, or nothing when it is not known.
    pub fn forecast(&mut self, create: &Create, ctx: &egui::Context) -> Option<Forecast> {
        let background = match (create.style, &create.background) {
            (Style::Compact, _) => None,
            (Style::Stealth, None) => return None,
            (Style::Stealth, Some(path)) => match self.get(Role::Background, path, ctx)? {
                Fact::Background { width, height } => Some((width, height)),
                _ => return None,
            },
        };
        let mut files = Vec::new();
        for path in create.input.iter().chain(&create.waiting) {
            match self.get(Role::File, path, ctx)? {
                Fact::File { size, part } => files.push((size, part)),
                _ => return None,
            }
        }
        if create.together {
            let size: u64 = files.iter().map(|(size, _)| size).sum();
            let left: f64 = files.iter().map(|(size, part)| *size as f64 * part).sum();
            files = vec![(size, left / size.max(1) as f64)];
        }
        let mut sum = Forecast::default();
        for (size, part) in files {
            let one = expect(create, size, part, background)?;
            sum.input += size;
            sum.bytes += one.bytes;
            sum.seconds += one.seconds;
            sum.videos += one.videos;
        }
        sum.time = self
            .speeds
            .get(&create.kind())
            .map(|speed| Duration::from_secs_f64((sum.input as f64 / speed).min(1e9)));
        Some(sum)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Forecast {
    /// The size of the files.
    input: u64,
    /// The size of the videos.
    bytes: u64,
    /// How long the videos play.
    seconds: u64,
    videos: u64,
    /// How long it takes to make them.
    time: Option<Duration>,
}

impl Forecast {
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let mut rows = vec![
            (
                "Size",
                format!(
                    "about {}, from {}",
                    size_text(self.bytes),
                    size_text(self.input)
                ),
            ),
            (
                "Playing time",
                match self.seconds {
                    0 => "less than a second".to_owned(),
                    seconds => format!("about {}", human_duration(seconds)),
                },
            ),
            (
                "Time to make it",
                match self.time {
                    Some(time) if time.as_secs() < 2 => "a few seconds".to_owned(),
                    Some(time) => format!(
                        "about {}, going by your last video of this kind",
                        human_duration(time.as_secs())
                    ),
                    None => "known after your first larger video of this kind".to_owned(),
                },
            ),
        ];
        if self.videos > 1 {
            rows.insert(0, ("Videos", self.videos.to_string()));
        }
        rows
    }
}

/// The largest part of a file that fits in a video that these websites accept.
fn room(sites: Sites, create: &Create, (width, height): (usize, usize)) -> Option<u64> {
    let plain = create.style == Style::Compact;
    let mut header = online::Header::usual(1, plain).ok()?;
    (header.width, header.height) = (width, height);
    let side = Some(sites.side());
    let growth = online::growth(plain, create.h264, false);
    Some(header.room_on(sites, online::FPS, side, growth)).filter(|&room| room > 0)
}

/// The expectation for one file of `size` bytes, of which `part` is left after
/// compression.
fn expect(
    create: &Create,
    size: u64,
    part: f64,
    background: Option<(usize, usize)>,
) -> Option<Forecast> {
    let plain = background.is_none();
    let picture = background.map_or((1920, 1080), |(width, height)| {
        online::standard_size(width, height)
    });
    let each = match create.split {
        Some(Split::Size(each)) => each,
        Some(Split::Sites(sites)) if !create.online => {
            let way = match create.style {
                Style::Compact => Way::Direct,
                Style::Stealth if create.robust => Way::Robust,
                Style::Stealth => Way::Dense,
            };
            (sites.largest() as f64 / sites::growth(way, create.h264, None)) as u64
        }
        Some(Split::Sites(sites)) => room(sites, create, picture)?,
        _ => u64::MAX,
    };
    let videos = size.div_ceil(each).max(1);
    let stored = (size as f64 * part) as u64 / videos;
    let payload = stored + (META_SIZE + CRYPTO_SIZE) as u64 + 30;
    let twice = if create.h264 { 2.0 } else { 1.0 };
    let fps = u64::from(online::FPS);
    let (bytes, frames) = if create.online {
        let mut header = online::Header::usual(stored, plain).ok()?;
        (header.width, header.height) = picture;
        header.shorten(online::FPS, create.places().side());
        let factor = if plain { 2.4 } else { 4.0 } * twice;
        ((stored as f64 * factor) as u64, header.frames())
    } else if let Some((width, height)) = background {
        let build = match (create.robust, create.h264) {
            (false, false) => lattice::Grid::thirds,
            (false, true) => lattice::Grid::new,
            (true, false) => lattice::Grid::strong,
            (true, true) => lattice::Grid::robust,
        };
        let block = stealth::BLOCK;
        let (width, height) = (width / block * block, height / block * block);
        let mut grid = build(width, height, i16::from(create.intensity)).ok()?;
        grid.gaps = create.gaps && create.h264 && !create.robust;
        let layout = Layout::compact(payload, usize::from(grid.parity())).ok()?;
        let frames = stealth::Layer::Lattice(grid).frames(layout.protected);
        let factor = if create.robust { 2.2 } else { 1.12 } * twice;
        ((stored as f64 * factor) as u64, frames)
    } else {
        let side = |pixels: usize| video_dimension(pixels / 8);
        let (width, height) = direct::dimensions(side(1920), side(1080));
        let layout = Layout::compact(payload, direct::PARITY).ok()?;
        let frames = direct::frames(layout.words, width, height);
        (direct::video_bytes(frames, width, height), frames)
    };
    Some(Forecast {
        input: size,
        bytes: bytes * videos,
        seconds: (frames * videos).div_ceil(fps),
        videos,
        time: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::Site;

    fn create() -> Create {
        super::super::App::new("file2video".into(), None).create
    }

    #[test]
    fn expectations_are_close_to_real_videos() {
        let mut create = create();
        let size = 1 << 30;
        let compact = expect(&create, size, 1.0, None).unwrap();
        let ratio = compact.bytes as f64 / size as f64;
        assert!((1.01..1.03).contains(&ratio), "{ratio}");
        let half = expect(&create, size, 0.5, None).unwrap();
        assert!(half.bytes < compact.bytes * 51 / 100);
        // Splitting hardly changes the sum.
        create.split = Some(Split::Size(300 << 20));
        let split = expect(&create, size, 1.0, None).unwrap();
        assert_eq!(split.videos, 4);
        assert!(split.bytes.abs_diff(compact.bytes) < size / 1000);

        create.split = None;
        create.style = Style::Stealth;
        let dense = expect(&create, size, 1.0, Some((1920, 1080))).unwrap();
        create.robust = true;
        let robust = expect(&create, size, 1.0, Some((1920, 1080))).unwrap();
        assert!(robust.seconds > dense.seconds && robust.bytes > dense.bytes);
        create.online = true;
        create.split = Some(Split::Sites(Site::YouTube.into()));
        let online = expect(&create, size, 1.0, Some((1920, 1080))).unwrap();
        assert!(online.videos > 1 || online.seconds <= online::LONGEST);
        assert!(online.seconds / online.videos <= online::LONGEST);
    }

    #[test]
    fn expectations_know_the_website() {
        let mut create = create();
        create.choose_sites(Site::Odysee.into());
        let videos = |create: &Create, size| expect(create, size, 1.0, None).unwrap().videos;
        assert_eq!(videos(&create, 13 << 30), 1);
        assert_eq!(videos(&create, 16 << 30), 2);
        // Rumble shows nothing larger than 1080p, so it takes more frames.
        create.choose_sites(Site::Rumble.into());
        let rumble = expect(&create, 300_000_000, 1.0, None).unwrap();
        assert_eq!(rumble.videos, 1);
        assert!((140..147).contains(&(rumble.seconds / 60)), "{rumble:?}");
        let large = expect(&create, 300_000_000, 1.0, Some((3840, 2160))).unwrap();
        let usual = expect(&create, 300_000_000, 1.0, Some((1920, 1080))).unwrap();
        assert_eq!(large, usual);
        create.choose_sites(Site::YouTube.into());
        let youtube = expect(&create, 300_000_000, 1.0, None).unwrap();
        assert!(youtube.seconds * 3 < rumble.seconds);
        // A video for both is as good for the one that accepts least.
        create.choose_sites(create.places().set(Site::Rumble, true));
        assert_eq!(expect(&create, 300_000_000, 1.0, None).unwrap(), rumble);
    }

    #[test]
    fn a_background_can_also_be_a_file_to_store() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let path = temp.path().join("folder");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("a"), [1; 500]).unwrap();
        let mut facts = Facts::new(temp.path());
        let mut wait = |role| {
            (0..500).find_map(|_| {
                std::thread::sleep(Duration::from_millis(10));
                facts.get(role, &path, &ctx)
            })
        };
        assert_eq!(wait(Role::Background), Some(Fact::Unknown));
        assert!(matches!(
            wait(Role::File),
            Some(Fact::File { size: 500.., .. })
        ));
        assert_eq!(wait(Role::Background), Some(Fact::Unknown));
    }

    #[test]
    fn speeds_are_remembered() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let path = temp.path().join("data");
        fs::write(&path, vec![1; 3000]).unwrap();
        let mut create = create();
        create.input = Some(path);
        let wait = |facts: &mut Facts| {
            (0..500)
                .find_map(|_| {
                    std::thread::sleep(Duration::from_millis(10));
                    facts.forecast(&create, &ctx)
                })
                .unwrap()
        };
        let mut facts = Facts::new(&temp.path().join("cache"));
        assert_eq!(wait(&mut facts).time, None);
        facts.learn(&create.kind(), 100, Duration::from_secs(1));
        assert_eq!(wait(&mut facts).time, None);
        facts.learn(&create.kind(), ENOUGH, Duration::from_secs(2));
        let mut facts = Facts::new(&temp.path().join("cache"));
        let time = wait(&mut facts).time.unwrap();
        assert!((time.as_secs_f64() - 0.003).abs() < 1e-6);
    }
}
