//! One file in several videos, and jobs that continue after an interruption.
//!
//! Every part is a normal video that says which part it is. A video that has
//! its final name is complete, so a job that is stopped only loses the part it
//! was busy with. A small file next to the videos remembers which parts are
//! ready. Restored parts wait as hidden files until all of them are there.

use crate::crypto::{self, Kdf};
use crate::format::{MAX_PARTS, Part};
use crate::payload::Source;
use crate::sites::Sites;
use crate::video::size_text;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;

/// How much of the file goes into every video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    /// As much as all these websites accept in one video.
    Sites(Sites),
    Size(u64),
}

impl Split {
    /// Also for these websites. A size stays what the user chose.
    pub fn with(self, more: Sites) -> Self {
        match self {
            Self::Sites(sites) => Self::Sites(sites.iter().chain(more.iter()).collect()),
            size => size,
        }
    }
}

/// What happened to videos that an earlier job made and that are gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// They are in another place.
    Moved,
    /// They are lost, so make them again.
    Again,
}

/// What the user says about videos that are gone. Nobody else knows whether
/// they still exist somewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    fate: Fate,
    /// The parts it is about, from 0; `None` for all that are gone when the
    /// job starts.
    parts: Option<BTreeSet<u32>>,
    /// The job it is about. Another one can have the same file and numbers.
    set: Option<u128>,
}

impl Missing {
    /// About the videos of this job that are gone now.
    pub fn new(fate: Fate, job: &Unfinished) -> Self {
        Self {
            fate,
            parts: Some(job.gone.clone()),
            set: Some(job.set),
        }
    }

    /// What happened to this part, when the answer was also about that one.
    pub fn fate(&self, plan: &Plan, index: u32) -> Option<Fate> {
        let known = self.parts.as_ref().is_none_or(|all| all.contains(&index))
            && self.set.is_none_or(|set| set == plan.id());
        known.then_some(self.fate)
    }
}

impl FromStr for Missing {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        let (fate, parts) = match text.split_once(':') {
            Some((fate, parts)) => (fate, Some(parts)),
            None => (text, None),
        };
        // The window adds the job that it asked about.
        let (parts, set) = match parts.and_then(|parts| parts.split_once('@')) {
            Some((parts, set)) => (Some(parts), Some(set)),
            None => (parts, None),
        };
        let set = set.map(|set| {
            let whole = set.len() == 32 && set.bytes().all(|digit| digit.is_ascii_hexdigit());
            u128::from_str_radix(set, 16).ok().filter(|_| whole)
        });
        let fate = match fate {
            "moved" => Some(Fate::Moved),
            "again" => Some(Fate::Again),
            _ => None,
        };
        // The numbers in the names start at 1.
        let number = |text: &str| {
            let number = text.parse().ok()?;
            (1..=MAX_PARTS).contains(&number).then(|| number - 1)
        };
        let ranges = parts.map(|parts| {
            let mut all = BTreeSet::new();
            for range in parts.split(',') {
                let (first, last) = range.split_once('-').unwrap_or((range, range));
                let (first, last) = (number(first)?, number(last)?);
                if first > last {
                    return None;
                }
                all.extend(first..=last);
            }
            Some(all)
        });
        match (fate, ranges, set) {
            (Some(fate), None, None) => Ok(Self {
                fate,
                parts: None,
                set: None,
            }),
            (Some(fate), Some(Some(parts)), None | Some(Some(_))) => Ok(Self {
                fate,
                parts: Some(parts),
                set: set.flatten(),
            }),
            _ => Err("give moved or again, or for some of the parts moved:1,3-5".to_owned()),
        }
    }
}

impl Display for Missing {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(match self.fate {
            Fate::Moved => "moved",
            Fate::Again => "again",
        })?;
        let mut sign = ':';
        let mut parts = self.parts.iter().flatten().copied().peekable();
        while let Some(first) = parts.next() {
            let mut last = first;
            while let Some(next) = parts.next_if_eq(&(last + 1)) {
                last = next;
            }
            write!(f, "{sign}{}", first + 1)?;
            if last > first {
                write!(f, "-{}", last + 1)?;
            }
            sign = ',';
        }
        self.set.map_or(Ok(()), |set| write!(f, "@{set:032x}"))
    }
}

const UNITS: [(&str, u64); 3] = [("GB", 1 << 30), ("MB", 1 << 20), ("KB", 1 << 10)];

impl FromStr for Split {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        if let Ok(sites) = text.parse() {
            return Ok(Self::Sites(sites));
        }
        let text = text.trim().to_ascii_uppercase();
        let digits = text.trim_end_matches(|letter: char| letter.is_ascii_alphabetic());
        let unit = text[digits.len()..].trim_end_matches('B');
        let factor = match unit {
            "" => Some(1),
            unit => UNITS
                .iter()
                .find(|(name, _)| name.trim_end_matches('B') == unit)
                .map(|(_, factor)| *factor),
        };
        factor
            .zip(digits.trim().parse::<u64>().ok())
            .and_then(|(factor, number)| number.checked_mul(factor))
            .filter(|&size| size >= 1024)
            .map(Self::Size)
            .ok_or_else(|| {
                "give a size such as 500MB or 4GB (at least 1KB), or a website such as youtube"
                    .to_owned()
            })
    }
}

