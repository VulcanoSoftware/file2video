//! The regular video format: the bytes of the file are the pixels.
//!
//! H.264 has a kind of macroblock that contains its 16x16 pixels as they are
//! (I_PCM). A video made of only those needs no video encoder. It is less than
//! one percent larger than the pixels, every pixel comes back exactly as it was
//! written, and there is nothing to calculate for the reader either. This
//! module writes and reads that video itself, without FFmpeg.
//!
//! Every frame starts with a small header, so one damaged header or repeated
//! frame does no harm. Everything after it is scrambled, because long runs of
//! zeros would need escape bytes in the video stream.

use crate::avc::{Bits, Headers, Kind, SIDE, escape, unescape};
use crate::crypto::Sealer;
use crate::format::{CRYPTO_SIZE, ECC_SIZE, Layout, validate_resolution};
use crate::online::checksum;
use crate::video::{Prefetch, Progress};
use crate::{ecc, mp4};
use anyhow::{Context, Result};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;
use std::path::Path;
use tempfile::NamedTempFile;

const MAGIC: &[u8; 6] = b"F2VRAW";
const HEADER: usize = 24;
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

/// "The pixels follow", up to the next whole byte.
const RAW_BLOCK: [u8; 2] = [0x0d, 0x00];
/// The bytes of a macroblock.
const BLOCK: usize = SIDE * SIDE * 3 / 2;

/// The start of a frame, including the `RAW_BLOCK` of its first macroblock.
fn opening(frame: u32) -> Vec<u8> {
    Bits::default()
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
        .bytes
}

/// Calls `copy` for every line of every macroblock, with its place in the
/// macroblocks behind each other and its place in the picture.
fn each_line(width: usize, height: usize, mut copy: impl FnMut(Range<usize>, Range<usize>)) {
    let luma = width * height;
    for row in 0..height / SIDE {
        for column in 0..width / SIDE {
            let block = (row * (width / SIDE) + column) * (BLOCK + RAW_BLOCK.len());
            for y in 0..SIDE {
                let at = (row * SIDE + y) * width + column * SIDE;
                let from = block + y * SIDE;
                copy(from..from + SIDE, at..at + SIDE);
            }
            let half = SIDE / 2;
            for y in 0..2 * half {
                // Blue, and then red.
                let plane = luma + y / half * (luma / 4);
                let at = plane + (row * half + y % half) * (width / 2) + column * half;
                let from = block + SIDE * SIDE + y * half;
                copy(from..from + half, at..at + half);
            }
        }
    }
}

/// Turns the pixels of a frame into a frame of an MP4 file.
fn compose(image: &[u8], width: usize, height: usize, frame: u32, out: &mut Vec<u8>) {
    let opening = opening(frame);
    let blocks = image.len() / BLOCK;
    let mut plain =
        vec![0; opening.len() + blocks * (BLOCK + RAW_BLOCK.len()) - RAW_BLOCK.len() + 1];
    let (start, rest) = plain.split_at_mut(opening.len());
    start.copy_from_slice(&opening);
    each_line(width, height, |from, at| {
        rest[from].copy_from_slice(&image[at])
    });
    for block in 1..blocks {
        let at = block * (BLOCK + RAW_BLOCK.len());
        rest[at - RAW_BLOCK.len()..at].copy_from_slice(&RAW_BLOCK);
    }
    plain[opening.len() + rest_length(blocks)] = 0x80;
    out.clear();
    out.reserve(plain.len() + plain.len() / 128 + 64);
    out.extend_from_slice(&[0, 0, 0, 0, 0x65]);
    escape(&plain, &mut 0, out);
    let length = out.len() as u32 - 4;
    out[..4].copy_from_slice(&length.to_be_bytes());
}

/// Undoes `compose`. Damage only changes the pixels where it is.
fn take_apart(coded: &[u8], width: usize, height: usize, frame: u32, image: &mut [u8]) {
    let mut plain = Vec::with_capacity(coded.len());
    unescape(coded, &mut plain);
    let start = opening(frame).len();
    // Missing bytes become zeros.
    plain.resize(start + rest_length(image.len() / BLOCK), 0);
    let rest = &plain[start..];
    each_line(width, height, |from, at| {
        image[at].copy_from_slice(&rest[from])
    });
}

/// The length of the macroblocks behind each other.
fn rest_length(blocks: usize) -> usize {
    blocks * (BLOCK + RAW_BLOCK.len()) - RAW_BLOCK.len()
}

/// A source of bytes that starts with a header, which is only known when all
/// bytes were read. Until then it gives zeros.
pub trait LateHeader: Read + Send {
    fn finish(self) -> Result<[u8; CRYPTO_SIZE]>;
}

