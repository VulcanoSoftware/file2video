//! What goes into the video: the name of the file and its contents, made
//! smaller when that helps.

use crate::format::{self, Metadata, Method, Part, SMALL};
use crate::look;
use crate::package::{self, Package, Unpacker};
use crate::photos;
use crate::video::size_text;
use anyhow::{Context, Result, ensure};
use liblzma::read::XzDecoder;
use liblzma::stream::{Check, Filters, LzmaOptions, Stream};
use liblzma::write::XzEncoder;
use ppmd_rust::{Ppmd7Decoder, Ppmd7Encoder};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

/// Files must become at least this much smaller; less is not worth the time.
pub const WORTH: f64 = 0.97;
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

/// The file to store, or a part of it.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub path: &'a Path,
    /// The files, when there are several or when the path is a folder.
    pub package: Option<&'a Arc<Package>>,
    /// With the size of the part.
    pub part: Option<(Part, u64)>,
}

impl<'a> From<&'a Path> for Source<'a> {
    fn from(path: &'a Path) -> Self {
        Self {
            path,
            package: None,
            part: None,
        }
    }
}

impl Source<'_> {
    /// The size of everything, also when this is a part of it.
    pub fn total(&self) -> Result<u64> {
        match self.package {
            Some(package) => Ok(package.size),
            None => file_size(self.path),
        }
    }

    /// The size, and something that changes when the files change.
    pub fn state(&self) -> Result<(u64, u128)> {
        if let Some(package) = self.package {
            return Ok((package.size, package.state()?));
        }
        let modified = fs::metadata(self.path)?
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        Ok((self.total()?, modified.map_or(0, |age| age.as_nanos())))
    }

    /// What comes before the contents.
    pub fn metadata(&self) -> Result<Vec<u8>> {
        let name = match self.package {
            Some(package) => Path::new(&package.name),
            None => self.path,
        };
        let part = self.part.map(|(part, _)| part);
        let mut metadata = format::metadata(name, self.size()?, part.as_ref())?;
        if self.package.is_some() {
            format::mark_package(&mut metadata);
        }
        Ok(metadata)
    }

    /// Roughly how small it becomes, as a part of its size.
    pub fn estimate(&self, photos: bool) -> Result<f64> {
        let mut piece = self.open()?;
        let size = piece.length;
        let part = estimate(&mut piece, size)?;
        let photos = if photos { self.photos()? } else { Vec::new() };
        if !photos::is_worth_it(&photos, size) {
            return Ok(part);
        }
        let bytes: u64 = photos.iter().map(|photo| photo.end - photo.start).sum();
        // A strange photo can also become smaller in the usual way.
        Ok((part - (1.0 - photos::RATIO) * bytes as f64 / size as f64).max(0.0))
    }

    /// Where the whole photos are.
    fn photos(&self) -> Result<Vec<Range<u64>>> {
        let size = self.size()?;
        let start = self.part.map_or(0, |(part, _)| part.offset);
        Ok(match self.package {
            Some(package) => package.photos(start..start + size),
            None => {
                let name = self.path.file_name().and_then(|name| name.to_str());
                let whole = size == self.total()? && photos::is_photo(name.unwrap_or(""), size);
                Vec::from_iter(whole.then_some(0..size))
            }
        })
    }

    /// The hash of the bytes themselves.
    pub fn digest(&self) -> Result<[u8; 32]> {
        let mut hash = Sha256::new();
        let mut piece = self.open()?;
        let mut left = piece.length;
        let mut buffer = vec![0; 1 << 20];
        while left > 0 {
            crate::worker::check()?;
            let count = left.min(buffer.len() as u64) as usize;
            piece
                .read_exact(&mut buffer[..count])
                .context("could not read input file (it may have shrunk)")?;
            hash.update(&buffer[..count]);
            left -= count as u64;
        }
        Ok(hash.finalize().into())
    }

    pub fn size(&self) -> Result<u64> {
        let size = self.total()?;
        let Some((part, length)) = self.part else {
            return Ok(size);
        };
        ensure!(size == part.total, "the input file changed");
        Ok(length)
    }

    fn open(&self) -> Result<Piece> {
        let length = self.size()?;
        let file = match self.package {
            Some(package) => Body::Package(package::Reader::new(package.clone())),
            None => Body::File(File::open(self.path)?),
        };
        // Without a part, a file that grows in the meantime must be noticed.
        let (start, end) = match self.part {
            Some((part, length)) => (part.offset, part.offset + length),
            None => (0, u64::MAX),
        };
        let mut piece = Piece {
            file,
            start,
            end,
            at: start,
            length,
        };
        piece.rewind()?;
        Ok(piece)
    }
}

