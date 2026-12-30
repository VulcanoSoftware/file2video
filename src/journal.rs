//! Lets one video continue after an interruption.
//!
//! Drawing the data over a picture takes nearly all of the time. So every
//! picture that is ready is also kept in a file next to the video. When the
//! same job starts again, it encrypts the file in exactly the same way and
//! takes those pictures from there. A picture only counts when the background
//! below it is the same again, byte for byte.
//!
//! Anything that is wrong with this file only costs time: it never stops a
//! job, and what is in it is checked before it is used.

use crate::format::CRYPTO_SIZE;
use crate::mp4::{read_at, write_at};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const MAGIC: &[u8; 12] = b"F2V journal1";
/// The lengths of the picture and of the background in it, and a checksum.
const HEAD: usize = 16;
/// Jobs that draw fewer pixels take about half a minute, or less.
const WORTH: u64 = 5_000_000_000;
/// Changes `WORTH`, for tests.
const VARIABLE: &str = "FILE2VIDEO_JOURNAL_FROM";

/// Where the pictures of a video are kept.
pub fn path_for(output: &Path) -> PathBuf {
    let mut name = output.as_os_str().to_owned();
    name.push(".file2video-partial");
    name.into()
}

#[derive(Clone, Copy)]
struct Record {
    offset: u64,
    length: usize,
    /// The part of it that is the background.
    below: usize,
}

struct End {
    offset: u64,
    /// Pictures in the file.
    count: usize,
    /// How many of the earlier pictures are still in their place.
    kept: usize,
    synced: Instant,
    /// Writing failed, for example because the disk is full.
    broken: bool,
}

/// A file that only one job uses. Closing it is not enough to unlock it: a
/// process that starts at the same moment has a copy of it for a short time.
struct Locked(File);

impl std::ops::Deref for Locked {
    type Target = File;

    fn deref(&self) -> &File {
        &self.0
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub struct Journal {
    path: PathBuf,
    file: Locked,
    header: [u8; CRYPTO_SIZE],
    /// The pictures of the earlier job.
    records: Vec<Record>,
    end: Mutex<End>,
}

fn checksum(head: &[u8], data: &[u8]) -> [u8; 8] {
    let mut hash = Sha256::new();
    hash.update(head);
    hash.update(data);
    hash.finalize()[..8].try_into().unwrap()
}

impl Journal {
    /// The journal of an earlier job for the same video. `about` has all
    /// settings that change the pictures.
    pub fn find(output: &Path, about: &str) -> Result<Option<Self>> {
        let path = path_for(output);
        let file = match OpenOptions::new().read(true).write(true).open(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            file => file.with_context(|| format!("could not open {}", path.display()))?,
        };
        ensure!(
            // Some network disks have no locks.
            !matches!(file.try_lock(), Err(TryLockError::WouldBlock)),
            "another file2video is making {} at this moment",
            output.display()
        );
        let file = Locked(file);
        let mut reader = BufReader::with_capacity(1 << 20, &*file);
        let Some(header) = read_start(&mut reader, about)? else {
            bail!(
                "an earlier job for this video was stopped halfway, but had other settings; use the same ones to continue, or delete {} to start again",
                path.display()
            );
        };
        let mut offset = (MAGIC.len() + 4 + about.len() + CRYPTO_SIZE) as u64;
        let mut records = Vec::new();
        let mut data = Vec::new();
        // The last picture can be there for a part.
        while let Some(record) = read_record(&mut reader, offset, &mut data) {
            crate::worker::check()?;
            offset = record.offset + record.length as u64;
            records.push(record);
        }
        eprintln!(
            "Continuing an earlier job: {} pictures of this video are ready.",
            crate::details::count(records.len() as u64)
        );
        let end = End {
            offset,
            count: records.len(),
            kept: records.len(),
            synced: Instant::now(),
            broken: false,
        };
        Ok(Some(Self {
            path,
            file,
            header,
            records,
            end: Mutex::new(end),
        }))
    }

    /// Starts to keep the pictures of a new job, when it is so long that this
    /// is useful. `pixels` is how many it draws, and `room` is the disk space
    /// for the video, the pictures and temporary files together.
    pub fn start(
        output: &Path,
        about: &str,
        header: [u8; CRYPTO_SIZE],
        pixels: u64,
        room: u64,
    ) -> Option<Self> {
        let from = std::env::var(VARIABLE)
            .ok()
            .and_then(|text| text.parse().ok());
        if pixels < from.unwrap_or(WORTH) || crate::worker::measuring() {
            return None;
        }
        // Everything is on the disk twice for a while.
        let free = crate::space::free(crate::parent(output));
        if free.is_some_and(|free| free < room) {
            eprintln!(
                "Note: there is little free disk space, so this job cannot continue after an interruption."
            );
            return None;
        }
        let path = path_for(output);
        let journal = (|| -> io::Result<Self> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)?;
            let _ = file.try_lock();
            let file = Locked(file);
            let mut start = MAGIC.to_vec();
            start.extend_from_slice(&(about.len() as u32).to_le_bytes());
            start.extend_from_slice(about.as_bytes());
            start.extend_from_slice(&header);
            write_at(&file, &start, 0)?;
            let end = End {
                offset: start.len() as u64,
                count: 0,
                kept: 0,
                synced: Instant::now(),
                broken: false,
            };
            Ok(Self {
                path: path.clone(),
                file,
                header,
                records: Vec::new(),
                end: Mutex::new(end),
            })
        })();
        match journal {
            Ok(journal) => Some(journal),
            Err(error) => {
                eprintln!(
                    "Note: this job cannot continue after an interruption, because {} could not be written: {error}",
                    path.display()
                );
                None
            }
        }
    }

