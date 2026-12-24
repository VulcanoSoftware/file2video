//! What goes into the video: the name of the file and its contents, made
//! smaller when that helps.

use crate::format::{self, Method, SMALL};
use crate::video::size_text;
use anyhow::{Context, Result, ensure};
use liblzma::read::XzDecoder;
use liblzma::stream::{Check, Filters, LzmaOptions, Stream};
use liblzma::write::XzEncoder;
use ppmd_rust::{Ppmd7Decoder, Ppmd7Encoder};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Files must become at least this much smaller; less is not worth the time.
const WORTH: f64 = 0.97;
/// Pieces of the file that show how small it can get.
const PROBES: u64 = 24;
const PROBE: usize = 64 << 10;

/// How much time compressing may take.
#[derive(Clone, Copy, PartialEq)]
pub enum Effort {
    /// Store the file as it is, for videos that older versions must read.
    None,
    /// The video is made as fast as a disk writes, so compress fast too.
    Fast,
    /// Every byte takes long to encode and makes the video longer.
    Thorough,
}

impl Effort {
    fn level(self, size: u64) -> i32 {
        match self {
            Self::None | Self::Fast => 3,
            Self::Thorough if size <= 512 << 20 => 12,
            Self::Thorough => 6,
        }
    }
}

/// A file that is ready to be stored.
pub struct Payload {
    /// The size of the file itself.
    pub original: u64,
    /// The size of everything that `into_reader` gives.
    pub size: u64,
    /// How the file was made smaller.
    pub method: Method,
    metadata: Vec<u8>,
    contents: File,
}

/// How a file of `original` bytes is in the video.
pub fn stored_text(size: u64, original: u64, method: Method) -> String {
    match method {
        Method::Stored => "the file itself, without compression".to_owned(),
        _ => format!(
            "{}, {:.0}% of the file, compressed with {}",
            size_text(size),
            100.0 * size as f64 / original.max(1) as f64,
            method.name()
        ),
    }
}

/// The size of the file at `path`, which must be an ordinary file.
pub fn file_size(path: &Path) -> Result<u64> {
    let metadata = fs::metadata(path)?;
    ensure!(metadata.is_file(), "input must be a regular file");
    Ok(metadata.len())
}

/// Roughly how small the file becomes, as a part of its size.
pub fn estimate(file: &mut File, size: u64) -> Result<f64> {
    if size == 0 {
        return Ok(1.0);
    }
    let mut probe = Vec::with_capacity(PROBE);
    let (mut before, mut after) = (0, 0);
    let last = size.saturating_sub(PROBE as u64);
    let count = PROBES.min(size.div_ceil(PROBE as u64));
    for index in 0..count {
        file.seek(SeekFrom::Start(last * index / (count - 1).max(1)))?;
        probe.clear();
        Read::by_ref(file)
            .take(PROBE as u64)
            .read_to_end(&mut probe)?;
        before += probe.len();
        after += zstd::bulk::compress(&probe, 3)?.len();
    }
    file.rewind()?;
    Ok(after as f64 / before.max(1) as f64)
}

impl Payload {
    /// `dir` is for a temporary file.
    pub fn open(path: &Path, effort: Effort, dir: &Path) -> Result<Self> {
        file_size(path)?;
        let mut contents = File::open(path)?;
        let original = contents.metadata()?.len();
        let mut metadata = format::metadata(path, original)?;
        let mut stored = original;
        let mut chosen = Method::Stored;
        if effort != Effort::None && estimate(&mut contents, original)? < WORTH {
            crate::details::step("Compressing the file");
            let (packed, method) = if effort == Effort::Thorough && original <= SMALL {
                squeeze(&mut contents, original, dir)?
            } else {
                let packed = compress(&mut contents, original, effort, dir)?;
                (packed, Method::Zstandard)
            };
            let size = packed.metadata()?.len();
            if (size as f64) < original as f64 * WORTH {
                eprintln!(
                    "Compressed the file from {} to {} first.",
                    size_text(original),
                    size_text(size)
                );
                contents = packed;
                stored = size;
                chosen = method;
                format::mark_compressed(&mut metadata, method);
            }
            contents.rewind()?;
        }
        let size = stored
            .checked_add(metadata.len() as u64)
            .context("input size overflow")?;
        Ok(Self {
            original,
            size,
            method: chosen,
            metadata,
            contents,
        })
    }

    pub fn into_reader(self) -> impl Read + Send {
        io::Cursor::new(self.metadata).chain(self.contents)
    }
}

fn compress(file: &mut File, size: u64, effort: Effort, dir: &Path) -> Result<File> {
    let packed = tempfile::tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))?;
    let mut encoder = zstd::Encoder::new(packed, effort.level(size))?;
    encoder.set_pledged_src_size(Some(size))?;
    encoder.include_contentsize(true)?;
    let threads = rayon::current_num_threads() as u32;
    if size > 4 << 20 && threads > 1 {
        encoder.multithread(threads)?;
    }
    let mut buffer = vec![0; 1 << 20];
    let mut left = size;
    while left > 0 {
        crate::worker::check()?;
        let count = left.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..count])
            .context("could not read input file (it may have shrunk)")?;
        encoder
            .write_all(&buffer[..count])
            .context("could not compress the file (check free disk space)")?;
        left -= count as u64;
    }
    ensure!(file.read(&mut [0])? == 0, "input file grew while encoding");
    encoder
        .finish()
        .context("could not compress the file (check free disk space)")
}

