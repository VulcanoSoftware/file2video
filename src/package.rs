//! Folders and several files in one video.
//!
//! A package is a list of names and sizes, with the contents of all files
//! behind it. It never exists as a file: the reader makes it while the video
//! is written, and `Unpacker` writes the files while the video is read.

use crate::look;
use crate::photos;
use crate::video::size_text;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 8] = b"F2VPACK1";
/// The magic, the number of files, and the length of the whole list.
const HEAD: usize = 20;
/// Whether a file is a program, and when it changed.
const EXTRA: usize = 9;
const MOST_FILES: usize = 1_000_000;
const LONGEST_PATH: usize = 8192;
/// The message when somebody asks for a file that does not exist.
pub const NOT_THERE: &str = "there is no file or folder";
/// The start of the names of temporary files.
const OWN: &str = ".file2video-";

/// A file or a folder in a package.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// With `/` between the folders.
    pub path: String,
    pub size: u64,
    pub folder: bool,
    program: bool,
    /// Seconds since 1970.
    modified: i64,
}

/// The files that go into a video together.
pub struct Package {
    /// The name of the folder that comes back.
    pub name: String,
    pub items: Vec<Item>,
    /// Where the files are now.
    sources: Vec<PathBuf>,
    list: Vec<u8>,
    /// Where the contents of every file start.
    starts: Vec<u64>,
    pub size: u64,
}

/// Files and folders with their names in a package.
pub struct Files(Vec<(Item, PathBuf)>);

impl Files {
    /// Several files and folders with everything in them. `output` is the
    /// video, which cannot be one of them.
    pub fn collect(inputs: &[PathBuf], output: &Path) -> Result<Self> {
        let mut found = Vec::new();
        let mut skipped = 0;
        for input in inputs {
            let whole = fs::canonicalize(input)
                .with_context(|| format!("could not read {}", input.display()))?;
            let name = text(whole.file_name().unwrap_or("files".as_ref()))?;
            add(input, name.to_owned(), &mut found, &mut skipped)?;
        }
        outside(inputs, &place_of(output))?;
        warn_about(skipped);
        ensure!(!found.is_empty(), "there is nothing to add");
        Ok(Self(found))
    }

    /// Whether these names are still free next to `items`.
    pub fn fit(&self, items: &[Item]) -> Result<()> {
        let old: BTreeSet<_> = items.iter().map(|item| top(&item.path)).collect();
        match self
            .0
            .iter()
            .find(|(item, _)| old.contains(top(&item.path)))
        {
            Some((item, _)) => bail!(
                "there is already something with the name {} in this video; give the new one another name",
                top(&item.path)
            ),
            None => Ok(()),
        }
    }
}

/// The first folder or the file of a path.
fn top(path: &str) -> &str {
    path.split('/').next().unwrap_or(path)
}

/// A video cannot contain itself.
fn outside(inputs: &[PathBuf], output: &Path) -> Result<()> {
    for input in inputs.iter().filter(|input| input.is_dir()) {
        ensure!(
            !fs::canonicalize(input).is_ok_and(|folder| output.starts_with(folder)),
            "the video cannot go inside {}, because everything in there goes into the video",
            input.display()
        );
    }
    Ok(())
}

fn warn_about(skipped: u64) {
    if skipped > 0 {
        eprintln!(
            "Warning: {skipped} links and special files are left out; only files and folders go into the video."
        );
    }
}