    /// How the file was encrypted, with the salt and the tag.
    pub fn header(&self) -> &[u8; CRYPTO_SIZE] {
        &self.header
    }

    /// Fails when the file is not what it was, or the password.
    pub fn check(&self, header: &[u8; CRYPTO_SIZE]) -> Result<()> {
        ensure!(
            *header == self.header,
            "an earlier job for this video was stopped halfway, but the file or the password is another one now; use the same ones to continue, or delete {} to start again",
            self.path.display()
        );
        Ok(())
    }

    /// A picture of the earlier job, if it has the same background.
    pub fn get(&self, number: usize, below: &[u8]) -> Option<Vec<u8>> {
        // Others took the place of the rest.
        let kept = self.lock().kept;
        let record = self.records[..kept]
            .get(number)
            .filter(|record| record.below == below.len())?;
        let mut data = vec![0; record.length];
        read_at(&self.file, &mut data, record.offset).ok()?;
        data.starts_with(below).then_some(data)
    }

    /// Keeps a picture, of which `below` bytes are the background. Pictures
    /// that are there already stay, until one is different.
    pub fn put(&self, number: usize, data: &[u8], below: usize, old: bool) {
        let mut end = self.lock();
        if end.broken || old && number < end.kept {
            return;
        }
        let mut write = || -> io::Result<()> {
            if number < end.count {
                end.offset = self.records[number].offset - HEAD as u64;
                (end.count, end.kept) = (number, number);
                self.file.set_len(end.offset)?;
            }
            let mut record = Vec::with_capacity(HEAD + data.len());
            record.extend_from_slice(&(data.len() as u32).to_le_bytes());
            record.extend_from_slice(&(below as u32).to_le_bytes());
            record.extend_from_slice(&checksum(&record, data));
            record.extend_from_slice(data);
            write_at(&self.file, &record, end.offset)?;
            end.offset += record.len() as u64;
            end.count += 1;
            if end.synced.elapsed() > Duration::from_secs(30) {
                self.file.sync_data()?;
                end.synced = Instant::now();
            }
            Ok(())
        };
        if let Err(error) = write() {
            end.broken = true;
            // Make room for the video itself.
            let _ = self.file.set_len(0);
            eprintln!(
                "Note: this job can no longer continue after an interruption, because {} could not be written: {error}",
                self.path.display()
            );
        }
    }

    /// The video is ready.
    pub fn remove(self) {
        self.lock().broken = true;
        let path = self.path.clone();
        // Windows only removes files that are closed.
        drop(self);
        let _ = fs::remove_file(path);
    }

    fn lock(&self) -> MutexGuard<'_, End> {
        self.end.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        let end = self.lock();
        if !end.broken && end.count > 0 {
            eprintln!("The same job continues here when you start it again.");
        }
    }
}