/// How much of the past the Ppmd method looks at, and its memory.
const ORDER: u32 = 8;
fn memory(size: u64) -> u32 {
    (12 * size).clamp(1 << 20, 256 << 20) as u32
}

/// Sends `data` in pieces, so that the user can stop it.
fn feed(data: &[u8], mut out: impl Write) -> Result<()> {
    for piece in data.chunks(1 << 18) {
        crate::worker::check()?;
        out.write_all(piece)?;
    }
    Ok(())
}

/// Finds the smallest form of a small file. One method is best for text, the
/// other one for programs and most other files.
fn squeeze(file: &mut File, size: u64, dir: &Path) -> Result<(File, Method)> {
    let mut data = Vec::with_capacity(size as usize);
    file.read_to_end(&mut data)
        .context("could not read input file")?;
    ensure!(
        data.len() as u64 == size,
        "input file changed while encoding"
    );
    let (xz, ppmd) = rayon::join(
        || -> Result<Vec<u8>> {
            let mut options = LzmaOptions::new_preset(9)?;
            options.dict_size(data.len().max(1 << 16) as u32);
            let mut filters = Filters::new();
            // Windows and Linux programs.
            if data.starts_with(b"MZ") || data.starts_with(b"\x7fELF") {
                filters.x86();
            }
            filters.lzma2(&options);
            // The contents have a better check of their own.
            let stream = Stream::new_stream_encoder(&filters, Check::None)?;
            let mut encoder = XzEncoder::new_stream(Vec::new(), stream);
            feed(&data, &mut encoder)?;
            Ok(encoder.finish()?)
        },
        || -> Result<Vec<u8>> {
            let mut encoder = Ppmd7Encoder::new(Vec::new(), ORDER, memory(size))
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
            feed(&data, &mut encoder)?;
            Ok(encoder.finish(true)?)
        },
    );
    let (xz, ppmd) = (xz?, ppmd?);
    let (best, method) = if ppmd.len() < xz.len() {
        (ppmd, Method::Ppmd)
    } else {
        (xz, Method::Xz)
    };
    let mut packed = tempfile::tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))?;
    packed
        .write_all(&best)
        .context("could not compress the file (check free disk space)")?;
    Ok((packed, method))
}

/// The opposite of `squeeze`.
fn expand(packed: &[u8], method: Method, size: u64, file: &mut File) -> Result<()> {
    let failed = "could not decompress the file";
    let mut packed = packed;
    let written = if method == Method::Ppmd {
        let decoder = Ppmd7Decoder::new(&mut packed, ORDER, memory(size))
            .map_err(|error| anyhow::anyhow!("{failed}: {error:?}"))?;
        // One more than there should be, to notice where it really ends.
        io::copy(&mut decoder.take(size + 1), file)
    } else {
        let stream = Stream::new_stream_decoder(2 * SMALL, 0)?;
        let mut decoder = XzDecoder::new_stream(&mut packed, stream).take(size + 1);
        io::copy(&mut decoder, file)
    };
    ensure!(
        written.context(failed)? == size && packed.is_empty(),
        "the file in the video is not complete"
    );
    Ok(())
}

/// Accepts no more than the promised number of bytes, so that a small video
/// cannot fill the disk.
struct Limited {
    file: File,
    left: u64,
}