impl Package {
    /// A package that was restored to `folder`, with more files. `items` is
    /// what was in it.
    pub fn extend(name: String, folder: &Path, items: &[Item], more: Files) -> Result<Self> {
        let mut found = Vec::new();
        walk(folder, "", &mut found, &mut 0)?;
        found.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        let mut old: Vec<_> = items.iter().collect();
        old.sort_by(|a, b| a.path.cmp(&b.path));
        let same = found.len() == old.len()
            && found.iter().zip(&old).all(|((new, _), old)| {
                (&new.path, new.size, new.folder) == (&old.path, old.size, old.folder)
            });
        // Such a file would lose its name.
        ensure!(
            same,
            "some names in this video cannot exist on this computer, so nothing can be added here; use the kind of computer that made the video"
        );
        // Not every system keeps everything about a file.
        for ((new, _), old) in found.iter_mut().zip(old) {
            new.clone_from(old);
        }
        found.extend(more.0);
        Self::new(name, found)
    }

    /// The only file of a video, with the name that it had, and more files.
    pub fn pair(name: String, file: &Path, called: String, more: Files) -> Result<Self> {
        let mut found = Vec::new();
        add(file, called, &mut found, &mut 0)?;
        more.fit(&[found[0].0.clone()])?;
        found.extend(more.0);
        Self::new(name, found)
    }

    /// Everything in a folder, or several files and folders together.
    /// `output` is the video, which gives several files their name.
    pub fn collect(inputs: &[PathBuf], output: &Path) -> Result<Self> {
        let output = place_of(output);
        let mut found = Vec::new();
        let mut skipped = 0;
        let name = if let [folder] = inputs {
            let whole = fs::canonicalize(folder)
                .with_context(|| format!("could not read the folder {}", folder.display()))?;
            walk(folder, "", &mut found, &mut skipped)?;
            text(whole.file_name().unwrap_or("files".as_ref()))?.to_owned()
        } else {
            for input in inputs {
                let whole = fs::canonicalize(input)
                    .with_context(|| format!("could not read {}", input.display()))?;
                let name = text(whole.file_name().unwrap_or("files".as_ref()))?;
                add(input, name.to_owned(), &mut found, &mut skipped)?;
            }
            text(output.file_stem().unwrap_or("files".as_ref()))?.to_owned()
        };
        outside(inputs, &output)?;
        warn_about(skipped);
        Self::new(name, found)
    }

    fn new(name: String, mut found: Vec<(Item, PathBuf)>) -> Result<Self> {
        found.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        for pair in found.windows(2) {
            ensure!(
                pair[0].0.path != pair[1].0.path,
                "there are two files with the name {}; put them in different folders",
                pair[0].0.path
            );
        }
        ensure!(
            found.len() <= MOST_FILES,
            "these are {} files, and at most {MOST_FILES} fit in a package",
            found.len()
        );
        let (items, sources): (Vec<_>, Vec<_>) = found.into_iter().unzip();
        let list = write_list(&items);
        let mut size = list.len() as u64;
        let mut starts = Vec::with_capacity(items.len());
        for item in &items {
            starts.push(size);
            size = size
                .checked_add(item.size)
                .context("the files are too large")?;
        }
        Ok(Self {
            name,
            items,
            sources,
            list,
            starts,
            size,
        })
    }

    /// Changes when any file is added, removed or changed, also after the
    /// list was made.
    pub fn state(&self) -> Result<u128> {
        let mut hash = Sha256::new_with_prefix(&self.list);
        for (item, source) in self.items.iter().zip(&self.sources) {
            if item.folder {
                continue;
            }
            let about = fs::metadata(source)
                .with_context(|| format!("could not read {}", source.display()))?;
            let modified = about.modified().ok();
            let age = modified.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
            hash.update(about.len().to_be_bytes());
            hash.update(age.map_or(0, |age| age.as_nanos()).to_be_bytes());
        }
        let hash = hash.finalize();
        Ok(u128::from_be_bytes(hash[..16].try_into().unwrap()))
    }

    /// The part of the list that says nothing about the contents.
    pub fn extras(&self) -> Range<u64> {
        let end = self.list.len();
        (end - EXTRA * self.items.len()) as u64..end as u64
    }