enum Body {
    File(File),
    Package(package::Reader),
}

impl Read for Body {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.read(out),
            Self::Package(reader) => reader.read(out),
        }
    }
}

impl Seek for Body {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Self::File(file) => file.seek(to),
            Self::Package(reader) => reader.seek(to),
        }
    }
}

/// A piece of an open file, which reads as if it is a file.
struct Piece {
    file: Body,
    start: u64,
    end: u64,
    at: u64,
    length: u64,
}

impl Read for Piece {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let room = (self.end - self.at).min(out.len() as u64) as usize;
        let count = self.file.read(&mut out[..room])?;
        self.at += count as u64;
        Ok(count)
    }
}

impl Seek for Piece {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(to) => Some(to),
            SeekFrom::Current(by) => (self.at - self.start).checked_add_signed(by),
            SeekFrom::End(by) => self.length.checked_add_signed(by),
        };
        let at = to.and_then(|to| self.start.checked_add(to));
        let at = at
            .filter(|&at| at <= self.end)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "outside of the part"))?;
        self.file.seek(SeekFrom::Start(at))?;
        self.at = at;
        Ok(at - self.start)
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
    /// Whether the photos were made smaller before that.
    pub photos: bool,
    metadata: Vec<u8>,
    contents: Contents,
}

enum Contents {
    Plain(Piece),
    Packed(File),
}

impl Read for Contents {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(piece) => piece.read(out),
            Self::Packed(file) => file.read(out),
        }
    }
}

/// How a file of `original` bytes is in the video.
pub fn stored_text(size: u64, original: u64, method: Method, photos: bool) -> String {
    let with = match (method, photos) {
        (Method::Stored, false) => return "the file itself, without compression".to_owned(),
        (Method::Stored, true) => "Lepton for photos".to_owned(),
        (method, true) => format!("Lepton for photos and {}", method.name()),
        (method, false) => method.name().to_owned(),
    };
    format!(
        "{}, {:.0}% of the file, compressed with {with}",
        size_text(size),
        100.0 * size as f64 / original.max(1) as f64,
    )
}

/// The size of the file at `path`, which must be an ordinary file.
pub fn file_size(path: &Path) -> Result<u64> {
    let metadata = fs::metadata(path)?;
    ensure!(metadata.is_file(), "input must be a regular file");
    Ok(metadata.len())
}

/// Opens an ordinary file. A pipe with its name would wait for somebody who
/// writes in it, so that is refused instead.
pub fn open_file(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("this is not a regular file"));
    }
    Ok(file)
}