impl Write for Limited {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.left = self
            .left
            .checked_sub(data.len() as u64)
            .ok_or_else(|| io::Error::other("the file is larger than the video says"))?;
        self.file.write_all(data)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

enum Output {
    Plain(File),
    Compressed(Box<zstd::stream::write::Decoder<'static, Limited>>),
    /// Waits until everything is there.
    Small {
        file: File,
        packed: Vec<u8>,
        method: Method,
        size: u64,
    },
}

/// Writes the file again from what was in the video.
pub struct Restorer {
    /// Until the first bytes arrived.
    file: Option<File>,
    output: Option<Output>,
    /// The size of the payload.
    size: u64,
    name: Option<String>,
    /// The bytes are not checked yet. A wrong password or damage explains
    /// better what is wrong than what these bytes cause, so wait with this.
    problem: Option<anyhow::Error>,
}

impl Restorer {
    pub fn new(file: File, size: u64) -> Self {
        Self {
            file: Some(file),
            output: None,
            size,
            name: None,
            problem: None,
        }
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() || self.problem.is_some() {
            return Ok(());
        }
        let mut data = data;
        if let Some(file) = self.file.take() {
            match format::parse_metadata(data, self.size) {
                Ok(metadata) => {
                    data = &data[metadata.offset..];
                    self.name = metadata.name.map(str::to_owned);
                    crate::details::set_bytes(metadata.original);
                    let show = |name: &str, value: &str| {
                        crate::details::fact(crate::details::Group::Contents, name, value)
                    };
                    show("File", &crate::details::exact_size(metadata.original));
                    show(
                        "Stored as",
                        &stored_text(self.size, metadata.original, metadata.method),
                    );
                    let size = metadata.original;
                    self.output = Some(match metadata.method {
                        Method::Stored => Output::Plain(file),
                        Method::Zstandard => {
                            let limited = Limited { file, left: size };
                            let decoder = zstd::stream::write::Decoder::new(limited)?;
                            Output::Compressed(Box::new(decoder))
                        }
                        method => Output::Small {
                            file,
                            packed: Vec::new(),
                            method,
                            size,
                        },
                    });
                }
                Err(error) => {
                    self.problem = Some(error);
                    return Ok(());
                }
            }
        }
        match &mut self.output {
            Some(Output::Plain(file)) => file
                .write_all(data)
                .context("could not write the file (check free disk space)")?,
            Some(Output::Compressed(decoder)) => {
                if let Err(error) = decoder.write_all(data) {
                    self.problem =
                        Some(anyhow::Error::new(error).context("could not decompress the file"));
                }
            }
            Some(Output::Small { packed, size, .. }) => {
                if (packed.len() + data.len()) as u64 > *size {
                    self.problem = Some(anyhow::anyhow!("the file in the video is too long"));
                } else {
                    packed.extend_from_slice(data);
                }
            }
            None => {}
        }
        Ok(())
    }

    /// Gives the stored name. Only call this for bytes that were checked.
    pub fn finish(self) -> Result<Option<String>> {
        if let Some(problem) = self.problem {
            return Err(problem);
        }
        match self.output {
            Some(Output::Compressed(mut decoder)) => {
                decoder.flush().context("could not decompress the file")?;
                ensure!(
                    decoder.get_ref().left == 0,
                    "the file in the video is not complete"
                );
            }
            Some(Output::Small {
                mut file,
                packed,
                method,
                size,
            }) => expand(&packed, method, size, &mut file)?,
            _ => {}
        }
        Ok(self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(data: &[u8], effort: Effort) -> Result<(Payload, tempfile::TempDir)> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("name.bin");
        fs::write(&path, data)?;
        Ok((Payload::open(&path, effort, dir.path())?, dir))
    }

    fn restore(stored: &[u8]) -> Result<(Option<String>, Vec<u8>)> {
        let mut file = tempfile::tempfile()?;
        let mut restorer = Restorer::new(file.try_clone()?, stored.len() as u64);
        restorer.write(&stored[..stored.len().min(4000)])?;
        restorer.write(&stored[stored.len().min(4000)..])?;
        let name = restorer.finish()?;
        let mut data = Vec::new();
        file.rewind()?;
        file.read_to_end(&mut data)?;
        Ok((name, data))
    }

    #[test]
    fn files_become_smaller_only_when_that_helps() -> Result<()> {
        let mut random = crate::ldpc::Random::new(5);
        let noise: Vec<u8> = (0..700_000).map(|_| random.below(256) as u8).collect();
        let text = b"the same words again and again, ".repeat(300_000);
        // One for each of the slow methods.
        let program = [b"MZ", &noise[..20_000].repeat(9)[..]].concat();
        let words: Vec<u8> = (0..60_000)
            .flat_map(|_| {
                let list = ["one ", "three ", "seven ", "eleven, ", "and "];
                list[random.below(5)].bytes()
            })
            .collect();
        for (data, effort, smaller) in [
            (&noise[..], Effort::Thorough, false),
            (&text, Effort::Fast, true),
            (&text[..700_000], Effort::Thorough, true),
            (&text, Effort::None, false),
            (&program, Effort::Thorough, true),
            (&words, Effort::Thorough, true),
            (&[], Effort::Thorough, false),
            (b"x", Effort::Fast, false),
        ] {
            let (payload, _dir) = store(data, effort)?;
            assert_eq!(payload.original, data.len() as u64);
            assert_eq!(payload.size < data.len() as u64, smaller);
            let size = payload.size;
            let mut stored = Vec::new();
            payload.into_reader().read_to_end(&mut stored)?;
            assert_eq!(stored.len() as u64, size);
            let (name, restored) = restore(&stored)?;
            assert_eq!(name.as_deref(), Some("name.bin"));
            assert!(restored == data);
        }
        Ok(())
    }

    #[test]
    fn a_wrong_size_is_noticed() -> Result<()> {
        for effort in [Effort::Fast, Effort::Thorough] {
            let (payload, _dir) = store(&[7; 90_000], effort)?;
            let mut stored = Vec::new();
            payload.into_reader().read_to_end(&mut stored)?;
            assert!(restore(&stored).is_ok());
            // The size is at the end of this field.
            for change in [1, 255] {
                let mut wrong = stored.clone();
                wrong[21] = wrong[21].wrapping_add(change);
                assert!(restore(&wrong).is_err());
            }
            assert!(restore(&stored[..stored.len() - 3]).is_err());
        }
        Ok(())
    }
}