impl Display for Split {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let size = match self {
            Self::Sites(sites) => return sites.fmt(f),
            Self::Size(size) => size,
        };
        match UNITS.iter().find(|(_, unit)| size.is_multiple_of(*unit)) {
            Some((name, unit)) => write!(f, "{}{name}", size / unit),
            None => write!(f, "{size}"),
        }
    }
}

/// The name of one of the videos: `name.part02of12.mp4`.
fn part_path(output: &Path, index: u32, count: u32) -> PathBuf {
    let stem = output.file_stem().unwrap_or_default().to_string_lossy();
    let extension = output.extension().map_or(String::new(), |extension| {
        format!(".{}", extension.to_string_lossy())
    });
    let digits = count.to_string().len();
    output.with_file_name(format!(
        "{stem}.part{:0digits$}of{count}{extension}",
        index + 1
    ))
}

/// The name without its number, if it is the name of a part.
fn family(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let (start, rest) = name.rsplit_once(".part")?;
    let (number, rest) = rest.split_once("of")?;
    let (count, extension) = rest.split_once('.').unwrap_or((rest, ""));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (digits(number) && digits(count)).then(|| format!("{start}/{count}/{extension}"))
}

/// The other parts that are next to a video with the name of a part, or just
/// that video.
pub fn siblings(path: &Path) -> Result<Vec<PathBuf>> {
    let Some(own) = family(path) else {
        return Ok(vec![path.to_owned()]);
    };
    let mut found = files_in(crate::parent(path))?;
    found.retain(|other| family(other).as_ref() == Some(&own));
    if found.is_empty() {
        found.push(path.to_owned());
    }
    Ok(found)
}

/// The files in a folder, in the order of their names.
pub fn files_in(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)
        .with_context(|| format!("could not read the folder {}", folder.display()))?
    {
        let path = entry?.path();
        if path.is_file() {
            files.push(match folder == Path::new(".") {
                true => path.file_name().map_or(path.clone(), PathBuf::from),
                false => path,
            });
        }
    }
    files.sort();
    Ok(files)
}

/// The path itself, or the first `name (2).mp4` for which no part exists yet.
/// An earlier job that is not finished keeps its name.
pub fn free_output(output: &Path) -> PathBuf {
    let files = files_in(crate::parent(output)).unwrap_or_default();
    let names: Vec<String> = files.iter().filter_map(|path| family(path)).collect();
    let stem = output.file_stem().unwrap_or_default().to_string_lossy();
    let mut free = output.to_owned();
    let mut number = 2;
    loop {
        let start = format!(
            "{}/",
            free.file_stem().unwrap_or_default().to_string_lossy()
        );
        let taken = free.exists() || names.iter().any(|name| name.starts_with(&start));
        if !taken || resume_path(&free).exists() {
            return free;
        }
        free = output.with_file_name(format!("{stem} ({number}).mp4"));
        number += 1;
    }
}

/// Where a job remembers how far it is.
pub fn resume_path(output: &Path) -> PathBuf {
    let mut name = output.as_os_str().to_owned();
    name.push(".file2video-resume");
    name.into()
}

/// Everything in the file of `resume_path`.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    set: [u8; 16],
    pub split: String,
    /// The largest size of a part.
    each: u64,
    total: u64,
    /// Changes when the file changes (see `Source::state`).
    state: u128,
    /// Recognises the password, without saying what it is.
    lock: Option<([u8; 16], [u8; 32])>,
    done: BTreeMap<u32, Done>,
}

/// A video that is ready.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Done {
    /// The hash of what is in it, because two files can have the same size and
    /// date.
    hash: [u8; 32],
    /// Whether it was read back.
    checked: bool,
    /// The size and the date of the video, to recognise it. Earlier versions
    /// did not write this down.
    video: Option<(u64, u128)>,
}

const TITLE: &str = "file2video resume 2";

fn hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let mut out = [0; N];
    if text.len() != 2 * N || !text.is_ascii() {
        return None;
    }
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * index..][..2], 16).ok()?;
    }
    Some(out)
}

fn fingerprint(password: &[u8], salt: &[u8; 16]) -> Result<[u8; 32]> {
    let key = Kdf::ARGON2.derive(password, salt)?;
    let mut hash = Sha256::new();
    hash.update(b"file2video resume");
    hash.update(*key);
    Ok(hash.finalize().into())
}

impl Saved {
    fn id(&self) -> u128 {
        u128::from_be_bytes(self.set)
    }

    fn parse(text: &str) -> Option<Self> {
        // A line that was not written completely does not count.
        let whole = &text[..text.rfind('\n')?];
        let mut lines = whole.lines();
        if lines.next()? != TITLE {
            return None;
        }
        let mut field = |name: &str| lines.next()?.strip_prefix(name)?.strip_prefix(' ');
        let saved = Self {
            set: unhex(field("set")?)?,
            split: field("split")?.to_owned(),
            each: field("each")?.parse().ok().filter(|&each| each > 0)?,
            total: field("total")?.parse().ok()?,
            state: field("state")?.parse().ok()?,
            lock: match field("password")? {
                "none" => None,
                lock => {
                    let (salt, check) = lock.split_once(' ')?;
                    Some((unhex(salt)?, unhex(check)?))
                }
            },
            done: BTreeMap::new(),
        };
        let done = lines
            .map(|line| {
                let mut words = line.strip_prefix("done ")?.split(' ');
                let index = words.next()?.parse().ok()?;
                let hash = unhex(words.next()?)?;
                let checked = words.next()? == "checked";
                let video = match (words.next(), words.next()) {
                    (Some(size), Some(date)) => Some((size.parse().ok()?, date.parse().ok()?)),
                    _ => None,
                };
                let done = Done {
                    hash,
                    checked,
                    video,
                };
                Some((index, done))
            })
            .collect::<Option<_>>()?;
        Some(Self { done, ..saved })
    }