/// Roughly how small the file becomes, as a part of its size.
pub fn estimate(file: &mut (impl Read + Seek), size: u64) -> Result<f64> {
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
    pub fn open(source: Source, effort: Effort, photos: bool, dir: &Path) -> Result<Self> {
        let mut contents = source.open()?;
        let original = contents.length;
        let mut metadata = source.metadata()?;
        let photos = match photos && effort != Effort::None {
            true => source.photos()?,
            false => Vec::new(),
        };
        let mut smaller_photos = false;
        if photos::is_worth_it(&photos, original) {
            crate::details::step("Making the photos smaller");
            let packed = photos::pack(&mut contents, original, &photos, dir)?;
            let size = packed.metadata()?.len();
            if (size as f64) < original as f64 * WORTH {
                eprintln!(
                    "Made the photos smaller without changing them: from {} to {}.",
                    size_text(original),
                    size_text(size)
                );
                format::mark_photos(&mut metadata, size);
                contents = Piece {
                    file: Body::File(packed),
                    start: 0,
                    end: size,
                    at: 0,
                    length: size,
                };
                smaller_photos = true;
            }
            contents.rewind()?;
        }
        let before = contents.length;
        let mut stored = before;
        let mut chosen = Method::Stored;
        let mut smaller = None;
        if effort != Effort::None && estimate(&mut contents, before)? < WORTH {
            crate::details::step("Compressing the file");
            let (mut packed, method) = if effort == Effort::Thorough && before <= SMALL {
                squeeze(&mut contents, before, dir)?
            } else {
                let packed = compress(&mut contents, before, effort, dir)?;
                (packed, Method::Zstandard)
            };
            let size = packed.metadata()?.len();
            if (size as f64) < before as f64 * WORTH {
                eprintln!(
                    "Compressed the file from {} to {} first.",
                    size_text(before),
                    size_text(size)
                );
                packed.rewind()?;
                smaller = Some(packed);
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
            photos: smaller_photos,
            metadata,
            contents: smaller.map_or(Contents::Plain(contents), Contents::Packed),
        })
    }

    pub fn into_reader(self) -> impl Read + Send {
        io::Cursor::new(self.metadata).chain(self.contents)
    }
}

