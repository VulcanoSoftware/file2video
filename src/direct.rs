//! The regular video format: the bytes of the file are the pixels.
//!
//! H.264 has a kind of macroblock that contains its 16x16 pixels as they are
//! (I_PCM). A video made of only those needs no video encoder. It is less than
//! one percent larger than the pixels, every pixel comes back exactly as it was
//! written, and there is nothing to calculate for the reader either. This
//! module writes that video stream itself; FFmpeg only puts it in an MP4 file.
//!
//! Every frame starts with a small header, so one damaged header or repeated
//! frame does no harm. Everything after it is scrambled, because long runs of
//! zeros would need escape bytes in the video stream.

use crate::ecc;
use crate::format::{ECC_SIZE, Layout, validate_resolution};
use crate::online::checksum;
use crate::video::{Prefetch, Progress, Tools, local_path};
use anyhow::{Context, Result};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::Stdio;
use tempfile::NamedTempFile;

const MAGIC: &[u8; 6] = b"F2VRAW";
const HEADER: usize = 24;
/// Luma pixels along the side of a macroblock.
const SIDE: usize = 16;
/// Bytes that are scrambled at once.
const PART: usize = 1 << 16;
/// Reed-Solomon parity symbols. Nothing is lost in a healthy video, so these
/// only repair damage to the file itself.
pub const PARITY: usize = 4;

/// The size of the video, in whole macroblocks.
pub fn dimensions(width: usize, height: usize) -> (usize, usize) {
    (width.next_multiple_of(SIDE), height.next_multiple_of(SIDE))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Header {
    parity: u8,
    words: u32,
    frame: u32,
}

impl Header {
    fn write(self, out: &mut [u8]) {
        out[..6].copy_from_slice(MAGIC);
        out[6] = 1;
        out[7] = self.parity;
        out[8..12].copy_from_slice(&self.words.to_be_bytes());
        out[12..16].copy_from_slice(&self.frame.to_be_bytes());
        out[16..20].fill(0);
        let sum = checksum(&out[..20]);
        out[20..24].copy_from_slice(&sum.to_be_bytes());
    }

    fn parse(data: &[u8]) -> Option<Self> {
        let number =
            |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let header = Self {
            parity: data[7],
            words: number(8),
            frame: number(12),
        };
        (data[..6] == *MAGIC
            && data[6] == 1
            && checksum(&data[..20]) == number(20)
            && (1..=127).contains(&header.parity)
            && header.words > 0)
            .then_some(header)
    }
}

/// Bytes of the Reed-Solomon stream per frame.
fn capacity(width: usize, height: usize) -> usize {
    width * height * 3 / 2 - HEADER
}

pub fn frames(words: u32, width: usize, height: usize) -> u64 {
    (u64::from(words) * ecc::WORD as u64).div_ceil(capacity(width, height) as u64)
}

/// About how large the MP4 file becomes.
pub fn video_bytes(frames: u64, width: usize, height: usize) -> u64 {
    let blocks = width * height / (SIDE * SIDE);
    frames * (blocks * 386 + 24) as u64 + 1000
}

/// Makes the data of a frame look random, or undoes that.
/// `part` counts pieces of `PART` bytes.
fn scramble(data: &mut [u8], frame: u32, part: u32) {
    let mix = |index: usize| {
        // SplitMix64, which has a separate result for every index.
        let state = (u64::from(frame) << 32 | u64::from(part) << 16 | index as u64).wrapping_add(1);
        let z = state.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)).to_le_bytes()
    };
    let (words, rest) = data.as_chunks_mut::<8>();
    let last = words.len();
    for (index, word) in words.iter_mut().enumerate() {
        *word = (u64::from_ne_bytes(*word) ^ u64::from_ne_bytes(mix(index))).to_ne_bytes();
    }
    for (byte, noise) in rest.iter_mut().zip(mix(last)) {
        *byte ^= noise;
    }
}

/// Writes numbers of a few bits, as H.264 headers have them.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: usize,
}

impl Bits {
    fn put(mut self, value: u32, count: u32) -> Self {
        for shift in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().expect("just added") |=
                ((value >> shift & 1) as u8) << (7 - self.used % 8);
            self.used += 1;
        }
        self
    }

    /// An Exp-Golomb code: small numbers take few bits.
    fn golomb(self, value: u32) -> Self {
        let length = (value + 1).ilog2();
        self.put(0, length).put(value + 1, length + 1)
    }

    /// The end of a header.
    fn finish(self) -> Vec<u8> {
        self.put(1, 1).bytes
    }
}

