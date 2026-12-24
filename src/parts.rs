//! One file in several videos, and jobs that continue after an interruption.
//!
//! Every part is a normal video that says which part it is. A video that has
//! its final name is complete, so a job that is stopped only loses the part it
//! was busy with. A small file next to the videos remembers which parts are
//! ready. Restored parts wait as hidden files until all of them are there.

use crate::crypto::{self, Kdf};
use crate::format::{MAX_PARTS, Part};
use crate::payload::file_size;
use crate::video::size_text;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt::{self, Display, Formatter};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::UNIX_EPOCH;
use tempfile::NamedTempFile;

/// How much of the file goes into every video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    /// As much as YouTube accepts in one video.
    YouTube,
    Size(u64),
}

const UNITS: [(&str, u64); 3] = [("GB", 1 << 30), ("MB", 1 << 20), ("KB", 1 << 10)];

impl FromStr for Split {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        let text = text.trim().to_ascii_uppercase();
        if text == "YOUTUBE" {
            return Ok(Self::YouTube);
        }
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
            .ok_or_else(|| "give a size such as 500MB or 4GB (at least 1KB), or youtube".to_owned())
    }
}

impl Display for Split {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let Self::Size(size) = self else {
            return f.write_str("youtube");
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
    /// When the file was changed, in nanoseconds since 1970.
    modified: u128,
    /// Recognises the password, without saying what it is.
    lock: Option<([u8; 16], [u8; 32])>,
    done: BTreeSet<u32>,
}

const TITLE: &str = "file2video resume 1";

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

/// The size of a file, and when it was changed.
fn state(input: &Path) -> Result<(u64, u128)> {
    let size = file_size(input)?;
    let modified = fs::metadata(input)?
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    Ok((size, modified.map_or(0, |age| age.as_nanos())))
}

fn fingerprint(password: &[u8], salt: &[u8; 16]) -> Result<[u8; 32]> {
    let key = Kdf::ARGON2.derive(password, salt)?;
    let mut hash = Sha256::new();
    hash.update(b"file2video resume");
    hash.update(*key);
    Ok(hash.finalize().into())
}

impl Saved {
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
            modified: field("modified")?.parse().ok()?,
            lock: match field("password")? {
                "none" => None,
                lock => {
                    let (salt, check) = lock.split_once(' ')?;
                    Some((unhex(salt)?, unhex(check)?))
                }
            },
            done: BTreeSet::new(),
        };
        let done = lines
            .map(|line| line.strip_prefix("done ")?.parse().ok())
            .collect::<Option<_>>()?;
        Some(Self { done, ..saved })
    }

    fn text(&self) -> String {
        let lock = match &self.lock {
            Some((salt, check)) => format!("{} {}", hex(salt), hex(check)),
            None => "none".to_owned(),
        };
        let mut text = format!(
            "{TITLE}\nset {}\nsplit {}\neach {}\ntotal {}\nmodified {}\npassword {lock}\n",
            hex(&self.set),
            self.split,
            self.each,
            self.total,
            self.modified,
        );
        for index in &self.done {
            text.push_str(&format!("done {index}\n"));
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

    fn count(&self) -> u64 {
        self.total.div_ceil(self.each).max(1)
    }
}

/// An earlier job for this file that can go on: how it was split, how many
/// parts are ready, and how many there are.
pub fn unfinished(input: &Path, output: &Path) -> Option<(Split, usize, u64)> {
    let saved = Saved::load(&resume_path(output)).ok()??;
    let same = state(input).ok()? == (saved.total, saved.modified);
    let split = saved.split.parse().ok().filter(|_| same)?;
    Some((split, saved.done.len(), saved.count()))
}

/// The videos to make for one file.
pub struct Plan {
    saved: Saved,
    output: PathBuf,
    /// Absent when everything fits in one video.
    resume: Option<PathBuf>,
}

impl Plan {
    /// Everything in one video.
    fn single(output: &Path) -> Self {
        Self {
            saved: Saved {
                set: [0; 16],
                split: String::new(),
                each: u64::MAX,
                total: 0,
                modified: 0,
                lock: None,
                done: BTreeSet::new(),
            },
            output: output.to_owned(),
            resume: None,
        }
    }

    /// Finds an earlier job for the same videos, or starts a new one. `each`
    /// is the size that `split` stands for.
    pub fn new(
        input: &Path,
        output: &Path,
        split: Option<(Split, u64)>,
        password: Option<&[u8]>,
    ) -> Result<Self> {
        let resume = resume_path(output);
        let Some((split, each)) = split else {
            return Ok(Self::single(output));
        };
        let (total, modified) = state(input)?;
        if let Some(saved) = Saved::load(&resume)? {
            let again = format!(
                "delete {} and the videos it made to start again",
                resume.display()
            );
            ensure!(
                (saved.total, saved.modified) == (total, modified),
                "an earlier job was stopped halfway, but {} changed since then; {again}",
                input.display()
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
            return Ok(Self {
                saved,
                output: output.to_owned(),
                resume: Some(resume),
            });
        }
        if total <= each {
            return Ok(Self::single(output));
        }
        let lock = password
            .map(|password| -> Result<_> {
                let salt = crypto::random()?;
                Ok((salt, fingerprint(password, &salt)?))
            })
            .transpose()?;
        let plan = Self {
            saved: Saved {
                set: crypto::random()?,
                split: split.to_string(),
                each,
                total,
                modified,
                lock,
                done: BTreeSet::new(),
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
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&resume)
            .and_then(|mut file| file.write_all(plan.saved.text().as_bytes()))
            .with_context(|| format!("could not write {}", resume.display()))?;
        eprintln!(
            "Splitting {} over {count} videos.",
            size_text(plan.saved.total)
        );
        Ok(plan)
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

    pub fn is_done(&self, index: u32) -> bool {
        self.saved.done.contains(&index)
    }

    /// Remembers that a video is ready.
    pub fn done(&mut self, index: u32) -> Result<()> {
        self.saved.done.insert(index);
        let Some(resume) = &self.resume else {
            return Ok(());
        };
        if self.saved.done.len() as u64 == self.saved.count() {
            return fs::remove_file(resume)
                .with_context(|| format!("could not remove {}", resume.display()));
        }
        OpenOptions::new()
            .append(true)
            .open(resume)
            .and_then(|mut file| file.write_all(format!("done {index}\n").as_bytes()))
            .with_context(|| format!("could not write {}", resume.display()))
    }
}

/// Where a restored part waits for the others.
fn waiting_path(dir: &Path, part: &Part) -> PathBuf {
    dir.join(format!(
        ".file2video-{}-{}of{}",
        hex(&part.set),
        part.index + 1,
        part.count
    ))
}

/// Whether an earlier job already restored this part, which has `size` bytes.
pub fn is_waiting(dir: &Path, part: &Part, size: u64) -> bool {
    fs::metadata(waiting_path(dir, part)).is_ok_and(|file| file.len() == size)
}

/// Keeps a restored part until the others are there.
pub fn keep(file: NamedTempFile, dir: &Path, part: &Part) -> Result<()> {
    // After a power cut, the file must not be there without its contents.
    file.as_file().sync_all()?;
    file.persist(waiting_path(dir, part))
        .context("could not keep a restored part")?;
    Ok(())
}

/// The numbers of the parts that are not there yet, counted from one.
pub fn missing(dir: &Path, part: &Part) -> Vec<u32> {
    (0..part.count)
        .filter(|&index| !waiting_path(dir, &Part { index, ..*part }).exists())
        .map(|index| index + 1)
        .collect()
}

/// Puts the parts behind each other. A part disappears when it was copied, so
/// that a large file does not need twice its size on the disk.
pub fn join(dir: &Path, part: &Part) -> Result<NamedTempFile> {
    let path = |index| waiting_path(dir, &Part { index, ..*part });
    let mut size = 0;
    for index in 0..part.count {
        size += fs::metadata(path(index))?.len();
    }
    ensure!(
        size == part.total,
        "the restored parts do not fit together; delete the files {} and try again",
        dir.join(format!(".file2video-{}-*", hex(&part.set)))
            .display()
    );
    let mut whole = crate::temporary(dir)?;
    for index in 0..part.count {
        crate::worker::check()?;
        let path = path(index);
        io::copy(&mut File::open(&path)?, &mut whole)
            .context("could not write the file (check free disk space)")?;
        fs::remove_file(path)?;
    }
    Ok(whole)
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

    #[test]
    fn sizes_are_read_and_written() {
        for (text, split, again) in [
            ("youtube", Split::YouTube, "youtube"),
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
    fn an_interrupted_job_continues() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let input = temp.path().join("input");
        let output = temp.path().join("out.mp4");
        fs::write(&input, [7; 2500])?;
        let start =
            |size, password| Plan::new(&input, &output, Some((Split::Size(size), size)), password);
        let mut plan = start(1024, None)?;
        assert_eq!(plan.count(), 3);
        let parts: Vec<_> = (0..3).map(|index| plan.part(index).unwrap()).collect();
        assert_eq!(parts[2].0.offset, 2048);
        assert_eq!(parts.iter().map(|part| part.1).sum::<u64>(), 2500);
        plan.done(1)?;
        let split = Split::Size(1024);
        assert_eq!(unfinished(&input, &output), Some((split, 1, 3)));
        // Half a line, from a computer that stopped.
        let resume = resume_path(&output);
        let mut file = OpenOptions::new().append(true).open(&resume)?;
        file.write_all(b"done")?;
        let again = start(1024, None)?;
        assert!(again.is_done(1) && !again.is_done(0));
        assert_eq!(again.part(0), plan.part(0));
        assert!(start(2048, None).is_err());
        assert!(start(1024, Some(b"secret")).is_err());
        fs::write(&input, [7; 2501])?;
        assert!(start(1024, None).is_err());
        assert_eq!(unfinished(&input, &output), None);
        plan.done(0)?;
        plan.done(2)?;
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
    fn the_password_of_a_job_is_recognised() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let input = temp.path().join("input");
        let output = temp.path().join("out.mp4");
        fs::write(&input, [7; 2500])?;
        let start = |password: &'static [u8]| {
            let split = Some((Split::Size(1024), 1024));
            Plan::new(&input, &output, split, Some(password))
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
        let whole = join(dir, &part(1))?;
        assert_eq!(fs::read(whole.path())?, b"abcde");
        assert_eq!(missing(dir, &part(0)), [1, 2, 3]);
        assert_eq!(list(&[1, 2, 3]), "1, 2 and 3");
        assert_eq!(list(&[7]), "7");
        Ok(())
    }
}