    fn text(&self) -> String {
        let lock = match &self.lock {
            Some((salt, check)) => format!("{} {}", hex(salt), hex(check)),
            None => "none".to_owned(),
        };
        let mut text = format!(
            "{TITLE}\nset {}\nsplit {}\neach {}\ntotal {}\nstate {}\npassword {lock}\n",
            hex(&self.set),
            self.split,
            self.each,
            self.total,
            self.state,
        );
        for (index, done) in &self.done {
            let checked = if done.checked { "checked" } else { "written" };
            text.push_str(&format!("done {index} {} {checked}", hex(&done.hash)));
            if let Some((size, date)) = done.video {
                text.push_str(&format!(" {size} {date}"));
            }
            text.push('\n');
        }
        text
    }

    fn load(path: &Path) -> Result<Option<Self>> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map(Some).with_context(|| {
                format!("{} is damaged; delete it to start again", path.display())
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("could not read {}", path.display())),
        }
    }

    /// Replaces the whole file, so that it is always complete.
    fn store(&self, path: &Path) -> Result<()> {
        let write = || -> Result<()> {
            let mut file = crate::temporary(crate::parent(path))?;
            file.write_all(self.text().as_bytes())?;
            file.as_file().sync_all()?;
            replace(file, path)?;
            Ok(())
        };
        write().with_context(|| format!("could not write {}", path.display()))
    }

    fn count(&self) -> u64 {
        self.total.div_ceil(self.each).max(1)
    }
}

pub type State = (u64, u128);

/// The size and the date of a video. A date that cannot be written down does
/// not count, so that the video is read back.
pub fn video_state(path: &Path) -> Option<State> {
    state_of(&fs::metadata(path).ok()?)
}

fn state_of(about: &fs::Metadata) -> Option<State> {
    let age = about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((about.len(), age.as_nanos()))
}

fn exact(about: &fs::Metadata) -> (u64, Option<SystemTime>) {
    (about.len(), about.modified().ok())
}

/// A video that stays recognisable: no other file can be the same one while
/// this is open, also when it has the same name, size and date.
pub struct Seen {
    file: File,
    /// Also for a date that cannot be written down.
    exact: (u64, Option<SystemTime>),
    pub state: Option<State>,
}

impl Seen {
    pub fn new(path: &Path) -> Result<Self> {
        let open = || {
            let file = crate::payload::open_file(path)?;
            let about = file.metadata()?;
            Ok::<_, io::Error>(Self {
                file,
                exact: exact(&about),
                state: state_of(&about),
            })
        };
        open().with_context(|| format!("could not read {}", path.display()))
    }

    /// Whether this file still has that name.
    pub fn is_at(&self, path: &Path) -> bool {
        let same = || {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let place = |about: fs::Metadata| (about.dev(), about.ino());
                Ok::<_, io::Error>(place(self.file.metadata()?) == place(fs::metadata(path)?))
            }
            #[cfg(not(unix))]
            {
                use same_file::Handle;
                let own = Handle::from_file(self.file.try_clone()?)?;
                Ok::<_, io::Error>(own == Handle::from_path(path)?)
            }
        };
        same().unwrap_or(false)
    }

    /// Fails when another file has that name now.
    pub fn ensure_at(&self, path: &Path) -> Result<()> {
        ensure!(self.is_at(path), changed(path));
        Ok(())
    }

    /// How the video was all the time since `new`. Fails when it changed: then
    /// it is not known what was read.
    pub fn unchanged(&self, path: &Path) -> Result<Option<State>> {
        self.ensure_at(path)?;
        // Not when the rights or other properties changed: a backup or a player
        // may do that with a good video.
        ensure!(
            fs::metadata(path).is_ok_and(|now| exact(&now) == self.exact),
            changed(path)
        );
        Ok(self.state)
    }
}

fn changed(path: &Path) -> String {
    format!(
        "{} changed while it was read back, so it is not certain that it is right; keep the file, and check the video with the verify command",
        path.display()
    )
}

/// Puts a new file in the place of an old one. A virus scanner on Windows can
/// have the old one open for a moment, which makes this fail.
fn replace(mut file: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    for _ in 0..20 {
        match file.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) if error.error.kind() == io::ErrorKind::PermissionDenied => {
                file = error.file;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(error) => return Err(error.into()),
        }
    }
    file.persist(path)?;
    Ok(())
}

/// An earlier job that can go on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unfinished {
    /// Every job that starts from the beginning has another number.
    pub set: u128,
    pub split: Split,
    /// How many parts are ready.
    pub done: usize,
    /// Which of those are gone, from 0.
    pub gone: BTreeSet<u32>,
    pub count: u64,
}