    /// Where the photos are that are whole within `range`, from its start.
    pub fn photos(&self, range: Range<u64>) -> Vec<Range<u64>> {
        let files = self.items.iter().zip(&self.starts);
        files
            .filter(|(item, start)| {
                photos::is_photo(&item.path, item.size)
                    && **start >= range.start
                    && **start + item.size <= range.end
            })
            .map(|(item, start)| start - range.start..start - range.start + item.size)
            .collect()
    }

    /// "12 files" or "one file".
    pub fn count_text(&self) -> String {
        count_text(&self.items)
    }
}

/// The folders where the files come from do not change `path`.
fn place_of(path: &Path) -> PathBuf {
    let folder = fs::canonicalize(crate::parent(path));
    match (folder, path.file_name()) {
        (Ok(folder), Some(name)) => folder.join(name),
        _ => path.to_owned(),
    }
}

pub fn count_text(items: &[Item]) -> String {
    match items.iter().filter(|item| !item.folder).count() {
        1 => "one file".to_owned(),
        count => format!("{count} files"),
    }
}

fn text(name: &std::ffi::OsStr) -> Result<&str> {
    name.to_str()
        .with_context(|| format!("the name {} is not valid UTF-8", name.display()))
}

fn walk(
    folder: &Path,
    before: &str,
    found: &mut Vec<(Item, PathBuf)>,
    skipped: &mut u64,
) -> Result<()> {
    crate::worker::check()?;
    for entry in fs::read_dir(folder)
        .with_context(|| format!("could not read the folder {}", folder.display()))?
    {
        let entry = entry?;
        let name = entry.file_name();
        let name = text(&name)?;
        if !name.starts_with(OWN) {
            add(&entry.path(), format!("{before}{name}"), found, skipped)?;
        }
    }
    Ok(())
}

fn add(
    source: &Path,
    path: String,
    found: &mut Vec<(Item, PathBuf)>,
    skipped: &mut u64,
) -> Result<()> {
    let about = fs::symlink_metadata(source)
        .with_context(|| format!("could not read {}", source.display()))?;
    // Links could lead anywhere, also around in circles.
    if !about.is_file() && !about.is_dir() {
        *skipped += 1;
        return Ok(());
    }
    ensure!(
        !path.contains('\\') && path.len() <= LONGEST_PATH,
        "{} has a name that does not fit in a package",
        source.display()
    );
    let folder = about.is_dir();
    let modified = about.modified().map_or(0, |time| {
        time.duration_since(UNIX_EPOCH).map_or_else(
            |before| -(before.duration().as_secs() as i64),
            |after| after.as_secs() as i64,
        )
    });
    let item = Item {
        size: if folder { 0 } else { about.len() },
        folder,
        program: !folder && is_program(&about),
        modified,
        path,
    };
    let inside = format!("{}/", item.path);
    found.push((item, source.to_owned()));
    if folder {
        walk(source, &inside, found, skipped)?;
    }
    Ok(())
}

#[cfg(unix)]
fn is_program(about: &fs::Metadata) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o100 != 0
}

#[cfg(not(unix))]
fn is_program(_: &fs::Metadata) -> bool {
    false
}

fn write_list(items: &[Item]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&(items.len() as u32).to_be_bytes());
    out.extend_from_slice(&[0; 8]);
    for item in items {
        out.push(u8::from(item.folder));
        out.extend_from_slice(&(item.path.len() as u16).to_be_bytes());
        out.extend_from_slice(item.path.as_bytes());
        out.extend_from_slice(&item.size.to_be_bytes());
    }
    for item in items {
        out.push(u8::from(item.program));
        out.extend_from_slice(&item.modified.to_be_bytes());
    }
    let length = (out.len() as u64).to_be_bytes();
    out[HEAD - 8..HEAD].copy_from_slice(&length);
    out
}