fn compress(file: &mut impl Read, size: u64, effort: Effort, dir: &Path) -> Result<File> {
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
fn squeeze(file: &mut impl Read, size: u64, dir: &Path) -> Result<(File, Method)> {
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
fn expand(packed: &[u8], method: Method, size: u64, file: &mut Target) -> Result<()> {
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

/// What happens to the bytes that come out of a video.
pub enum Target {
    File(File),
    /// They only have to be readable.
    Nothing,
    /// They must be the same as this.
    Compare(Original),
    /// Several files.
    Package(Box<Unpacker>),
    /// Somebody looks at the file, and nothing is written.
    Look(look::Shared),
    /// Makes the photos whole again for one of the others.
    Photos(Box<photos::Unpack>),
}

/// The file that a video was made of.
pub struct Original {
    source: Whole,
    /// Once it is known which part of the file is in the video.
    piece: Option<Piece>,
    buffer: Vec<u8>,
    /// Bytes that may differ: the dates of files that were copied.
    loose: Range<u64>,
}

/// Keeps what a `Source` refers to.
enum Whole {
    File(PathBuf),
    Package(PathBuf, Arc<Package>),
}

impl Whole {
    fn source(&self, part: Option<(Part, u64)>) -> Source<'_> {
        let (path, package) = match self {
            Self::File(path) => (path, None),
            Self::Package(path, package) => (path, Some(package)),
        };
        Source {
            path,
            package,
            part,
        }
    }
}

/// The message when a video contains something else.
pub const DIFFERENT: &str = "the video does not contain the same bytes as the file";

impl Original {
    pub fn new(source: Source) -> Self {
        let path = source.path.to_owned();
        Self {
            loose: source.package.map_or(0..0, |package| package.extras()),
            source: match source.package {
                Some(package) => Whole::Package(path, package.clone()),
                None => Whole::File(path),
            },
            piece: None,
            buffer: Vec::new(),
        }
    }

    fn place(&mut self, metadata: &Metadata) -> Result<()> {
        let part = metadata.part.map(|part| (part, metadata.original));
        let total = part.map_or(metadata.original, |(part, _)| part.total);
        let source = self.source.source(part);
        ensure!(
            source.package.is_some() == metadata.package && source.total()? == total,
            DIFFERENT
        );
        self.piece = Some(source.open()?);
        Ok(())
    }

    /// Whether these are the next bytes.
    fn is_next(&mut self, data: &[u8]) -> io::Result<bool> {
        self.buffer.resize(data.len(), 0);
        let Some(piece) = &mut self.piece else {
            return Ok(false);
        };
        let from = piece.at;
        match piece.read_exact(&mut self.buffer) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            result => result?,
        }
        let place = |at: u64| (at.saturating_sub(from) as usize).min(data.len());
        let loose = place(self.loose.start)..place(self.loose.end);
        self.buffer[loose.clone()].copy_from_slice(&data[loose]);
        Ok(self.buffer == data)
    }

    /// Whether there is nothing left to compare.
    fn is_done(&mut self) -> io::Result<bool> {
        match &mut self.piece {
            Some(piece) => Ok(piece.read(&mut [0])? == 0),
            None => Ok(false),
        }
    }
}

impl Write for Target {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.write_all(data)?,
            Self::Nothing => {}
            Self::Compare(original) => {
                if !original.is_next(data)? {
                    return Err(io::Error::other(DIFFERENT));
                }
            }
            Self::Package(unpacker) => unpacker
                .push(data)
                .map_err(|error| io::Error::other(format!("{error:#}")))?,
            Self::Photos(photos) => photos.push(data)?,
            Self::Look(eye) => look::with(eye, |eye| eye.data(data))
                .map_err(|error| io::Error::other(format!("{error:#}")))?,
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Accepts no more than the promised number of bytes, so that a small video
/// cannot fill the disk.
struct Limited {
    file: Target,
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
    Plain(Target),
    Compressed(Box<zstd::stream::write::Decoder<'static, Limited>>),
    /// Waits until everything is there.
    Small {
        file: Target,
        packed: Vec<u8>,
        method: Method,
        size: u64,
    },
}

/// Looks at the start of the payload. It can refuse the rest, or choose
/// another place for it.
pub type Inspect<'a> = Box<dyn FnMut(&Metadata) -> Result<Option<Target>> + Send + 'a>;

/// What was in a video.
#[derive(Debug, Default)]
pub struct Finished {
    pub name: Option<String>,
    pub part: Option<Part>,
    pub package: bool,
    /// The only file that somebody wanted from a package.
    pub single: Option<PathBuf>,
}

/// Writes the file again from what was in the video.
pub struct Restorer<'a> {
    /// Until the first bytes arrived.
    file: Option<Target>,
    output: Option<Output>,
    /// The size of the payload.
    size: u64,
    inspect: Inspect<'a>,
    done: Finished,
    /// The bytes are not checked yet. A wrong password or damage explains
    /// better what is wrong than what these bytes cause, so wait with this.
    problem: Option<anyhow::Error>,
}

impl<'a> Restorer<'a> {
    pub fn new(file: Target, size: u64, inspect: Inspect<'a>) -> Self {
        Self {
            file: Some(file),
            output: None,
            size,
            inspect,
            done: Finished::default(),
            problem: None,
        }
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() || self.problem.is_some() {
            return Ok(());
        }
        let mut data = data;
        if let Some(mut file) = self.file.take() {
            let parsed = format::parse_metadata(data, self.size).and_then(|metadata| {
                if let Target::Compare(original) = &mut file {
                    original.place(&metadata)?;
                }
                Ok(metadata)
            });
            match parsed {
                Ok(metadata) => {
                    data = &data[metadata.offset..];
                    if let Some(other) = (self.inspect)(&metadata)? {
                        file = other;
                    }
                    self.done.name = metadata.name.map(str::to_owned);
                    self.done.part = metadata.part;
                    self.done.package = metadata.package;
                    crate::details::set_bytes(metadata.original);
                    let show = |name: &str, value: &str| {
                        crate::details::fact(crate::details::Group::Contents, name, value)
                    };
                    show("File", &crate::details::exact_size(metadata.original));
                    show(
                        "Stored as",
                        &stored_text(
                            self.size,
                            metadata.original,
                            metadata.method,
                            metadata.photos.is_some(),
                        ),
                    );
                    if metadata.photos.is_some() {
                        let photos = photos::Unpack::new(file, metadata.original);
                        file = Target::Photos(Box::new(photos));
                    }
                    let size = metadata.unpacked();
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
            Some(Output::Plain(file)) => {
                if let Err(error) = file.write_all(data) {
                    if !matches!(file, Target::File(_)) && !is_final(&error) {
                        self.problem = Some(error.into());
                        return Ok(());
                    }
                    if is_final(&error) {
                        return Err(error.into());
                    }
                    return Err(error).context("could not write the file (check free disk space)");
                }
            }
            Some(Output::Compressed(decoder)) => {
                if let Err(error) = decoder.write_all(data) {
                    ensure!(!is_final(&error), "{error}");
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

    /// Only call this for bytes that were checked.
    pub fn finish(mut self) -> Result<Finished> {
        if let Some(problem) = self.problem {
            return Err(problem);
        }
        let target = match self.output {
            Some(Output::Compressed(mut decoder)) => {
                decoder.flush().context("could not decompress the file")?;
                ensure!(
                    decoder.get_ref().left == 0,
                    "the file in the video is not complete"
                );
                Some(decoder.into_inner().file)
            }
            Some(Output::Small {
                mut file,
                packed,
                method,
                size,
            }) => {
                expand(&packed, method, size, &mut file)?;
                Some(file)
            }
            Some(Output::Plain(file)) => Some(file),
            None => self.file,
        };
        let target = match target {
            Some(Target::Photos(photos)) => Some(photos.finish()?),
            other => other,
        };
        match target {
            Some(Target::Compare(mut original)) => ensure!(original.is_done()?, DIFFERENT),
            Some(Target::Package(unpacker)) => self.done.single = unpacker.finish()?,
            _ => {}
        }
        Ok(self.done)
    }
}

/// Whether it is certain what is wrong, whatever the bytes are.
fn is_final(error: &io::Error) -> bool {
    let text = error.to_string();
    text.contains("free disk space") || text.contains(package::NOT_THERE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(data: &[u8], effort: Effort) -> Result<(Payload, tempfile::TempDir)> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("name.bin");
        fs::write(&path, data)?;
        Ok((
            Payload::open(path.as_path().into(), effort, true, dir.path())?,
            dir,
        ))
    }

    fn restore(stored: &[u8]) -> Result<(Option<String>, Vec<u8>)> {
        let mut file = tempfile::tempfile()?;
        let mut restorer = Restorer::new(
            Target::File(file.try_clone()?),
            stored.len() as u64,
            Box::new(|_| Ok(None)),
        );
        restorer.write(&stored[..stored.len().min(4000)])?;
        restorer.write(&stored[stored.len().min(4000)..])?;
        let name = restorer.finish()?.name;
        let mut data = Vec::new();
        file.rewind()?;
        file.read_to_end(&mut data)?;
        Ok((name, data))
    }

    #[test]
    fn nothing_becomes_smaller_than_nothing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("a.jpg");
        let mut photo = vec![0; 1 << 20];
        photo[..4].copy_from_slice(&[0xff, 0xd8, 0xff, 0xe0]);
        photo[(1 << 20) - 2..].copy_from_slice(&[0xff, 0xd9]);
        fs::write(&path, photo)?;
        let source = Source::from(path.as_path());
        assert!(!source.photos()?.is_empty());
        let part = source.estimate(true)?;
        assert!((0.0..0.1).contains(&part), "{part}");
        Ok(())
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
    fn a_part_is_stored_and_compared_with_the_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("name.txt");
        let mut data = b"all kinds of words, ".repeat(9000);
        data[100_000..100_005].copy_from_slice(b"HELLO");
        fs::write(&path, &data)?;
        let part = Part {
            set: [1; 16],
            index: 1,
            count: 2,
            offset: 90_000,
            total: data.len() as u64,
        };
        let source = Source {
            path: &path,
            package: None,
            part: Some((part, 90_000)),
        };
        for effort in [Effort::None, Effort::Fast, Effort::Thorough] {
            fs::write(&path, &data)?;
            let mut stored = Vec::new();
            let payload = Payload::open(source, effort, true, dir.path())?;
            payload.into_reader().read_to_end(&mut stored)?;
            let check = |path: &Path| -> Result<Option<Part>> {
                let target = Target::Compare(Original::new(path.into()));
                let mut restorer =
                    Restorer::new(target, stored.len() as u64, Box::new(|_| Ok(None)));
                restorer.write(&stored)?;
                Ok(restorer.finish()?.part)
            };
            assert_eq!(check(&path)?, Some(part));
            let mut changed = data.clone();
            changed[179_999] ^= 1;
            fs::write(&path, &changed)?;
            let error = check(&path).unwrap_err();
            assert!(format!("{error:#}").contains(DIFFERENT), "{error:#}");
            fs::write(&path, &data[..179_999])?;
            assert!(check(&path).is_err());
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