/// An earlier job for this file. Without `input` it is about several files.
pub fn unfinished(input: Option<&Path>, output: &Path) -> Option<Unfinished> {
    let saved = Saved::load(&resume_path(output)).ok()??;
    // The job itself looks into folders, because that can take a while.
    let same = match input.filter(|input| !input.is_dir()) {
        Some(input) => Source::from(input).state().ok()? == (saved.total, saved.state),
        None => true,
    };
    let split = saved.split.parse().ok().filter(|_| same)?;
    let count = saved.count();
    let gone = |index: &u32| !part_path(output, *index, count as u32).exists();
    Some(Unfinished {
        set: saved.id(),
        split,
        done: saved.done.len(),
        gone: saved.done.keys().copied().filter(gone).collect(),
        count,
    })
}

/// The videos to make for one file.
pub struct Plan<'a> {
    source: Source<'a>,
    saved: Saved,
    output: PathBuf,
    /// Absent when everything fits in one video.
    resume: Option<PathBuf>,
}

impl<'a> Plan<'a> {
    /// Everything in one video.
    fn single(source: Source<'a>, output: &Path) -> Self {
        Self {
            source,
            saved: Saved {
                set: [0; 16],
                split: String::new(),
                each: u64::MAX,
                total: 0,
                state: 0,
                lock: None,
                done: BTreeMap::new(),
            },
            output: output.to_owned(),
            resume: None,
        }
    }

    /// Finds an earlier job for the same videos, or starts a new one. `each`
    /// is the size that `split` stands for.
    pub fn new(
        source: Source<'a>,
        output: &Path,
        split: Option<(Split, u64)>,
        password: Option<&[u8]>,
    ) -> Result<Self> {
        let resume = resume_path(output);
        let Some((split, each)) = split else {
            return Ok(Self::single(source, output));
        };
        let (total, state) = source.state()?;
        if let Some(saved) = Saved::load(&resume)? {
            let again = format!(
                "delete {} and the videos it made to start again",
                resume.display()
            );
            ensure!(
                (saved.total, saved.state) == (total, state),
                "an earlier job was stopped halfway, but {} changed since then; {again}",
                source.path.display()
            );
            ensure!(
                saved.split == split.to_string(),
                "an earlier job was stopped halfway; continue it with --split {}, or {again}",
                saved.split
            );
            let same = match (&saved.lock, password) {
                (None, None) => true,
                (Some((salt, check)), Some(password)) => fingerprint(password, salt)? == *check,
                _ => false,
            };
            ensure!(
                same,
                "an earlier job was stopped halfway, and used another password; use that one, or {again}"
            );
            eprintln!(
                "Continuing an earlier job: {} of {} parts are ready.",
                saved.done.len(),
                saved.count()
            );
            let plan = Self {
                source,
                saved,
                output: output.to_owned(),
                resume: Some(resume),
            };
            for (&index, done) in &plan.saved.done {
                ensure!(
                    index < plan.count() && plan.digest(index)? == done.hash,
                    "an earlier job was stopped halfway, but {} has other contents now; {again}",
                    source.path.display()
                );
            }
            return Ok(plan);
        }
        if total <= each {
            return Ok(Self::single(source, output));
        }
        let lock = password
            .map(|password| -> Result<_> {
                let salt = crypto::random()?;
                Ok((salt, fingerprint(password, &salt)?))
            })
            .transpose()?;
        let plan = Self {
            source,
            saved: Saved {
                set: crypto::random()?,
                split: split.to_string(),
                each,
                total,
                state,
                lock,
                done: BTreeMap::new(),
            },
            output: output.to_owned(),
            resume: Some(resume.clone()),
        };
        let count = plan.saved.count();
        ensure!(
            count <= u64::from(MAX_PARTS),
            "that would be {count} videos; choose larger parts"
        );
        for index in 0..plan.count() {
            crate::check_output(&plan.path(index))?;
        }
        plan.saved.store(&resume)?;
        eprintln!(
            "Splitting {} over {count} videos.",
            size_text(plan.saved.total)
        );
        Ok(plan)
    }

    /// Every job that starts from the beginning has another number.
    pub fn id(&self) -> u128 {
        self.saved.id()
    }

    pub fn count(&self) -> u32 {
        self.saved.count() as u32
    }

    /// The part with this number, and its size.
    pub fn part(&self, index: u32) -> Option<(Part, u64)> {
        self.resume.as_ref()?;
        let Saved {
            set, each, total, ..
        } = self.saved;
        let offset = u64::from(index) * each;
        let part = Part {
            set,
            index,
            count: self.count(),
            offset,
            total,
        };
        Some((part, each.min(total - offset)))
    }

    /// Where the video with this number goes.
    pub fn path(&self, index: u32) -> PathBuf {
        match self.resume {
            Some(_) => part_path(&self.output, index, self.count()),
            None => self.output.clone(),
        }
    }