const START: [u8; 4] = [0, 0, 0, 1];
/// "The pixels follow", up to the next whole byte.
const RAW_BLOCK: [u8; 2] = [0x0d, 0x00];

/// The lowest H.264 level that allows this video, times ten.
fn level(width: usize, height: usize, fps: u8) -> u32 {
    /// Level, macroblocks per second, macroblocks per frame, kbit/s.
    const LEVELS: [(u32, usize, usize, usize); 14] = [
        (21, 19_800, 792, 4_000),
        (22, 20_250, 1_620, 4_000),
        (30, 40_500, 1_620, 10_000),
        (31, 108_000, 3_600, 14_000),
        (32, 216_000, 5_120, 20_000),
        (40, 245_760, 8_192, 20_000),
        (41, 245_760, 8_192, 50_000),
        (42, 522_240, 8_704, 50_000),
        (50, 589_824, 22_080, 135_000),
        (51, 983_040, 36_864, 240_000),
        (52, 2_073_600, 36_864, 240_000),
        (60, 4_177_920, 139_264, 240_000),
        (61, 8_355_840, 139_264, 480_000),
        (62, 16_711_680, 139_264, 800_000),
    ];
    let blocks = width * height / (SIDE * SIDE);
    let rate = blocks * usize::from(fps);
    let kilobits = rate * 386 * 8 / 1000;
    LEVELS
        .into_iter()
        .find(|level| rate <= level.1 && blocks <= level.2 && kilobits <= level.3)
        .map_or(62, |level| level.0)
}

/// What a player must know before the first frame.
fn parameters(width: usize, height: usize, fps: u8) -> Vec<u8> {
    let sequence = Bits::default()
        // Constrained Baseline, which every player has.
        .put(66, 8)
        .put(0xc0, 8)
        .put(level(width, height, fps), 8)
        .golomb(0)
        .golomb(0) // frame numbers have 4 bits
        .golomb(2) // frames are shown in the order of the file
        .golomb(1)
        .put(0, 1)
        .golomb((width / SIDE - 1) as u32)
        .golomb((height / SIDE - 1) as u32)
        .put(0b110, 3)
        // The frame rate, which is counted in half frames.
        .put(0b10_0001, 6)
        .put(1, 32)
        .put(2 * u32::from(fps), 32)
        .put(0b1000, 4)
        // Frames can be shown as soon as they are read.
        .put(0b11, 2)
        .golomb(0)
        .golomb(0)
        .golomb(0)
        .golomb(0)
        .golomb(0)
        .golomb(1)
        .finish();
    let picture = Bits::default()
        .golomb(0)
        .golomb(0)
        .put(0, 2)
        .golomb(0)
        .golomb(0)
        .golomb(0)
        .put(0, 3)
        .golomb(0)
        .golomb(0)
        .golomb(0)
        .put(0b100, 3) // frames say whether to smooth the edges of blocks
        .finish();
    let mut out = Vec::new();
    for (kind, unit) in [(0x67, sequence), (0x68, picture)] {
        out.extend_from_slice(&START);
        out.push(kind);
        escape(&unit, &mut 0, &mut out);
    }
    out
}

/// Copies `data`, and breaks up what looks like the start of a new unit.
/// `zeros` counts the zeros at the end of what was written before.
fn escape(data: &[u8], zeros: &mut usize, out: &mut Vec<u8>) {
    let mut from = 0;
    let mut at = 0;
    while at < data.len() {
        if *zeros == 0 {
            // Zeros are rare, so look for the next one first.
            match data[at..].iter().position(|&byte| byte == 0) {
                Some(next) => at += next + 1,
                None => break,
            }
            *zeros = 1;
            continue;
        }
        if *zeros >= 2 && data[at] <= 3 {
            out.extend_from_slice(&data[from..at]);
            out.push(3);
            from = at;
            *zeros = 0;
        }
        *zeros = if data[at] == 0 { *zeros + 1 } else { 0 };
        at += 1;
    }
    out.extend_from_slice(&data[from..]);
}