/// The header, if the settings are the same.
fn read_start(reader: &mut impl Read, about: &str) -> Result<Option<[u8; CRYPTO_SIZE]>> {
    let mut start = vec![0; MAGIC.len() + 4 + about.len()];
    if reader.read_exact(&mut start).is_err() {
        return Ok(None);
    }
    let (magic, rest) = start.split_at(MAGIC.len());
    let (length, text) = rest.split_at(4);
    if magic != MAGIC || length != (about.len() as u32).to_le_bytes() || text != about.as_bytes() {
        return Ok(None);
    }
    let mut header = [0; CRYPTO_SIZE];
    Ok(reader.read_exact(&mut header).is_ok().then_some(header))
}

/// The next picture, if all of it is there.
fn read_record(reader: &mut impl Read, offset: u64, data: &mut Vec<u8>) -> Option<Record> {
    let mut head = [0; HEAD];
    reader.read_exact(&mut head).ok()?;
    let number = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap()) as usize;
    let (length, below) = (number(0), number(4));
    data.clear();
    reader.take(length as u64).read_to_end(data).ok()?;
    let whole = data.len() == length && below <= length && checksum(&head[..8], data) == head[8..];
    whole.then_some(Record {
        offset: offset + HEAD as u64,
        length,
        below,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_survive_an_interruption() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let output = temp.path().join("v.mp4");
        let header = [5; CRYPTO_SIZE];
        assert!(Journal::find(&output, "same")?.is_none());
        assert!(Journal::start(&output, "same", header, 1000, 1).is_none());
        let start = || Journal::start(&output, "same", header, u64::MAX, 1).unwrap();
        let journal = start();
        for (number, data) in [&b"onedata"[..], b"twomore", b"threelast"]
            .iter()
            .enumerate()
        {
            journal.put(number, data, 3, false);
        }
        assert!(Journal::find(&output, "same").is_err(), "it is busy");
        // Like the copy that a process has that starts at this moment.
        #[cfg(unix)]
        let _copy = journal.file.try_clone()?;
        drop(journal);
        assert!(Journal::find(&output, "other").is_err());

        // Half a picture, from a computer that stopped.
        let path = path_for(&output);
        let mut data = fs::read(&path)?;
        data.extend_from_within(data.len() - 20..);
        fs::write(&path, &data)?;
        let journal = Journal::find(&output, "same")?.unwrap();
        assert!(journal.check(&header).is_ok() && journal.check(&[6; CRYPTO_SIZE]).is_err());
        assert_eq!(journal.records.len(), 3);
        assert_eq!(journal.get(0, b"one").unwrap(), b"onedata");
        assert_eq!(journal.get(1, b"two").unwrap(), b"twomore");
        assert!(journal.get(1, b"twx").is_none() && journal.get(3, b"").is_none());
        // Another background from here on.
        journal.put(0, b"onedata", 3, true);
        journal.put(1, b"TWOnew", 3, false);
        journal.put(2, b"THRnew", 3, false);
        drop(journal);

        let journal = Journal::find(&output, "same")?.unwrap();
        assert_eq!(journal.records.len(), 3);
        assert_eq!(journal.get(0, b"one").unwrap(), b"onedata");
        assert_eq!(journal.get(2, b"THR").unwrap(), b"THRnew");
        // One picture could not be read, but the one behind it could.
        journal.put(1, b"TWOagain", 3, false);
        assert!(journal.get(2, b"").is_none());
        journal.put(2, b"THRnew", 3, true);
        journal.put(3, b"FOUr", 3, false);
        drop(journal);
        let journal = Journal::find(&output, "same")?.unwrap();
        for (number, data) in [&b"onedata"[..], b"TWOagain", b"THRnew", b"FOUr"]
            .iter()
            .enumerate()
        {
            assert_eq!(journal.get(number, &data[..3]).unwrap(), *data);
        }
        journal.put(1, b"TWOnew", 3, false);
        journal.put(2, b"THRnew", 3, true);
        drop(journal);
        // Damage in the middle ends it there.
        let mut data = fs::read(&path)?;
        let at = data.len() - 30;
        data[at] ^= 1;
        fs::write(&path, &data)?;
        let journal = Journal::find(&output, "same")?.unwrap();
        assert_eq!(journal.records.len(), 1);
        journal.remove();
        assert!(!path.exists());
        Ok(())
    }
}