    /// The file, or the part of it for the video with this number.
    pub fn source(&self, index: u32) -> Source<'a> {
        Source {
            part: self.part(index),
            ..self.source
        }
    }

    fn digest(&self, index: u32) -> Result<[u8; 32]> {
        self.source(index).digest()
    }

    pub fn is_done(&self, index: u32) -> bool {
        self.saved.done.contains_key(&index)
    }

    /// The videos that are ready, but not in their place any more.
    pub fn gone(&self) -> BTreeSet<u32> {
        let done = self.saved.done.keys().copied();
        done.filter(|&index| !self.path(index).exists()).collect()
    }

    /// Whether the video was also read back.
    pub fn is_checked(&self, index: u32) -> bool {
        self.saved.done.get(&index).is_some_and(|done| done.checked)
    }

    /// Whether the file with the name of this video is the one that was made,
    /// and not another one that came there later.
    pub fn is_same(&self, index: u32, now: Option<State>) -> bool {
        let made = self.saved.done.get(&index).and_then(|done| done.video);
        made.is_some() && made == now
    }

    /// The video of this part is not good after all.
    pub fn forget(&mut self, index: u32) -> Result<()> {
        self.saved.done.remove(&index);
        match &self.resume {
            Some(resume) => self.saved.store(resume),
            None => Ok(()),
        }
    }

    /// Remembers that a video is ready, and whether it was read back. `video`
    /// is how it was when it was made or read, because another file can have
    /// its name by now.
    pub fn done(&mut self, index: u32, checked: bool, video: Option<State>) -> Result<()> {
        let Some(resume) = &self.resume else {
            return Ok(());
        };
        let hash = self.digest(index)?;
        ensure!(
            self.source.state()? == (self.saved.total, self.saved.state),
            "{} changed while its videos were made",
            self.source.path.display()
        );
        let done = Done {
            hash,
            checked,
            video,
        };
        self.saved.done.insert(index, done);
        self.saved.store(resume)
    }

    /// Nothing has to be remembered any more.
    pub fn finish(&self) -> Result<()> {
        let Some(resume) = &self.resume else {
            return Ok(());
        };
        fs::remove_file(resume).with_context(|| format!("could not remove {}", resume.display()))
    }
}

/// The start of the name of a restored part that waits for the others. The
/// hash of its contents comes after that.
fn waiting_name(part: &Part) -> String {
    format!(
        ".file2video-{}-{}of{}-",
        hex(&part.set),
        part.index + 1,
        part.count
    )
}

/// The restored part that waits here, and the hash that it should have.
fn waiting(dir: &Path, part: &Part) -> Option<(PathBuf, [u8; 32])> {
    let start = waiting_name(part);
    fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name();
        let hash = unhex(name.to_str()?.strip_prefix(&start)?)?;
        Some((entry.path(), hash))
    })
}

/// Whether an earlier job already restored this part, which has `size` bytes.
/// `join` checks its contents.
pub fn is_waiting(dir: &Path, part: &Part, size: u64) -> bool {
    waiting(dir, part)
        .is_some_and(|(path, _)| fs::metadata(path).is_ok_and(|file| file.len() == size))
}

/// Copies everything to `write`, and returns its hash.
fn copy(path: &Path, mut write: impl FnMut(&[u8]) -> Result<()>) -> Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        crate::worker::check()?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buffer[..count]);
        write(&buffer[..count])?;
    }
}

/// Keeps a restored part until the others are there.
pub fn keep(file: NamedTempFile, dir: &Path, part: &Part) -> Result<()> {
    let hash = copy(file.path(), |_| Ok(()))?;
    // After a power cut, the file must not be there without its contents.
    file.as_file().sync_all()?;
    // One of a wrong size, which is of no use.
    if let Some((old, _)) = waiting(dir, part) {
        let _ = fs::remove_file(old);
    }
    file.persist(dir.join(waiting_name(part) + &hex(&hash)))
        .context("could not keep a restored part")?;
    Ok(())
}

/// The numbers of the parts that are not there yet, counted from one.
pub fn missing(dir: &Path, part: &Part) -> Vec<u32> {
    (0..part.count)
        .filter(|&index| waiting(dir, &Part { index, ..*part }).is_none())
        .map(|index| index + 1)
        .collect()
}

/// Gives the bytes of all parts to `write`, in the right order. The parts stay
/// until `discard`, because something can still go wrong.
pub fn join(dir: &Path, part: &Part, mut write: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let find = |index| {
        waiting(dir, &Part { index, ..*part }).context("a restored part disappeared; try again")
    };
    let mut size = 0;
    for index in 0..part.count {
        size += fs::metadata(find(index)?.0)?.len();
    }
    ensure!(
        size == part.total,
        "the restored parts do not fit together; delete the files {} and try again",
        dir.join(format!(".file2video-{}-*", hex(&part.set)))
            .display()
    );
    for index in 0..part.count {
        let (path, hash) = find(index)?;
        if copy(&path, &mut write)? != hash {
            let _ = fs::remove_file(path);
            bail!(
                "the restored part {} was changed or damaged on the disk, and was removed; restore its video again",
                index + 1
            );
        }
    }
    Ok(())
}

/// Removes the parts, once the file is ready.
pub fn discard(dir: &Path, part: &Part) {
    for index in 0..part.count {
        if let Some((path, _)) = waiting(dir, &Part { index, ..*part })
            && let Err(error) = fs::remove_file(&path)
        {
            eprintln!(
                "Warning: could not remove the restored part {} ({error}). The file is ready, so you can delete it.",
                path.display()
            );
        }
    }
}