/// The length of the list, once its start is there.
fn list_length(data: &[u8]) -> Result<Option<usize>> {
    let Some(head) = data.get(..HEAD) else {
        return Ok(None);
    };
    ensure!(&head[..8] == MAGIC, "the list of files is damaged");
    let length = u64::from_be_bytes(head[HEAD - 8..].try_into().unwrap());
    let most = MOST_FILES * (LONGEST_PATH + 11 + EXTRA) + HEAD;
    ensure!(length <= most as u64, "the list of files is damaged");
    Ok(Some(length as usize))
}

fn read_list(list: &[u8]) -> Option<Vec<Item>> {
    let count = u32::from_be_bytes(list.get(8..12)?.try_into().ok()?) as usize;
    let extras = list.len().checked_sub(count.checked_mul(EXTRA)?)?;
    let (mut names, extras) = list
        .get(HEAD..)?
        .split_at_checked(extras.checked_sub(HEAD)?)?;
    let mut take = |length: usize| {
        let (taken, rest) = names.split_at_checked(length)?;
        names = rest;
        Some(taken)
    };
    let mut items = Vec::new();
    for extra in extras.as_chunks::<EXTRA>().0 {
        let folder = match take(1)?[0] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let length = u16::from_be_bytes(take(2)?.try_into().ok()?);
        let path = std::str::from_utf8(take(length.into())?).ok()?.to_owned();
        let size = u64::from_be_bytes(take(8)?.try_into().ok()?);
        if path.is_empty() || folder && size > 0 {
            return None;
        }
        items.push(Item {
            path,
            size,
            folder,
            program: extra[0] == 1,
            modified: i64::from_be_bytes(extra[1..].try_into().ok()?),
        });
    }
    names.is_empty().then_some(items)
}

/// Reads a package as if it is a file.
pub struct Reader {
    package: Arc<Package>,
    at: u64,
    /// The file that is open, and its number.
    file: Option<(usize, File)>,
}

impl Reader {
    pub fn new(package: Arc<Package>) -> Self {
        Self {
            package,
            at: 0,
            file: None,
        }
    }

    fn open(&self, number: usize) -> io::Result<File> {
        let path = &self.package.sources[number];
        let explain = |error: io::Error| {
            io::Error::new(
                error.kind(),
                format!("could not read {}: {error}", path.display()),
            )
        };
        let mut file = File::open(path).map_err(explain)?;
        if file.metadata().map_err(explain)?.len() != self.package.items[number].size {
            return Err(changed(path));
        }
        file.seek(SeekFrom::Start(self.at - self.package.starts[number]))?;
        Ok(file)
    }
}

fn changed(path: &Path) -> io::Error {
    io::Error::other(format!("{} changed in the meantime", path.display()))
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.at >= self.package.size {
            return Ok(0);
        }
        let list = &self.package.list;
        if self.at < list.len() as u64 {
            let count = (&list[self.at as usize..]).read(out)?;
            self.at += count as u64;
            return Ok(count);
        }
        // The last one that starts here; the ones before it are empty.
        let starts = &self.package.starts;
        let number = starts.partition_point(|&start| start <= self.at) - 1;
        if self.file.as_ref().is_none_or(|(open, _)| *open != number) {
            self.file = Some((number, self.open(number)?));
        }
        let (_, file) = self.file.as_mut().expect("the file is open");
        let end = starts[number] + self.package.items[number].size;
        let room = (end - self.at).min(out.len() as u64) as usize;
        let count = file.read(&mut out[..room])?;
        self.at += count as u64;
        if count == 0 || self.at == end && file.read(&mut [0])? != 0 {
            return Err(changed(&self.package.sources[number]));
        }
        Ok(count)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.package.size.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        self.file = None;
        Ok(self.at)
    }
}

/// The list of a package that is being read, for others to look at.
pub type Seen = Arc<Mutex<Option<Vec<Item>>>>;