/// Turns the pixels of a frame into H.264.
fn compose(image: &[u8], width: usize, height: usize, frame: u32, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(image.len() + image.len() / 128 + 64);
    out.extend_from_slice(&START);
    out.push(0x65);
    let start = Bits::default()
        .golomb(0)
        .golomb(7) // only blocks that stand on their own
        .golomb(0)
        .put(0, 4)
        .golomb(frame & 1) // neighbouring key frames differ in this
        .put(0, 2)
        .golomb(0)
        .golomb(1) // no smoothing
        // This is `RAW_BLOCK` again, but not at the start of a byte.
        .golomb(25)
        .bytes;
    let (luma, chroma) = image.split_at(width * height);
    let (blue, red) = chroma.split_at(chroma.len() / 2);
    let mut zeros = 0;
    escape(&start, &mut zeros, out);
    let mut block = [0; SIDE * SIDE * 3 / 2];
    for row in 0..height / SIDE {
        for column in 0..width / SIDE {
            if (row, column) != (0, 0) {
                escape(&RAW_BLOCK, &mut zeros, out);
            }
            let (large, small) = block.split_at_mut(SIDE * SIDE);
            for (y, line) in large.as_chunks_mut::<SIDE>().0.iter_mut().enumerate() {
                let at = (row * SIDE + y) * width + column * SIDE;
                line.copy_from_slice(&luma[at..at + SIDE]);
            }
            let (first, second) = small.split_at_mut(SIDE * SIDE / 4);
            for (plane, block) in [(blue, first), (red, second)] {
                for (y, line) in block
                    .as_chunks_mut::<{ SIDE / 2 }>()
                    .0
                    .iter_mut()
                    .enumerate()
                {
                    let at = (row * SIDE / 2 + y) * width / 2 + column * SIDE / 2;
                    line.copy_from_slice(&plane[at..at + SIDE / 2]);
                }
            }
            escape(&block, &mut zeros, out);
        }
    }
    out.push(0x80);
}

/// Writes the Reed-Solomon stream as a video.
pub fn encode<R: Read + Send>(
    tools: &Tools,
    (width, height): (usize, usize),
    fps: u8,
    parity: usize,
    layout: Layout,
    dir: &Path,
    stream: R,
) -> Result<NamedTempFile> {
    let tmp = tempfile::Builder::new()
        .prefix(".file2video-")
        .tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))?;
    let mut cmd = tools.command();
    cmd.args(["-y", "-f", "h264", "-framerate", &fps.to_string()])
        .args(["-i", "pipe:0", "-c", "copy", "-f", "mp4"])
        .arg(local_path(tmp.path()))
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    let mut process = tools.spawn(cmd)?;
    let mut pipe = process.child.stdin.take().context("missing FFmpeg stdin")?;
    let started = pipe.write_all(&parameters(width, height, fps));
    let total = frames(layout.words, width, height);
    let mut progress = Progress::new("Encode", total);
    let capacity = capacity(width, height);
    // As many frames at once as fit in the processor's caches.
    let batch = ((8 << 20) / capacity).clamp(1, 64);
    let mut images = vec![vec![0; HEADER + capacity]; batch];
    let mut composed = vec![Vec::new(); batch];
    let (mut frame, mut filled, mut done) = (0u32, 0, 0);
    let mut write = |images: &mut [Vec<u8>]| -> Result<()> {
        images
            .par_iter_mut()
            .zip(&mut composed)
            .enumerate()
            .for_each(|(index, (image, out))| {
                let frame = frame + index as u32;
                let header = Header {
                    parity: parity as u8,
                    words: layout.words,
                    frame,
                };
                header.write(&mut image[..HEADER]);
                for (data, part) in image[HEADER..].chunks_mut(PART).zip(0..) {
                    scramble(data, frame, part);
                }
                compose(image, width, height, frame, out);
            });
        for out in &composed[..images.len()] {
            pipe.write_all(out)
                .context("could not send a frame to FFmpeg")?;
            done += capacity as u64;
        }
        frame += images.len() as u32;
        progress.update(u64::from(frame), done)?;
        Ok(())
    };
    let outcome = (|| -> Result<()> {
        started.context("could not send the video header to FFmpeg")?;
        let codec = ecc::Codec::new(parity);
        let start = layout.ecc_header(parity);
        let length = ECC_SIZE as u64 + layout.encrypted;
        codec.encode(start.as_slice().chain(stream), length, |mut data| {
            while !data.is_empty() {
                let at = filled % capacity;
                let count = data.len().min(capacity - at);
                let image = &mut images[filled / capacity];
                image[HEADER + at..][..count].copy_from_slice(&data[..count]);
                data = &data[count..];
                filled += count;
                if filled == batch * capacity {
                    write(&mut images)?;
                    filled = 0;
                }
            }
            Ok(())
        })?;
        if filled > 0 {
            let used = filled.div_ceil(capacity);
            if filled % capacity > 0 {
                images[used - 1][HEADER + filled % capacity..].fill(0);
            }
            write(&mut images[..used])?;
        }
        Ok(())
    })();
    drop(pipe);
    if let Err(error) = outcome {
        return Err(process.explain(error));
    }
    process.finish()?;
    Ok(tmp)
}