/// "1, 2 and 5", but not for hundreds of numbers.
pub fn list(numbers: &[u32]) -> String {
    const MOST: usize = 12;
    let shown: Vec<String> = numbers.iter().take(MOST).map(u32::to_string).collect();
    match shown.split_last() {
        _ if numbers.len() > MOST => {
            format!("{} and {} more", shown.join(", "), numbers.len() - MOST)
        }
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// The videos behind the names that somebody gave: folders stand for the
/// videos in them, and a part for all parts that are next to it.
pub fn videos(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut videos = Vec::new();
    for input in inputs {
        let found = if input.is_dir() {
            let mut found = files_in(input)?;
            found.retain(|path| crate::gui::is_video(path));
            if found.is_empty() {
                bail!("there are no videos in {}", input.display());
            }
            found
        } else {
            siblings(input)?
        };
        for path in found {
            if !videos.contains(&path) {
                videos.push(path);
            }
        }
    }
    Ok(videos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::Site;

    #[test]
    fn an_answer_is_only_about_the_parts_that_were_asked() {
        let temp = tempfile::tempdir().unwrap();
        let (input, output) = (temp.path().join("in"), temp.path().join("out.mp4"));
        fs::write(&input, vec![1; 9000]).unwrap();
        let start = || {
            let split = Some((Split::Size(1024), 1024));
            let mut plan = Plan::new(input.as_path().into(), &output, split, None).unwrap();
            for index in [0, 2, 3, 4, 8] {
                plan.done(index, false, None).unwrap();
            }
            plan
        };
        let plan = start();
        let job = unfinished(Some(&input), &output).unwrap();
        let some = Missing::new(Fate::Moved, &job);
        let text = some.to_string();
        assert!(text.starts_with("moved:1,3-5,9@"), "{text}");
        assert_eq!(text.parse(), Ok(some.clone()));
        assert_eq!(some.fate(&plan, 3), Some(Fate::Moved));
        assert_eq!(some.fate(&plan, 1), None);
        // Another job for the same file, with the same videos gone.
        fs::remove_file(resume_path(&output)).unwrap();
        let other = start();
        assert_eq!(some.fate(&other, 3), None);
        assert_ne!(unfinished(Some(&input), &output), Some(job));
        // Somebody who types it means the job that is there.
        for (text, part, fate) in [
            ("again", 8, Some(Fate::Again)),
            ("moved:1,3-5", 4, Some(Fate::Moved)),
            ("moved:1,3-5", 1, None),
        ] {
            let typed: Missing = text.parse().unwrap();
            assert_eq!(typed.to_string(), text);
            assert_eq!(typed.fate(&other, part), fate);
        }
        for wrong in [
            "",
            "gone",
            "moved:",
            "moved:0",
            "moved:3-1",
            "moved:1,",
            "again:1-99999",
            "moved@00000000000000000000000000000000",
            "moved:1@",
            "moved:1@12",
            "moved:1@+0000000000000000000000000000000",
        ] {
            assert!(wrong.parse::<Missing>().is_err(), "{wrong}");
        }
    }

    fn now(plan: &Plan, index: u32) -> Option<State> {
        video_state(&plan.path(index))
    }

    fn same(plan: &Plan) -> bool {
        plan.is_same(1, now(plan, 1))
    }
    use std::fs::OpenOptions;

    #[test]
    fn every_website_counts_for_the_size() {
        let split = |text: &str| text.parse::<Split>().unwrap();
        let more = Site::Rumble.into();
        assert_eq!(split("youtube").with(more), split("youtube,rumble"));
        assert_eq!(split("rumble").with(more), split("rumble"));
        assert_eq!(split("2GB").with(more), split("2GB"));
    }

    #[test]
    fn sizes_are_read_and_written() {
        for (text, split, again) in [
            ("youtube", Split::Sites(Site::YouTube.into()), "youtube"),
            (" Rumble", Split::Sites(Site::Rumble.into()), "rumble"),
            (
                "rumble, youtube",
                Split::Sites([Site::YouTube, Site::Rumble].into_iter().collect()),
                "youtube,rumble",
            ),
            ("2GB", Split::Size(2 << 30), "2GB"),
            ("1500 mb", Split::Size(1500 << 20), "1500MB"),
            ("4g", Split::Size(4 << 30), "4GB"),
            ("5000", Split::Size(5000), "5000"),
        ] {
            assert_eq!(text.parse(), Ok(split));
            assert_eq!(split.to_string(), again);
            assert_eq!(again.parse(), Ok(split));
        }
        for wrong in [
            "",
            "GB",
            "0",
            "1000",
            "2.5GB",
            "-1GB",
            "3TB",
            "99999999999GB",
        ] {
            assert!(wrong.parse::<Split>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_parts_of_a_video_belong_together() -> Result<()> {
        let output = Path::new("a/my.video.mp4");
        let path = part_path(output, 1, 12);
        assert_eq!(path, Path::new("a/my.video.part02of12.mp4"));
        let own = family(&path);
        assert!(own.is_some());
        assert_eq!(family(&part_path(output, 11, 12)), own);
        for other in [
            "my.video.part02of13.mp4",
            "your.video.part02of12.mp4",
            "my.video.mp4",
            "my.partyof2.mp4",
            "my.part1of.mp4",
        ] {
            assert_ne!(family(Path::new(other)), own, "{other}");
        }
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let names = [
            "b.part1of2.mp4",
            "b.part2of2.mp4",
            "b.mp4",
            "c.part1of2.mp4",
        ];
        for name in names {
            fs::write(dir.join(name), "")?;
        }
        let both = vec![dir.join(names[0]), dir.join(names[1])];
        assert_eq!(videos(&[dir.join(names[1])])?, both);
        assert_eq!(videos(&both)?, both);
        assert_eq!(videos(&[dir.to_owned()])?.len(), 4);
        assert_eq!(free_output(&dir.join("c.mp4")), dir.join("c (2).mp4"));
        assert_eq!(free_output(&dir.join("d.mp4")), dir.join("d.mp4"));
        fs::write(resume_path(&dir.join("c.mp4")), "")?;
        assert_eq!(free_output(&dir.join("c.mp4")), dir.join("c.mp4"));
        assert_eq!(videos(&[dir.join(names[2])])?, [dir.join(names[2])]);
        Ok(())
    }

    #[test]
    fn a_folder_that_changes_between_two_videos_is_noticed() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("album");
        fs::create_dir(&folder)?;
        fs::write(folder.join("a"), [7; 2500])?;
        let output = temp.path().join("out.mp4");
        let package = crate::package::from(std::slice::from_ref(&folder), &output)?;
        let source = Source {
            package: package.as_ref(),
            ..folder.as_path().into()
        };
        let split = Some((Split::Size(1024), 1024));
        let mut plan = Plan::new(source, &output, split, None)?;
        plan.done(0, true, now(&plan, 0))?;
        // A video that turned out to be wrong is made again.
        plan.forget(0)?;
        assert!(!Plan::new(source, &output, split, None)?.is_done(0));
        plan.done(0, true, now(&plan, 0))?;
        let file = OpenOptions::new().write(true).open(folder.join("a"))?;
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)?;
        let error = plan.done(1, true, now(&plan, 1)).unwrap_err();
        assert!(error.to_string().contains("changed while"), "{error:#}");
        Ok(())
    }

    #[test]
    fn a_video_that_changes_while_it_is_read_is_noticed() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let video = temp.path().join("v.mp4");
        fs::write(&video, "video")?;
        let seen = Seen::new(&video)?;
        assert_eq!(seen.unchanged(&video)?, video_state(&video));
        assert!(seen.state.is_some_and(|state| state.0 == 5));
        // Another file with the same name, size and date.
        let other = temp.path().join("other");
        fs::write(&other, "wrong")?;
        let file = OpenOptions::new().write(true).open(&other)?;
        file.set_modified(fs::metadata(&video)?.modified()?)?;
        drop(file);
        let away = temp.path().join("away");
        fs::rename(&video, &away)?;
        assert!(seen.unchanged(&video).is_err());
        fs::rename(&other, &video)?;
        assert_eq!(video_state(&video), seen.state);
        assert!(!seen.is_at(&video) && seen.is_at(&away));
        let error = seen.unchanged(&video).unwrap_err();
        assert!(error.to_string().contains("changed while"), "{error:#}");
        // The same file with other contents.
        let seen = Seen::new(&video)?;
        fs::write(&video, "longer")?;
        assert!(seen.is_at(&video) && seen.unchanged(&video).is_err());
        // Also when both dates are too old to write down.
        let ancient = |seconds| UNIX_EPOCH - std::time::Duration::from_secs(seconds);
        let file = OpenOptions::new().write(true).open(&video)?;
        file.set_modified(ancient(9))?;
        let seen = Seen::new(&video)?;
        assert_eq!(seen.unchanged(&video)?, None);
        file.set_len(2)?;
        file.set_modified(ancient(9))?;
        assert!(seen.unchanged(&video).is_err());
        assert!(Seen::new(temp.path()).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_with_the_name_of_a_video_does_not_block() {
        use std::os::unix::ffi::OsStrExt;
        let temp = tempfile::tempdir().unwrap();
        let pipe = temp.path().join("v.mp4");
        let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: the name is a valid string that lives long enough.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(Seen::new(&pipe).is_err());
    }

    #[test]
    fn an_interrupted_job_continues() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let input = temp.path().join("input");
        let output = temp.path().join("out.mp4");
        fs::write(&input, [7; 2500])?;
        let start = |size, password| {
            Plan::new(
                input.as_path().into(),
                &output,
                Some((Split::Size(size), size)),
                password,
            )
        };
        let mut plan = start(1024, None)?;
        assert_eq!(plan.count(), 3);
        let parts: Vec<_> = (0..3).map(|index| plan.part(index).unwrap()).collect();
        assert_eq!(parts[2].0.offset, 2048);
        assert_eq!(parts.iter().map(|part| part.1).sum::<u64>(), 2500);
        plan.done(1, true, now(&plan, 1))?;
        let split = Split::Size(1024);
        let earlier = Unfinished {
            set: plan.id(),
            split,
            done: 1,
            gone: BTreeSet::from([1]),
            count: 3,
        };
        assert_eq!(unfinished(Some(&input), &output), Some(earlier));
        // Another file with the name of the video.
        let video = plan.path(1);
        assert!(!same(&plan));
        fs::write(&video, "video")?;
        plan.done(1, true, now(&plan, 1))?;
        assert!(same(&start(1024, None)?));
        fs::write(&video, "other video")?;
        assert!(!same(&start(1024, None)?));
        // It came just after the video was ready.
        let made = now(&plan, 1);
        fs::write(&video, "yet another video")?;
        plan.done(1, true, made)?;
        assert!(!same(&start(1024, None)?));
        // A date before 1970 says nothing.
        let ancient = std::time::UNIX_EPOCH - std::time::Duration::from_secs(5);
        let file = OpenOptions::new().write(true).open(&video)?;
        file.set_modified(ancient)?;
        plan.done(1, true, now(&plan, 1))?;
        assert!(!same(&plan));
        file.set_modified(std::time::SystemTime::now())?;
        drop(file);
        plan.done(1, true, now(&plan, 1))?;
        assert!(same(&plan));
        // Earlier versions did not know.
        let text = fs::read_to_string(resume_path(&output))?;
        let (known, _) = text.split_once("checked").unwrap();
        fs::write(resume_path(&output), format!("{known}checked\n"))?;
        let earlier = start(1024, None)?;
        assert!(earlier.is_done(1) && earlier.is_checked(1) && !same(&earlier));
        fs::remove_file(&video)?;
        // Half a line, from a computer that stopped.
        let resume = resume_path(&output);
        let mut file = OpenOptions::new().append(true).open(&resume)?;
        file.write_all(b"done")?;
        drop(file);
        let mut again = start(1024, None)?;
        assert!(again.is_done(1) && again.is_checked(1) && !again.is_done(0));
        assert_eq!(again.part(0), plan.part(0));
        // What comes after that line must not become a part of it.
        again.done(0, false, now(&again, 0))?;
        let again = start(1024, None)?;
        assert!(again.is_done(0) && !again.is_checked(0));
        // Another file with the same size and date.
        let date = fs::metadata(&input)?.modified()?;
        let change = |byte: u8| -> Result<()> {
            let mut data = [7; 2500];
            data[1500] = byte;
            fs::write(&input, data)?;
            let file = OpenOptions::new().write(true).open(&input)?;
            Ok(file.set_modified(date)?)
        };
        change(8)?;
        let error = start(1024, None).err().unwrap();
        assert!(error.to_string().contains("other contents"), "{error:#}");
        change(7)?;
        assert!(start(1024, None).is_ok());
        assert!(start(2048, None).is_err());
        assert!(start(1024, Some(b"secret")).is_err());
        fs::write(&input, [7; 2501])?;
        assert!(start(1024, None).is_err());
        assert_eq!(unfinished(Some(&input), &output), None);
        assert!(plan.done(0, false, now(&plan, 0)).is_err());
        change(7)?;
        let mut plan = start(1024, None)?;
        plan.done(2, false, now(&plan, 2))?;
        // Something can still go wrong after the last video.
        assert!(resume.exists());
        plan.finish()?;
        assert!(!resume.exists());
        // One video needs no numbers.
        let plan = start(1 << 20, None)?;
        assert_eq!((plan.count(), plan.path(0)), (1, output.clone()));
        assert!(plan.part(0).is_none() && !resume.exists());
        // An existing video is never replaced.
        fs::write(part_path(&output, 2, 3), "")?;
        assert!(start(1024, None).is_err());
        Ok(())
    }

    #[test]
    fn a_file_that_is_open_for_a_moment_can_be_replaced() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("file");
        fs::write(&path, "old")?;
        let open = File::open(&path)?;
        let scanner = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            drop(open);
        });
        let mut file = crate::temporary(temp.path())?;
        file.write_all(b"new")?;
        replace(file, &path)?;
        assert_eq!(fs::read(&path)?, b"new");
        scanner.join().unwrap();
        Ok(())
    }

    #[test]
    fn the_password_of_a_job_is_recognised() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let input = temp.path().join("input");
        let output = temp.path().join("out.mp4");
        fs::write(&input, [7; 2500])?;
        let start = |password: &'static [u8]| {
            let split = Some((Split::Size(1024), 1024));
            Plan::new(input.as_path().into(), &output, split, Some(password))
        };
        start(b"secret")?;
        assert!(start(b"secret").is_ok());
        assert!(start(b"Secret").is_err());
        assert!(!fs::read_to_string(resume_path(&output))?.contains("secret"));
        Ok(())
    }

    #[test]
    fn parts_are_joined_in_the_right_order() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let part = |index: u32| Part {
            set: [3; 16],
            index,
            count: 3,
            offset: 2 * u64::from(index),
            total: 5,
        };
        for (index, text) in [(2, "e"), (0, "ab"), (1, "cd")] {
            assert!(missing(dir, &part(0)).contains(&(index + 1)));
            let mut file = crate::temporary(dir)?;
            file.write_all(text.as_bytes())?;
            keep(file, dir, &part(index))?;
            assert!(is_waiting(dir, &part(index), text.len() as u64));
            assert!(!is_waiting(dir, &part(index), 9));
        }
        assert!(missing(dir, &part(0)).is_empty());
        let whole = || -> Result<Vec<u8>> {
            let mut whole = Vec::new();
            join(dir, &part(1), |data| {
                whole.extend_from_slice(data);
                Ok(())
            })?;
            Ok(whole)
        };
        assert_eq!(whole()?, b"abcde");
        assert_eq!(whole()?, b"abcde");
        // Changed bytes are never used.
        let (path, _) = waiting(dir, &part(1)).unwrap();
        fs::write(path, "cx")?;
        assert!(whole().unwrap_err().to_string().contains("part 2"));
        assert_eq!(missing(dir, &part(0)), [2]);
        discard(dir, &part(0));
        assert_eq!(missing(dir, &part(0)), [1, 2, 3]);
        assert_eq!(list(&[1, 2, 3]), "1, 2 and 3");
        assert_eq!(list(&[7]), "7");
        Ok(())
    }
}
