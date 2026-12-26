//! Makes JPEG photos about a fifth smaller, and gives back the same bytes.
//!
//! Ordinary compression cannot do that, because a JPEG file is compressed
//! already. Lepton replaces only the last step of that by a better one. This
//! runs before the other compression: photos become records of their own, and
//! everything else stays as it is.

use crate::payload::Target;
use anyhow::{Context, Result, ensure};
use lepton_jpeg::{EnabledFeatures, SingleThreadPool, decode_lepton, encode_lepton};
use rayon::prelude::*;
use std::fs::File;
use std::io::{self, BufWriter, Cursor, Read, Seek, Write};
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

/// What a photo keeps of its size, more or less.
pub const RATIO: f64 = 0.8;
/// Less of the bytes in photos than this is not worth the time.
const SHARE: f64 = 0.1;
/// Larger photos stay as they are, because they need a lot of memory.
const LARGEST: u64 = 48 << 20;
/// How much waits until several photos can be done at the same time.
const TOGETHER: usize = 32 << 20;

const PLAIN: u8 = 0;
const PHOTO: u8 = 1;
/// The kind, the size of the original bytes, and the size of what follows.
const HEAD: usize = 9;
const PIECE: usize = 1 << 20;

/// Whether a file with this name and size is likely to be a photo.
pub fn is_photo(name: &str, size: u64) -> bool {
    let kind = name.rsplit_once('.').map_or("", |(_, kind)| kind);
    let known = ["jpg", "jpeg", "jpe", "jfif"];
    (100..=LARGEST).contains(&size) && known.iter().any(|known| known.eq_ignore_ascii_case(kind))
}

/// Whether there are enough photos in `total` bytes.
pub fn is_worth_it(photos: &[Range<u64>], total: u64) -> bool {
    let bytes: u64 = photos.iter().map(|photo| photo.end - photo.start).sum();
    bytes > 0 && bytes as f64 >= total as f64 * SHARE
}

/// The same everywhere and always, because a video can be continued later.
fn features() -> EnabledFeatures {
    EnabledFeatures {
        // Several photos are done at the same time already.
        max_partitions: 1,
        max_processor_threads: 1,
        max_jpeg_file_size: LARGEST as u32,
        ..EnabledFeatures::compat_lepton_vector_write()
    }
}

fn shrink(photo: &[u8]) -> Option<Vec<u8>> {
    let pool = SingleThreadPool::default();
    // Photos come from anywhere, so never let a strange one stop the work.
    let packed = catch_unwind(AssertUnwindSafe(|| {
        let mut packed = Cursor::new(Vec::with_capacity(photo.len()));
        encode_lepton(&mut Cursor::new(photo), &mut packed, &features(), &pool).ok()?;
        Some(packed.into_inner())
    }))
    .ok()??;
    let smaller = packed.len() < photo.len();
    // This is the proof that the photo comes back.
    (smaller && grow(&packed, photo.len()).is_ok_and(|same| same == photo)).then_some(packed)
}

/// Keeps no more than there should be.
struct Room(Vec<u8>);