/// Writes the files of a package while its bytes arrive.
pub struct Unpacker {
    /// Without a folder and somebody who looks, it only reads the list.
    folder: Option<PathBuf>,
    /// Sees the files that were asked for.
    eye: Option<look::Shared>,
    /// It sees the current file.
    looking: bool,
    /// The files and folders to restore; empty means everything.
    only: Vec<String>,
    list: Vec<u8>,
    items: Vec<Item>,
    seen: Seen,
    /// Files that were asked for.
    wanted: Vec<bool>,
    /// The file that is being written, and how much of it must still come.
    number: usize,
    left: u64,
    file: Option<(File, PathBuf)>,
    /// Safe names on this disk for the folders of the package.
    folders: BTreeMap<String, PathBuf>,
    ready: bool,
    renamed: u64,
}

impl Unpacker {
    pub fn new(folder: Option<PathBuf>, only: &[String]) -> Self {
        Self {
            folder,
            eye: None,
            looking: false,
            only: only.iter().map(|path| clean(path)).collect(),
            list: Vec::new(),
            items: Vec::new(),
            seen: Seen::default(),
            wanted: Vec::new(),
            number: 0,
            left: 0,
            file: None,
            folders: BTreeMap::new(),
            ready: false,
            renamed: 0,
        }
    }

    /// Shows the files instead of writing them.
    pub fn watched(eye: look::Shared, only: &[String]) -> Self {
        Self {
            eye: Some(eye),
            ..Self::new(None, only)
        }
    }

    /// Where the list appears.
    pub fn seen(&self) -> Seen {
        self.seen.clone()
    }

    fn start(&mut self) -> Result<()> {
        self.items = read_list(&self.list).context("the list of files is damaged")?;
        self.list = Vec::new();
        self.wanted = vec![self.only.is_empty(); self.items.len()];
        for only in &self.only {
            let inside = format!("{only}/");
            let mut any = false;
            for (item, wanted) in self.items.iter().zip(&mut self.wanted) {
                if item.path == *only || item.path.starts_with(&inside) {
                    (*wanted, any) = (true, true);
                }
            }
            ensure!(
                any,
                "{NOT_THERE} {only} in this video; the info command shows what is in it"
            );
        }
        *self.seen.lock().unwrap_or_else(|error| error.into_inner()) = Some(self.items.clone());
        if let Some(folder) = &self.folder {
            let size = self.items.iter().zip(&self.wanted);
            let size = size
                .filter(|(_, wanted)| **wanted)
                .map(|(item, _)| item.size);
            crate::space::ensure(folder, size.sum(), "the files")?;
        }
        self.ready = true;
        self.left = self.items.first().map_or(0, |item| item.size);
        self.next()
    }

    /// Goes to the next file that has contents.
    fn next(&mut self) -> Result<()> {
        while self.number < self.items.len() {
            if self.file.is_none() && self.wanted[self.number] && self.folder.is_some() {
                self.create()?;
            }
            let item = &self.items[self.number];
            if let Some(eye) = &self.eye
                && !self.looking
                && self.wanted[self.number]
                && !item.folder
            {
                look::with(eye, |eye| eye.start(&item.path, item.size))?;
                self.looking = true;
            }
            if self.left > 0 {
                return Ok(());
            }
            if let Some(eye) = &self.eye
                && std::mem::take(&mut self.looking)
            {
                look::with(eye, |eye| eye.end())?;
            }
            if let Some((file, path)) = self.file.take() {
                let item = &self.items[self.number];
                // The dates and rights are nice to have.
                let _ = file.set_modified(time(item.modified));
                if item.program {
                    make_program(&file);
                }
                drop(file);
                crate::log::note(format_args!("Unpacked {}", path.display()));
            }
            self.number += 1;
            self.left = self.items.get(self.number).map_or(0, |item| item.size);
        }
        Ok(())
    }