impl<R: Read + Send> LateHeader for Sealer<R> {
    fn finish(self) -> Result<[u8; CRYPTO_SIZE]> {
        Ok(Sealer::finish(self)?.bytes())
    }
}

/// Writes the Reed-Solomon stream as a video.
pub fn encode(
    (width, height): (usize, usize),
    fps: u8,
    parity: usize,
    layout: Layout,
    dir: &Path,
    mut stream: impl LateHeader,
) -> Result<NamedTempFile> {
    let tmp = tempfile::Builder::new()
        .prefix(".file2video-")
        .tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))?;
    crate::details::writes(tmp.path());
    let file = tmp.as_file();
    let video = mp4::Video { width, height, fps };
    mp4::check(&video)?;
    let kilobits = width * height / (SIDE * SIDE) * usize::from(fps) * 386 * 8 / 1000;
    let headers = Headers::new(Kind::Raw, width, height, fps, kilobits);
    let total = frames(layout.words, width, height);
    let mut end = mp4::first_offset(
        &video,
        mp4::Codec::H264(&headers),
        usize::try_from(total)?,
        0,
    );
    let mut samples = Vec::with_capacity(usize::try_from(total)?);

    let mut progress = Progress::new("Encode", total);
    let capacity = capacity(width, height);
    // As many frames at once as fit in the processor's caches.
    let batch = ((8 << 20) / capacity).clamp(1, 64);
    let mut images = vec![vec![0; HEADER + capacity]; batch];
    let mut composed = vec![Vec::new(); batch];
    let (mut frame, mut filled, mut done) = (0u32, 0, 0);
    let prepare = |image: &mut [u8], frame: u32, out: &mut Vec<u8>| {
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
    };
    // The first frame contains the header, so it is made again at the end.
    let mut first = Vec::new();
    let mut write = |images: &mut [Vec<u8>]| -> Result<()> {
        if frame == 0 {
            first.clone_from(&images[0]);
        }
        images
            .par_iter_mut()
            .zip(&mut composed)
            .enumerate()
            .for_each(|(index, (image, out))| prepare(image, frame + index as u32, out));
        let composed = &composed[..images.len()];
        let places: Vec<u64> = composed
            .iter()
            .map(|out| {
                let offset = end;
                let size = out.len() as u32;
                samples.push(mp4::Sample { offset, size });
                end += u64::from(size);
                offset
            })
            .collect();
        composed
            .par_iter()
            .zip(places)
            .try_for_each(|(out, offset)| mp4::write_at(file, out, offset))
            .context("could not write the video (check free disk space)")?;
        done += (capacity * images.len()) as u64;
        frame += images.len() as u32;
        progress.update(u64::from(frame), done)?;
        Ok(())
    };
    let codec = ecc::Codec::new(parity);
    let start = layout.ecc_header(parity);
    let length = ECC_SIZE as u64 + layout.encrypted;
    codec.encode(start.as_slice().chain(&mut stream), length, |mut data| {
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

    let header = stream.finish()?;
    let mut rest = &header[..];
    let mut skip = ECC_SIZE;
    for word in first[HEADER..].as_chunks_mut::<{ ecc::WORD }>().0 {
        let count = rest.len().min(ecc::WORD - parity - skip);
        word[skip..][..count].copy_from_slice(&rest[..count]);
        codec.protect(word);
        rest = &rest[count..];
        skip = 0;
        if rest.is_empty() {
            break;
        }
    }
    let mut out = Vec::new();
    prepare(&mut first, 0, &mut out);
    let sample = &mut samples[0];
    if out.len() > sample.size as usize {
        // It has more escape bytes now, so it goes to the end of the file.
        sample.offset = end;
        end += out.len() as u64;
    }
    sample.size = out.len() as u32;
    mp4::write_at(file, &out, sample.offset)
        .context("could not write the video (check free disk space)")?;
    mp4::finish(file, &video, mp4::Codec::H264(&headers), &samples, &[], end)?;
    Ok(tmp)
}

/// Where the pictures of a video come from.
pub enum Pictures {
    /// FFmpeg, which reads every kind of video.
    Pipe(Prefetch),
    /// The MP4 file itself.
    File(Frames),
}

/// Reads the pictures from an MP4 file that `encode` or FFmpeg wrote.
pub struct Frames {
    file: File,
    index: mp4::Index,
    /// The number of the frame that must be read next.
    at: usize,
    ready: VecDeque<Vec<u8>>,
    spare: Vec<Vec<u8>>,
}

impl Frames {
    /// `None` for files that need FFmpeg.
    pub fn open(path: &Path) -> Result<Option<Self>> {
        // FFmpeg cannot read it either, so there is no reason to look for it.
        let file = crate::payload::open_file(path).map_err(|error| {
            let gone = error.kind() == io::ErrorKind::NotFound;
            let problem = if gone { "find" } else { "read" };
            anyhow::Error::new(error).context(format!("could not {problem} {}", path.display()))
        })?;
        Ok(Self::of(file))
    }

    fn of(file: File) -> Option<Self> {
        let index = mp4::Index::read(&file)?;
        let (width, height) = (index.width, index.height);
        let possible = !index.vp9
            && validate_resolution(width, height).is_ok()
            && dimensions(width, height) == (width, height)
            // Pixels that were stored as they are take a lot of space.
            && index.samples.iter().take(3).all(|sample| {
                (width * height * 3 / 2..width * height * 2).contains(&(sample.size as usize))
            });
        possible.then_some(Self {
            file,
            index,
            at: 0,
            ready: VecDeque::new(),
            spare: Vec::new(),
        })
    }

    pub fn size(&self) -> (usize, usize) {
        (self.index.width, self.index.height)
    }

    fn fill(&mut self) -> io::Result<()> {
        let (width, height) = self.size();
        let length = width * height * 3 / 2;
        let count = ((16 << 20) / length).clamp(1, 64);
        let samples = &self.index.samples[self.at..];
        let samples = &samples[..samples.len().min(count)];
        if samples.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.spare.resize_with(samples.len(), Vec::new);
        self.spare
            .par_iter_mut()
            .zip(samples)
            .enumerate()
            .try_for_each(|(index, (image, sample))| -> io::Result<()> {
                // Frames are a little larger than their pixels; anything else
                // is damage.
                let size = (sample.size as usize).min(2 * length);
                let mut coded = vec![0; size];
                mp4::read_at(&self.file, &mut coded, sample.offset)?;
                image.resize(length, 0);
                // Damage to the length or the type leaves the usual place.
                let part = mp4::picture(&coded, 5).unwrap_or(4..size);
                let data = coded.get(part.start + 1..part.end).unwrap_or_default();
                take_apart(data, width, height, (self.at + index) as u32, image);
                Ok(())
            })?;
        self.at += samples.len();
        self.ready.extend(self.spare.drain(..));
        Ok(())
    }
}

impl Pictures {
    fn read(&mut self, image: &mut Vec<u8>) -> io::Result<()> {
        match self {
            Self::Pipe(pipe) => pipe.read_exact(image),
            Self::File(frames) => {
                if frames.ready.is_empty() {
                    frames.fill()?;
                }
                if let Some(next) = frames.ready.pop_front() {
                    frames.spare.push(std::mem::replace(image, next));
                }
                Ok(())
            }
        }
    }
}

/// Gives the bytes of the Reed-Solomon stream back.
pub struct Reader {
    pipe: Pictures,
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
    /// Reads the video without FFmpeg; `None` when that is not possible.
    pub fn open_file(path: &Path) -> Result<Option<Self>> {
        let Some(frames) = Frames::open(path)? else {
            return Ok(None);
        };
        let (width, height) = frames.size();
        Self::open(Pictures::File(frames), width, height)
    }

    /// `None` when the video has another format.
    pub fn open(mut pipe: Pictures, width: usize, height: usize) -> Result<Option<Self>> {
        if validate_resolution(width, height).is_err()
            || dimensions(width, height) != (width, height)
        {
            return Ok(None);
        }
        let mut waiting = VecDeque::new();
        // The header of a few frames may be damaged.
        while waiting.len() < 3 {
            let mut image = vec![0; width * height * 3 / 2];
            if pipe.read(&mut image).is_err() {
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
                None => self.pipe.read(&mut self.image)?,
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
    fn frames_are_taken_apart_again() {
        let (width, height) = (64, 48);
        let mut random = crate::ldpc::Random::new(9);
        for limit in [2, 256] {
            let image: Vec<u8> = (0..width * height * 3 / 2)
                .map(|_| random.below(limit) as u8)
                .collect();
            for frame in 0..2 {
                let mut out = Vec::new();
                compose(&image, width, height, frame, &mut out);
                let mut again = vec![1; image.len()];
                take_apart(&out[5..], width, height, frame, &mut again);
                assert!(again == image);
                // The end of a frame that was cut off is black.
                take_apart(&out[5..out.len() / 2], width, height, frame, &mut again);
                assert!(again != image && again[..16] == image[..16]);
            }
        }
    }
}