impl Write for Room {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > self.0.capacity() - self.0.len() {
            return Err(io::Error::other("the photo is larger than the video says"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn grow(packed: &[u8], size: usize) -> Result<Vec<u8>> {
    let pool = SingleThreadPool::default();
    let photo = catch_unwind(AssertUnwindSafe(|| {
        let mut photo = Room(Vec::with_capacity(size));
        decode_lepton(&mut Cursor::new(packed), &mut photo, &features(), &pool).map(|_| photo.0)
    }))
    .ok()
    .and_then(Result::ok)
    .filter(|photo| photo.len() == size);
    photo.context("a photo in the video is damaged")
}

struct Records<W: Write> {
    out: W,
    /// Pieces that wait, and whether they are photos.
    waiting: Vec<(bool, Vec<u8>)>,
    size: usize,
}

impl<W: Write> Records<W> {
    fn add(&mut self, photo: bool, data: Vec<u8>) -> Result<()> {
        self.size += data.len();
        self.waiting.push((photo, data));
        if self.size >= TOGETHER {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        crate::worker::check()?;
        self.size = 0;
        let waiting = std::mem::take(&mut self.waiting);
        let packed: Vec<Option<Vec<u8>>> = waiting
            .par_iter()
            .map(|(photo, data)| photo.then(|| shrink(data)).flatten())
            .collect();
        for ((_, data), packed) in waiting.iter().zip(&packed) {
            let (kind, stored) = match packed {
                Some(packed) => (PHOTO, packed),
                None => (PLAIN, data),
            };
            let mut head = [kind; HEAD];
            head[1..5].copy_from_slice(&(data.len() as u32).to_be_bytes());
            head[5..].copy_from_slice(&(stored.len() as u32).to_be_bytes());
            self.out
                .write_all(&head)
                .and_then(|()| self.out.write_all(stored))
                .context("could not compress the photos (check free disk space)")?;
        }
        Ok(())
    }
}

/// Writes everything with smaller photos to a temporary file in `dir`. The
/// photos are ranges of `input` in the right order.
pub fn pack(input: &mut impl Read, size: u64, photos: &[Range<u64>], dir: &Path) -> Result<File> {
    let packed = tempfile::tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))?;
    let mut records = Records {
        out: BufWriter::new(packed),
        waiting: Vec::new(),
        size: 0,
    };
    let mut at = 0;
    let end = size..size;
    for photo in photos.iter().chain([&end]) {
        while at < photo.end {
            let is_photo = at == photo.start;
            let next = match is_photo {
                true => photo.end,
                false => photo.start.min(at + PIECE as u64),
            };
            let mut data = vec![0; (next - at) as usize];
            input
                .read_exact(&mut data)
                .context("could not read input file (it may have shrunk)")?;
            records.add(is_photo, data)?;
            at = next;
        }
    }
    ensure!(input.read(&mut [0])? == 0, "input file grew while encoding");
    records.flush()?;
    let mut packed = records
        .out
        .into_inner()
        .context("could not compress the photos (check free disk space)")?;
    packed.rewind()?;
    Ok(packed)
}

/// The opposite of `pack`, for bytes that arrive in pieces.
pub struct Unpack {
    target: Target,
    /// The bytes that must still come out.
    left: u64,
    record: Vec<u8>,
    /// Photos and other bytes that wait, with their real size.
    waiting: Vec<(Option<usize>, Vec<u8>)>,
    size: usize,
}

impl Unpack {
    pub fn new(target: Target, size: u64) -> Self {
        Self {
            target,
            left: size,
            record: Vec::new(),
            waiting: Vec::new(),
            size: 0,
        }
    }

    pub fn push(&mut self, mut data: &[u8]) -> io::Result<()> {
        let damaged = || io::Error::other("the photos in the video are damaged");
        while !data.is_empty() {
            let known = self.record.len();
            let number = |at: usize, record: &[u8]| {
                u32::from_be_bytes(record[at..at + 4].try_into().unwrap()) as usize
            };
            let whole = match known {
                0..HEAD => HEAD,
                _ => HEAD + number(5, &self.record),
            };
            let (taken, rest) = data.split_at(data.len().min(whole - known));
            self.record.extend_from_slice(taken);
            data = rest;
            if self.record.len() < HEAD {
                return Ok(());
            }
            let (kind, real) = (self.record[0], number(1, &self.record));
            let stored = number(5, &self.record);
            if known < HEAD {
                let good = match kind {
                    PLAIN => real == stored && real <= LARGEST as usize,
                    PHOTO => stored < real && real <= LARGEST as usize,
                    _ => false,
                };
                self.left = self.left.checked_sub(real as u64).ok_or_else(damaged)?;
                if !good || stored == 0 {
                    return Err(damaged());
                }
            }
            if self.record.len() == HEAD + stored {
                let record = std::mem::take(&mut self.record);
                self.size += real;
                self.waiting.push(((kind == PHOTO).then_some(real), record));
                // Without a photo in front there is nothing to wait for.
                if self.size >= TOGETHER || self.waiting.iter().all(|(real, _)| real.is_none()) {
                    self.flush()?;
                }
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.size = 0;
        let waiting = std::mem::take(&mut self.waiting);
        let photos: Vec<Option<Result<Vec<u8>>>> = waiting
            .par_iter()
            .map(|(real, record)| real.map(|real| grow(&record[HEAD..], real)))
            .collect();
        for ((_, record), photo) in waiting.iter().zip(photos) {
            match photo {
                Some(photo) => self.target.write_all(&photo.map_err(io::Error::other)?)?,
                None => self.target.write_all(&record[HEAD..])?,
            }
        }
        Ok(())
    }

    /// Gives the target back when everything is there.
    pub fn finish(mut self) -> Result<Target> {
        self.flush()?;
        ensure!(
            self.left == 0 && self.record.is_empty(),
            "the file in the video is not complete"
        );
        Ok(self.target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::{Effort, Payload, Restorer};
    use std::fs;
    use std::process::Command;

    /// A photo with enough detail to be worth it.
    fn photo(folder: &Path, name: &str, options: &[&str]) -> Vec<u8> {
        let path = folder.join(name);
        let done = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("mandelbrot=size=640x480,noise=alls=12:all_seed=7")
            .args(["-frames:v", "1", "-q:v", "3"])
            .args(options)
            .arg(&path)
            .status()
            .unwrap();
        assert!(done.success());
        fs::read(path).unwrap()
    }

    #[test]
    fn photos_become_smaller_and_come_back() {
        let temp = tempfile::tempdir().unwrap();
        for pixels in ["yuvj420p", "yuvj444p", "gray"] {
            let photo = photo(temp.path(), "a.jpg", &["-pix_fmt", pixels]);
            let packed = shrink(&photo).unwrap();
            assert!(packed.len() * 10 < photo.len() * 9, "{pixels}");
            assert!(grow(&packed, photo.len()).unwrap() == photo);
            // More or less than there should be is an error, and so is damage.
            assert!(grow(&packed, photo.len() - 1).is_err());
            assert!(grow(&packed, photo.len() + 1).is_err());
            assert!(grow(&packed[..packed.len() / 2], photo.len()).is_err());
            assert!(grow(&[], photo.len()).is_err());
        }
        // Anything can have this name.
        assert!(shrink(b"\xff\xd8\xff not really a photo").is_none());
        assert!(shrink(&[]).is_none());
    }

    #[test]
    fn a_folder_with_photos_comes_back_byte_for_byte() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("album");
        fs::create_dir(&folder)?;
        let photo = photo(&folder, "a.jpg", &[]);
        fs::write(folder.join("damaged.jpg"), &photo[..photo.len() / 2])?;
        fs::write(folder.join("extra.JPEG"), [&photo[..], b"more"].concat())?;
        fs::write(folder.join("fake.jpg"), "words ".repeat(50))?;
        fs::write(folder.join("notes.txt"), "words ".repeat(300_000))?;
        fs::write(folder.join("z.jfif"), &photo)?;
        let package =
            crate::package::from(std::slice::from_ref(&folder), &temp.path().join("v.mp4"))?;
        let source = crate::payload::Source {
            package: package.as_ref(),
            ..folder.as_path().into()
        };
        let mut sizes = Vec::new();
        for (effort, photos) in [
            (Effort::Fast, true),
            (Effort::Thorough, true),
            (Effort::Fast, false),
            (Effort::None, true),
        ] {
            let payload = Payload::open(source, effort, photos, temp.path())?;
            assert_eq!(payload.photos, photos && effort != Effort::None);
            let mut stored = Vec::new();
            sizes.push(payload.size);
            payload.into_reader().read_to_end(&mut stored)?;
            let restore = |stored: &[u8], step: usize| -> Result<()> {
                let target = Target::Compare(crate::payload::Original::new(source));
                let size = stored.len() as u64;
                let mut restorer = Restorer::new(target, size, Box::new(|_| Ok(None)));
                // The start has to be there at once.
                restorer.write(&stored[..100])?;
                for piece in stored[100..].chunks(step) {
                    restorer.write(piece)?;
                }
                restorer.finish().map(|_| ())
            };
            for step in [777, 1 << 20] {
                restore(&stored, step)?;
            }
            for at in (40..stored.len()).step_by(stored.len() / 40) {
                let mut wrong = stored.clone();
                wrong[at] ^= 0x55;
                // Something in the list may be loose, but nothing may crash.
                let _ = restore(&wrong, 1 << 20);
            }
            assert!(restore(&stored[..stored.len() - 1], 1 << 20).is_err());
        }
        assert!(sizes[0] * 10 < sizes[2] * 9 && sizes[2] < sizes[3]);
        Ok(())
    }

    #[test]
    fn wrong_records_are_refused() {
        let run = |size: u64, data: &[u8]| -> Result<()> {
            let mut unpack = Unpack::new(Target::Nothing, size);
            unpack.push(data)?;
            unpack.finish().map(|_| ())
        };
        assert!(run(2, &[0, 0, 0, 0, 2, 0, 0, 0, 2, 7, 7]).is_ok());
        for (size, data) in [
            (3, &[0, 0, 0, 0, 2, 0, 0, 0, 2, 7, 7][..]),
            (1, &[0, 0, 0, 0, 2, 0, 0, 0, 2, 7, 7]),
            (2, &[0, 0, 0, 0, 2, 0, 0, 0, 2, 7]),
            (2, &[0, 0, 0, 0, 2, 0, 0, 0, 1, 7]),
            (2, &[2, 0, 0, 0, 2, 0, 0, 0, 2, 7, 7]),
            (2, &[1, 0, 0, 0, 2, 0, 0, 0, 1, 7]),
            (0, &[0, 0, 0, 0, 0, 0, 0, 0, 0]),
            (1 << 40, &[1, 255, 255, 255, 255, 0, 0, 0, 1, 7]),
        ] {
            assert!(run(size, data).is_err(), "{data:?}");
        }
    }
}