    /// Makes the file or folder that is next.
    fn create(&mut self) -> Result<()> {
        let item = self.items[self.number].clone();
        if item.folder {
            self.make_folder(&item.path)?;
            return Ok(());
        }
        let (before, name) = item.path.rsplit_once('/').unwrap_or(("", &item.path));
        let folder = self.make_folder(before)?;
        let safe = safe(name);
        let mut path = folder.join(&safe);
        // Two names can be the same on this disk, such as `a.txt` and `A.txt`.
        if fs::symlink_metadata(&path).is_ok() {
            path = crate::free_path(&path);
        }
        self.renamed += u64::from(path.file_name() != Some(name.as_ref()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| format!("could not write {}", item.path))?;
        self.file = Some((file, path));
        Ok(())
    }

    fn make_folder(&mut self, path: &str) -> Result<PathBuf> {
        if path.is_empty() {
            return self.folder.clone().context("there is no folder");
        }
        if let Some(folder) = self.folders.get(path) {
            return Ok(folder.clone());
        }
        // Not recursive, because somebody else may have made this list.
        let parts: Vec<&str> = path.split('/').collect();
        let mut folder = self.folder.clone().context("there is no folder")?;
        for index in 0..parts.len() {
            let whole = parts[..=index].join("/");
            if let Some(known) = self.folders.get(&whole) {
                folder = known.clone();
                continue;
            }
            let safe = safe(parts[index]);
            let mut place = folder.join(&safe);
            if fs::symlink_metadata(&place).is_ok() {
                place = crate::free_path(&place);
            }
            self.renamed += u64::from(place.file_name() != Some(parts[index].as_ref()));
            fs::create_dir(&place).with_context(|| format!("could not make the folder {whole}"))?;
            self.folders.insert(whole, place.clone());
            folder = place;
        }
        Ok(folder)
    }

    pub fn push(&mut self, mut data: &[u8]) -> Result<()> {
        while !self.ready && !data.is_empty() {
            let length = list_length(&self.list)?.unwrap_or(HEAD);
            let count = length.saturating_sub(self.list.len()).min(data.len());
            ensure!(count > 0, "the list of files is damaged");
            self.list.extend_from_slice(&data[..count]);
            data = &data[count..];
            if list_length(&self.list)?.is_some_and(|length| length <= self.list.len()) {
                self.start()?;
            }
        }
        while !data.is_empty() {
            ensure!(
                self.number < self.items.len(),
                "there is something behind the last file"
            );
            let count = self.left.min(data.len() as u64) as usize;
            if let Some((file, _)) = &mut self.file {
                file.write_all(&data[..count])
                    .context("could not write the files (check free disk space)")?;
            }
            if let Some(eye) = self.eye.as_ref().filter(|_| self.looking) {
                look::with(eye, |eye| eye.data(&data[..count]))?;
            }
            data = &data[count..];
            self.left -= count as u64;
            if self.left == 0 {
                self.next()?;
            }
        }
        Ok(())
    }

    /// Only call this after the last byte. Gives the one file that was asked
    /// for, if it was one.
    pub fn finish(self) -> Result<Option<PathBuf>> {
        if self.folder.is_none() && self.eye.is_none() {
            return Ok(None);
        }
        ensure!(
            self.ready && self.number == self.items.len(),
            "the files in the video are not complete"
        );
        if self.renamed > 0 {
            eprintln!(
                "Warning: {} names cannot exist on this computer, so those files and folders got another name.",
                self.renamed
            );
        }
        // Deep folders first, because writing in a folder changes its date.
        for item in self.items.iter().rev().filter(|item| item.folder) {
            if let Some(folder) = self.folders.get(&item.path)
                && cfg!(unix)
                && let Ok(folder) = File::open(folder)
            {
                let _ = folder.set_modified(time(item.modified));
            }
        }
        let ([only], Some(folder)) = (&self.only[..], &self.folder) else {
            return Ok(None);
        };
        let single = self
            .items
            .iter()
            .any(|item| item.path == *only && !item.folder);
        if !single {
            return Ok(None);
        }
        Ok(Some(only_file(folder)?))
    }
}

/// A name that is safe on every system.
fn safe(name: &str) -> String {
    match name {
        "" => "_".to_owned(),
        name => crate::safe_name(name),
    }
}

/// The only file in a folder and the folders in it.
fn only_file(folder: &Path) -> Result<PathBuf> {
    let mut path = folder.to_owned();
    while path.is_dir() {
        path = fs::read_dir(&path)?
            .next()
            .context("the file was not restored")??
            .path();
    }
    Ok(path)
}

/// The path of a file in a package, however somebody typed it.
fn clean(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("./").unwrap_or(&path);
    path.trim_matches('/').to_owned()
}

fn time(seconds: i64) -> SystemTime {
    let distance = Duration::from_secs(seconds.unsigned_abs());
    let time = if seconds < 0 {
        UNIX_EPOCH.checked_sub(distance)
    } else {
        UNIX_EPOCH.checked_add(distance)
    };
    time.unwrap_or(UNIX_EPOCH)
}

#[cfg(unix)]
fn make_program(file: &File) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(about) = file.metadata() {
        let mode = about.permissions().mode();
        // Whoever may read it, may run it.
        let mode = mode | (mode & 0o444) >> 2;
        let _ = file.set_permissions(fs::Permissions::from_mode(mode));
    }
}