/// Gives the bytes of the Reed-Solomon stream back.
pub struct Reader {
    pipe: Prefetch,
    header: Header,
    image: Vec<u8>,
    pos: usize,
    /// The number of the frame that comes next.
    frame: u32,
    /// Frames that were read to find the header.
    waiting: VecDeque<Vec<u8>>,
    bytes: u64,
    progress: Progress,
}

impl Reader {
    /// `None` when the video has another format.
    pub fn open(mut pipe: Prefetch, width: usize, height: usize) -> Result<Option<Self>> {
        if validate_resolution(width, height).is_err()
            || dimensions(width, height) != (width, height)
        {
            return Ok(None);
        }
        let mut waiting = VecDeque::new();
        // The header of a few frames may be damaged.
        while waiting.len() < 3 {
            let mut image = vec![0; width * height * 3 / 2];
            if pipe.read_exact(&mut image).is_err() {
                break;
            }
            let header = Header::parse(&image);
            waiting.push_back(image);
            if let Some(header) = header {
                return Ok(Some(Self {
                    pipe,
                    image: Vec::new(),
                    pos: 0,
                    frame: 0,
                    waiting,
                    bytes: 0,
                    progress: Progress::new("Decode", frames(header.words, width, height)),
                    header,
                }));
            }
        }
        Ok(None)
    }

    pub fn parity(&self) -> usize {
        usize::from(self.header.parity)
    }

    pub fn words(&self) -> u64 {
        u64::from(self.header.words)
    }

    fn next(&mut self) -> io::Result<()> {
        loop {
            match self.waiting.pop_front() {
                Some(image) => self.image = image,
                None => self.pipe.read_exact(&mut self.image)?,
            }
            // A frame with a damaged header is probably the next one.
            let number = Header::parse(&self.image)
                .filter(|header| header.words == self.header.words)
                .map_or(self.frame, |header| header.frame);
            if number > self.frame {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("video frames {} to {} are missing", self.frame, number - 1),
                ));
            }
            if number == self.frame {
                break;
            }
        }
        self.pos = HEADER;
        let frame = self.frame;
        self.image[HEADER..]
            .par_chunks_mut(PART)
            .enumerate()
            .for_each(|(part, data)| scramble(data, frame, part as u32));
        self.frame += 1;
        self.bytes += (self.image.len() - HEADER) as u64;
        self.progress.update(u64::from(self.frame), self.bytes)
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos == self.image.len() {
            self.next()?;
        }
        let count = out.len().min(self.image.len() - self.pos);
        out[..count].copy_from_slice(&self.image[self.pos..][..count]);
        self.pos += count;
        Ok(count)
    }
}

impl ecc::Reread for Reader {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_can_be_undone() {
        let mut random = crate::ldpc::Random::new(3);
        for length in 0..400 {
            // Mostly small numbers, so that every rare case occurs.
            let data: Vec<u8> = (0..length).map(|_| random.below(5) as u8).collect();
            let (mut zeros, mut out) = (0, Vec::new());
            for part in data.chunks(7) {
                escape(part, &mut zeros, &mut out);
            }
            let mut plain = Vec::new();
            let mut zeros = 0;
            for &byte in &out {
                if zeros == 2 && byte == 3 {
                    zeros = 0;
                    continue;
                }
                assert!(zeros < 2 || byte > 3);
                zeros = if byte == 0 { zeros + 1 } else { 0 };
                plain.push(byte);
            }
            assert_eq!(plain, data);
        }
    }

    #[test]
    fn scrambling_is_undone_by_doing_it_again() {
        for length in [0, 1, 7, 8, 9, 1000] {
            let mut data = vec![7; length];
            scramble(&mut data, 3, 0);
            assert!(length < 8 || data != vec![7; length]);
            scramble(&mut data, 3, 0);
            assert_eq!(data, vec![7; length]);
        }
    }

    #[test]
    fn headers_are_read_back_and_damage_is_noticed() {
        let header = Header {
            parity: 4,
            words: 1234,
            frame: 56,
        };
        let mut data = [0; HEADER];
        header.write(&mut data);
        assert_eq!(Header::parse(&data), Some(header));
        for bit in 0..HEADER * 8 {
            data[bit / 8] ^= 1 << (bit % 8);
            assert_eq!(Header::parse(&data), None);
            data[bit / 8] ^= 1 << (bit % 8);
        }
    }

    #[test]
    fn levels_grow_with_the_video() {
        assert_eq!(level(256, 256, 30), 41);
        assert_eq!(level(256, 256, 5), 21);
        assert_eq!(level(1920, 1088, 30), 62);
    }
}