#[cfg(not(unix))]
fn make_program(_: &File) {}

/// One line for every file, for the terminal.
pub fn lines(items: &[Item]) -> Vec<String> {
    let mut folders = BTreeSet::new();
    let mut lines = Vec::new();
    for item in items {
        if item.folder {
            folders.insert(&item.path);
            continue;
        }
        lines.push(format!("{:>10}  {}", size_text(item.size), item.path));
    }
    // Folders with something in them are already visible.
    for folder in folders {
        let inside = format!("{folder}/");
        if !items.iter().any(|item| item.path.starts_with(&inside)) {
            lines.push(format!("{:>10}  {inside}", "empty"));
        }
    }
    lines
}

/// The files behind the names that somebody gave: one file as it is, and
/// everything else as a package.
pub fn from(inputs: &[PathBuf], output: &Path) -> Result<Option<Arc<Package>>> {
    match inputs {
        [] => bail!("there is nothing to store"),
        [one] if !one.is_dir() => Ok(None),
        _ => Ok(Some(Arc::new(Package::collect(inputs, output)?))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, data: &[u8]) -> Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        Ok(fs::write(path, data)?)
    }

    fn unpack(
        data: &[u8],
        only: &[&str],
        pieces: usize,
    ) -> Result<(tempfile::TempDir, Option<PathBuf>)> {
        let out = tempfile::tempdir()?;
        let only: Vec<String> = only.iter().map(|&only| only.to_owned()).collect();
        let mut unpacker = Unpacker::new(Some(out.path().to_owned()), &only);
        for piece in data.chunks(pieces) {
            unpacker.push(piece)?;
        }
        let single = unpacker.finish()?;
        Ok((out, single))
    }

    #[test]
    fn a_folder_comes_back_with_everything_in_it() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("photos");
        let files: [(&str, Vec<u8>); 5] = [
            ("a.txt", b"hello".to_vec()),
            ("empty.txt", Vec::new()),
            ("deep/er/b.bin", (0..=255).cycle().take(9000).collect()),
            ("deep/zero", Vec::new()),
            ("last.txt", b"the end".to_vec()),
        ];
        for (path, data) in &files {
            write(&folder.join(path), data)?;
        }
        fs::create_dir(folder.join("nothing"))?;
        fs::write(folder.join(".file2video-abc"), "of this program")?;
        let old = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        File::options()
            .write(true)
            .open(folder.join("a.txt"))?
            .set_modified(old)?;

        let output = temp.path().join("v.mp4");
        let package = from(std::slice::from_ref(&folder), &output)?.unwrap();
        assert_eq!(package.name, "photos");
        assert_eq!(package.count_text(), "5 files");
        let mut data = Vec::new();
        let mut reader = Reader::new(package.clone());
        reader.read_to_end(&mut data)?;
        assert_eq!(data.len() as u64, package.size);
        // From any place, like the parts of a split file.
        for at in (0..data.len()).step_by(777) {
            reader.seek(SeekFrom::Start(at as u64))?;
            let mut rest = Vec::new();
            reader.read_to_end(&mut rest)?;
            assert!(rest == data[at..]);
        }

        for pieces in [1, 7, 100_000] {
            let (out, single) = unpack(&data, &[], pieces)?;
            assert_eq!(single, None);
            for (path, data) in &files {
                assert!(fs::read(out.path().join(path))? == *data);
            }
            assert!(out.path().join("nothing").is_dir());
            assert_eq!(fs::read_dir(out.path())?.count(), 5);
            assert_eq!(fs::metadata(out.path().join("a.txt"))?.modified()?, old);
        }
        let (out, single) = unpack(&data, &["deep\\er/"], 100)?;
        assert_eq!(single, None);
        assert_eq!(fs::read_dir(out.path().join("deep"))?.count(), 1);
        let (_out, single) = unpack(&data, &["deep/er/b.bin"], 100)?;
        assert!(fs::read(single.unwrap())? == files[2].1);
        assert!(unpack(&data, &["deep/e"], 100).is_err());
        assert!(unpack(&data[..data.len() - 1], &[], 100).is_err());
        assert!(unpack(&[&data[..], &[0]].concat(), &[], 100).is_err());

        // A file that changes must not end up half in the video.
        fs::write(folder.join("last.txt"), b"something else")?;
        assert!(Reader::new(package).read_to_end(&mut Vec::new()).is_err());
        assert!(from(std::slice::from_ref(&folder), &folder.join("v.mp4")).is_err());
        assert!(from(&[folder.join("a.txt")], &output)?.is_none());
        let two = [folder.join("a.txt"), folder.join("deep")];
        let package = from(&two, &output)?.unwrap();
        assert_eq!(package.name, "v");
        assert!(
            package
                .items
                .iter()
                .any(|item| item.path == "deep/er/b.bin")
        );
        let twice = [folder.join("a.txt"), folder.join("a.txt")];
        assert!(from(&twice, &output).is_err());
        Ok(())
    }

    #[test]
    fn a_strange_list_stays_in_its_folder() -> Result<()> {
        let item = |path: &str, folder| Item {
            path: path.to_owned(),
            size: 0,
            folder,
            program: false,
            modified: -5,
        };
        let items = [
            item("../../up.txt", false),
            item("/root.txt", false),
            item("C:\\x.txt", false),
            item("con", false),
            item("same", false),
            item("same", true),
            item("same/inside", false),
        ];
        let temp = tempfile::tempdir()?;
        let out = temp.path().join("a/b/c");
        fs::create_dir_all(&out)?;
        let mut unpacker = Unpacker::new(Some(out.clone()), &[]);
        unpacker.push(&write_list(&items))?;
        unpacker.finish()?;
        assert!(!temp.path().join("a/up.txt").exists());
        assert_eq!(fs::read_dir(temp.path().join("a/b"))?.count(), 1);
        assert_eq!(fs::read(out.join("same (2)/inside"))?.len(), 0);

        let list = write_list(&items);
        assert_eq!(read_list(&list).unwrap(), items);
        // Damage gives an error, and nothing worse.
        for at in 0..list.len() {
            for value in [0, 1, 127, 255] {
                let mut wrong = list.clone();
                wrong[at] = value;
                let mut unpacker = Unpacker::new(None, &[]);
                let _ = unpacker.push(&wrong);
            }
        }
        Ok(())
    }
}
