//! The layer for videos that websites compress again, such as YouTube.
//!
//! A website gives every second of video a fixed number of bits. So this
//! layer writes little per second, and in the form that costs a video encoder
//! the fewest bits: the longest waves of every 8x8 block, one bit per wave, in
//! a pattern that stays the same for several frames. The decoder adds up what
//! it reads in all those frames, weighs every bit by how certain it is, and
//! repairs the rest with the code in `ldpc.rs`.
//!
//! One pattern is a *picture*. Every picture contains a header that is
//! repeated many times and has the number of the picture, so lost, repeated or
//! extra frames do no harm. Eight pictures form a group, and every code block
//! is spread over a whole group: losing one picture is harmless too.
//!
//! The data lies over a background video, or over plain grey, which holds much
//! more. The background moves on together with the pattern, about twice per
//! second: a picture that stands still costs a website almost no bits, and
//! that is what lets the pattern survive. Sites also make smaller versions;
//! the reader scales those back.

use crate::avc::{self, Headers, Kind, Repeater};
use crate::details::Watch;
use crate::format::{Layout, filler, validate_resolution};
use crate::journal::Journal;
use crate::lattice::{AREA, BLOCK, Waves, measure_block, middle, modulate_block, round};
use crate::ldpc::{BLOCK_BITS, Code, DATA_BYTES, LANES, Lanes, Random};
use crate::overlay::{self, Aim, Economy, Shape};
use crate::sections::{Ordered, Section, Signals};
use crate::sites::Sites;
use crate::stealth::Background;
use crate::video::{Encoder, Prefetch, Process, Progress, Take, Tools, local_path};
use crate::vp9::{self, Ends, Quality};
use crate::{ecc, format, mp4};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use tempfile::NamedTempFile;

/// Pictures that share their code blocks.
const GROUP: usize = 8;
const HEADER_BYTES: usize = 24;
const HEADER_BITS: usize = HEADER_BYTES * 8;
/// How often a picture repeats every bit of its header.
const COPIES: usize = 14;
const CHIPS: usize = HEADER_BITS * COPIES;
/// The header only uses the waves that every video has.
const HEADER_WAVES: usize = 3;
const VERSION: u8 = 1;
/// Waves per block. These five are the first ones in the order of VP9. That
/// matters: with a gap, or with an end one place earlier, VP9 takes the same
/// chance for a value that is always there as for one that never is, which
/// costs up to four bits per block.
pub const WAVES: u8 = 5;
const MOST: usize = WAVES as usize;
/// The default strength of the pattern.
pub const INTENSITY: u8 = 40;
/// Interval width of a wave per unit of intensity.
const STEP: f32 = 7.5;
/// Reed-Solomon parity symbols, for the rare block that stays broken.
pub const PARITY: u8 = 16;
/// The quality of the video before the website compresses it.
pub const CRF: u8 = 32;
pub const FAST_CRF: u8 = 28;
/// The H.264 quantiser for the usual intensity over grey.
const QUALITY: f32 = 46.0;
/// The heights (or widths, for upright video) that websites use. A video of
/// another size would come back in one of these.
pub const SIDES: [usize; 6] = [360, 480, 720, 1080, 1440, 2160];
/// The usual number of frames per second.
pub const FPS: u8 = 30;
/// Videos that take more seconds get larger pictures: up to 1080p, and up to
/// 2160p. The sound and the background then take fewer bytes as well, but
/// the largest sizes have to be downloaded in one of those.
pub const LONG: [u64; 2] = [600, 3600];
/// The shortest side of the largest pictures.
pub const LARGEST: usize = 2160;
/// The longest video that YouTube accepts, in seconds.
pub const LONGEST: u64 = 12 * 3600;
/// The quality of the sound, which websites encode again as well.
const SOUND: &str = "64k";
/// Frames that are searched for the start of the data.
const SEARCH: usize = 48;
const FIRST: usize = 4;

/// What every picture says about the video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    pub width: usize,
    pub height: usize,
    /// Over grey instead of over a video.
    pub plain: bool,
    /// Waves per block that hold data.
    pub waves: u8,
    pub intensity: u8,
    /// Frames per picture.
    pub hold: u8,
    pub parity: u8,
    /// Reed-Solomon codewords in the video.
    pub words: u32,
}

/// CRC-32.
pub fn checksum(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |sum, &byte| {
        (0..8).fold(sum ^ u32::from(byte), |sum, _| {
            sum >> 1 ^ (0xedb8_8320 & (sum & 1).wrapping_neg())
        })
    })
}

/// About how much larger a video is than what is in it, at most. `h264` is
/// about what is in the video, and `encoder` about whether a video encoder
/// makes that over grey, which it does far worse than we do.
pub fn growth(plain: bool, h264: bool, encoder: bool) -> f64 {
    match (plain, h264) {
        (true, _) if encoder => 12.0,
        (true, false) => 2.4,
        (true, true) => 4.8,
        (false, false) => 4.0,
        // The most that was measured.
        (false, true) => 28.0,
    }
}

impl Header {
    fn write(&self, picture: u32) -> [u8; HEADER_BYTES] {
        let mut out = [0; HEADER_BYTES];
        out[..2].copy_from_slice(b"FO");
        out[2] = VERSION;
        out[3] = match (self.plain, usize::from(self.waves)) {
            (true, _) => 1,
            (false, HEADER_WAVES) => 0,
            (false, _) => 2,
        };
        out[4] = self.intensity;
        out[5] = self.hold;
        out[6..8].copy_from_slice(&(self.width as u16).to_be_bytes());
        out[8..10].copy_from_slice(&(self.height as u16).to_be_bytes());
        out[10] = self.parity;
        out[12..16].copy_from_slice(&self.words.to_be_bytes());
        out[16..20].copy_from_slice(&picture.to_be_bytes());
        let sum = checksum(&out[..20]);
        out[20..].copy_from_slice(&sum.to_be_bytes());
        out
    }

    fn parse(data: &[u8; HEADER_BYTES]) -> Option<(Self, u32)> {
        let number =
            |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let side = |at: usize| usize::from(u16::from_be_bytes([data[at], data[at + 1]]));
        let header = Self {
            width: side(6),
            height: side(8),
            plain: data[3] == 1,
            // Older versions used fewer over a video.
            waves: if data[3] == 0 {
                HEADER_WAVES as u8
            } else {
                WAVES
            },
            intensity: data[4],
            hold: data[5],
            parity: data[10],
            words: number(12),
        };
        let valid = data[..3] == [b'F', b'O', VERSION]
            && data[3] <= 2
            && checksum(&data[..20]) == number(20)
            && header.intensity > 0
            && (1..=127).contains(&header.parity)
            && header.words > 0
            && validate_resolution(header.width, header.height).is_ok()
            && header.fits();
        valid.then_some((header, number(16)))
    }

    fn waves(&self) -> usize {
        usize::from(self.waves)
    }

    /// The darkest that a background may be, and how far from white it stays.
    /// Closer to the end of the range a block has no room for its waves, and
    /// then it takes extra values that make it lighter or darker anyway.
    fn level(&self) -> u8 {
        (self.step() / 4.0).min(80.0) as u8
    }

    fn blocks(&self) -> usize {
        (self.width / BLOCK) * (self.height / BLOCK)
    }

    fn step(&self) -> f32 {
        STEP * f32::from(self.intensity)
    }

    /// Bits of a picture next to the header.
    fn picture_bits(&self) -> usize {
        self.blocks() * self.waves() - CHIPS
    }

    /// Whether at least one code block fits in a group.
    fn fits(&self) -> bool {
        self.blocks() * HEADER_WAVES >= 2 * CHIPS
    }

    fn group_blocks(&self) -> usize {
        self.picture_bits() * GROUP / BLOCK_BITS
    }

    fn group_bytes(&self) -> usize {
        self.group_blocks() * DATA_BYTES
    }

    fn stream_bytes(&self) -> u64 {
        u64::from(self.words) * ecc::WORD as u64
    }

    pub fn pictures(&self) -> u64 {
        self.stream_bytes().div_ceil(self.group_bytes() as u64) * GROUP as u64
    }

    pub fn frames(&self) -> u64 {
        self.pictures() * u64::from(self.hold)
    }

    pub fn protected(&self) -> u64 {
        format::ECC_SIZE as u64 + self.stream_bytes()
    }

    /// Makes the pictures not larger than `largest`, and otherwise larger until the video is not `LONG`, or their
    /// shortest side is `largest`.
    pub fn shorten(&mut self, fps: u8, largest: usize) {
        // More than the website shows is only work.
        if self.width.min(self.height) > largest {
            (self.width, self.height) = scaled(self.width, self.height, largest);
        }
        for side in SIDES.into_iter().filter(|&side| side <= largest) {
            let long = LONG[usize::from(side > 1080)] * u64::from(fps);
            if self.frames() > long && side > self.width.min(self.height) {
                (self.width, self.height) = scaled(self.width, self.height, side);
            }
        }
    }

    /// How many bytes of a file fit in a video that these websites accept, when
    /// it is `growth` times as large as the file.
    pub fn room_on(self, sites: Sites, fps: u8, largest: Option<usize>, growth: f64) -> u64 {
        // A little less than what is allowed.
        let seconds = sites.longest().min(LONGEST) - 600;
        let data = |parity: u8| f64::from(255 - parity);
        let parity = data(PARITY) / data(self.parity.max(PARITY));
        let grown = growth * parity * 1.25;
        let bytes = (sites.largest() as f64 / grown) as u64;
        self.room(fps, largest, seconds).min(bytes)
    }

    /// How many bytes of a file certainly fit in a video of `seconds`.
    pub fn room(mut self, fps: u8, largest: Option<usize>, seconds: u64) -> u64 {
        // A video this long gets the largest pictures.
        self.words = u32::MAX;
        if let Some(largest) = largest {
            self.shorten(fps, largest);
        }
        let pictures = seconds * u64::from(fps) / u64::from(self.hold);
        let bytes = pictures / GROUP as u64 * self.group_bytes() as u64;
        let words = bytes / ecc::WORD as u64;
        let extra = format::ECC_SIZE + format::CRYPTO_SIZE + format::META_SIZE + format::MAX_NAME;
        (words * (ecc::WORD as u64 - u64::from(self.parity))).saturating_sub(extra as u64 + 100)
    }

    /// The video for a file of `size` bytes, when nothing is chosen.
    pub fn usual(size: u64, plain: bool) -> Result<Self> {
        let layout = Layout::compact(size + format::CRYPTO_SIZE as u64, usize::from(PARITY))?;
        let mut header = Self {
            width: 1920,
            height: 1080,
            plain,
            waves: WAVES,
            intensity: strength(INTENSITY, plain),
            hold: hold(FPS, plain),
            parity: PARITY,
            words: layout.words,
        };
        header.shorten(FPS, LARGEST);
        Ok(header)
    }

    pub fn check(&self) -> Result<()> {
        validate_resolution(self.width, self.height)?;
        ensure!(
            self.fits(),
            "{}x{} is too small for --online; use 640x360 or larger",
            self.width,
            self.height
        );
        Ok(())
    }
}

/// The intensity of every wave. Five waves over a video are as visible as the
/// three of older versions when each is a little weaker.
pub fn strength(intensity: u8, plain: bool) -> u8 {
    if plain {
        intensity
    } else {
        (f32::from(intensity) * 0.8).round().max(1.0) as u8
    }
}

/// The intensity that somebody chose for a video, which `strength` makes
/// weaker again.
pub fn chosen(header: &Header) -> u8 {
    if header.plain || header.waves != WAVES {
        header.intensity
    } else {
        (f32::from(header.intensity) / 0.8).round() as u8
    }
}

/// How many frames a picture lasts. Longer survives a lower bitrate, and takes
/// hardly more bytes.
pub fn hold(fps: u8, plain: bool) -> u8 {
    let seconds = if plain { 0.267 } else { 0.467 };
    (f64::from(fps) * seconds).round().max(1.0) as u8
}

/// The size for a video of `width` x `height`: one that websites keep.
pub fn standard_size(width: usize, height: usize) -> (usize, usize) {
    let short = width.min(height);
    let side = SIDES
        .into_iter()
        .rev()
        .find(|&side| side <= short)
        .unwrap_or(SIDES[0]);
    scaled(width, height, side)
}

/// Whether `detect` can find this size back after a website changed it.
pub fn is_standard(width: usize, height: usize) -> bool {
    standard_size(width, height) == (width, height)
}

/// The size with the same shape and a short side of `side`.
fn scaled(width: usize, height: usize, side: usize) -> (usize, usize) {
    let (long, short) = (width.max(height) as f64, width.min(height) as f64);
    let ratio = [16.0 / 9.0, 4.0 / 3.0]
        .into_iter()
        .find(|ratio| (long / short / ratio - 1.0).abs() < 0.012)
        .unwrap_or(long / short);
    let long = (side as f64 * ratio / 2.0).round() as usize * 2;
    if width >= height {
        (long, side)
    } else {
        (side, long)
    }
}

/// Where everything is in a picture.
struct Map {
    /// The places of the header bits, all copies one after the other, as
    /// (block, wave), and whether the bit is flipped there.
    header: Vec<(u32, u8, bool)>,
    /// Waves in a picture.
    size: usize,
    /// The place in the group of every bit of the code blocks, counted in
    /// waves from the first picture.
    order: Vec<u32>,
}

/// Patterns that hide the structure of the data from the eye and the encoder.
fn flips(seed: u32) -> impl Iterator<Item = bool> {
    let mut random = Random::new(seed);
    std::iter::repeat_with(move || random.next() >> 31 == 1)
}

fn header_places(blocks: usize) -> Vec<(u32, u8, bool)> {
    let mut places: Vec<u32> = (0..(blocks * HEADER_WAVES) as u32).collect();
    Random::new(0x1d87_2b41).shuffle(&mut places);
    let waves = HEADER_WAVES as u32;
    places[..CHIPS]
        .iter()
        .zip(flips(0x6c07_8965))
        .map(|(place, flip)| (place / waves, (place % waves) as u8, flip))
        .collect()
}

impl Map {
    fn new(header: &Header) -> Self {
        let places = header_places(header.blocks());
        let waves = header.waves();
        let mut free = vec![true; header.blocks() * waves];
        for &(block, wave, _) in &places {
            free[block as usize * waves + usize::from(wave)] = false;
        }
        let data: Vec<u32> = (0..free.len() as u32)
            .filter(|&place| free[place as usize])
            .collect();
        let mut order: Vec<u32> = (0..(data.len() * GROUP) as u32).collect();
        Random::new(0x5bd1_e995).shuffle(&mut order);
        order.truncate(header.group_blocks() * BLOCK_BITS);
        let size = free.len() as u32;
        for place in &mut order {
            let (picture, at) = (*place / data.len() as u32, *place as usize % data.len());
            *place = picture * size + data[at];
        }
        Self {
            header: places,
            size: free.len(),
            order,
        }
    }
}

/// Bits of all pictures of one group, ready to be drawn.
fn draw_group(header: &Header, map: &Map, code: &Code, first: u32, data: &[u8]) -> Vec<Vec<u8>> {
    let mut bits = vec![0; header.group_blocks() * BLOCK_BITS];
    bits.par_chunks_mut(BLOCK_BITS)
        .zip(data.par_chunks(DATA_BYTES))
        .for_each(|(bits, data)| code.encode(data, bits));
    // Unused places also get noise, so that every picture looks the same.
    let mut pictures = vec![0; GROUP * map.size];
    pictures
        .par_chunks_mut(map.size)
        .enumerate()
        .for_each(|(index, picture)| {
            for (bit, noise) in picture.iter_mut().zip(flips(0x7f4a_7c15 ^ index as u32)) {
                *bit = u8::from(noise);
            }
        });
    for ((bit, &place), flip) in bits.iter().zip(&map.order).zip(flips(0x9e37_79b9)) {
        pictures[place as usize] = bit ^ u8::from(flip);
    }
    for (index, picture) in (first..).zip(pictures.chunks_exact_mut(map.size)) {
        let text = header.write(index);
        for (chip, &(block, wave, flip)) in map.header.iter().enumerate() {
            let bit = chip % HEADER_BITS;
            let value = text[bit / 8] >> (7 - bit % 8) & 1;
            picture[block as usize * header.waves() + usize::from(wave)] = value ^ u8::from(flip);
        }
    }
    pictures
        .chunks_exact(map.size)
        .map(<[u8]>::to_vec)
        .collect()
}

/// Draws a picture over a frame.
fn draw(header: &Header, bits: &[u8], image: &mut [u8]) {
    let (width, waves) = (header.width, header.waves());
    let columns = width / BLOCK;
    let (step, plain) = (header.step(), header.plain);
    let shapes = Waves::new(1, waves);
    image[..width * (header.height / BLOCK) * BLOCK]
        .par_chunks_mut(width * BLOCK)
        .zip(bits.par_chunks(columns * waves))
        .for_each(|(strip, bits)| {
            for (column, bits) in bits.chunks_exact(waves).enumerate() {
                // Over a video the waves may overshoot a little: moving the
                // brightness of the block would cost more than that.
                let slack = if plain { f32::INFINITY } else { step / 16.0 };
                let place = (width, column * BLOCK);
                modulate_block(strip, place, shapes, (step, slack), |values| {
                    for (value, &bit) in values.iter_mut().zip(bits) {
                        *value = if plain {
                            0.5 - f32::from(bit)
                        } else {
                            middle(*value, bit == 1)
                        };
                    }
                });
            }
        });
}

/// How certain a value is a zero (positive) or a one (negative).
fn certainty(value: f32, plain: bool) -> f32 {
    if plain {
        (2.0 * value).clamp(-2.0, 2.0)
    } else {
        // The sine of half a turn per step, within 0.1%. The standard library
        // calculates one at a time; this handles several at once.
        let turn = value - 2.0 * round(value / 2.0) as f32;
        let curve = 4.0 * turn * (1.0 - turn.abs());
        curve * (0.775 + 0.225 * curve.abs())
    }
}

/// How much to trust one kind of wave in one frame, from the average of `error`.
fn weight(error: f32, plain: bool) -> f32 {
    if plain {
        // The average squared distance to the value that was written.
        2.0 / error.max(0.02)
    } else {
        // The average squared certainty: 1 without noise, 1/2 for only noise.
        -4.0 / (2.0 * error - 1.0).clamp(0.01, 0.97).ln()
    }
}

/// The waves of a frame in pixels, block by block.
fn measure(image: &[u8], width: usize, height: usize, waves: usize, out: &mut Vec<f32>) {
    let columns = width / BLOCK;
    let rows = height / BLOCK;
    let shapes = Waves::new(1, waves);
    out.resize(columns * rows * waves, 0.0);
    image[..width * rows * BLOCK]
        .par_chunks(width * BLOCK)
        .zip(out.par_chunks_mut(columns * waves))
        .for_each(|(strip, out)| {
            for (column, out) in out.chunks_exact_mut(waves).enumerate() {
                measure_block(strip, (width, column * BLOCK), shapes, out);
            }
        });
}

/// Turns the waves of a frame into weighted certainties.
fn weigh(values: &mut [f32], waves: usize, step: f32, plain: bool) {
    const PART: usize = 1 << 12;
    let mut errors = values
        .par_chunks_mut(PART * waves)
        .map(|values| {
            let mut errors = [0.0; MOST];
            for values in values.chunks_exact_mut(waves) {
                for (value, error) in values.iter_mut().zip(&mut errors) {
                    *value = certainty(*value / step, plain);
                    *error += if plain {
                        (value.abs() - 1.0) * (value.abs() - 1.0)
                    } else {
                        *value * *value
                    };
                }
            }
            errors
        })
        .reduce(
            || [0.0; MOST],
            |a, b| std::array::from_fn(|wave| a[wave] + b[wave]),
        );
    let blocks = (values.len() / waves) as f32;
    for error in &mut errors {
        *error = weight(*error / blocks, plain);
    }
    values.par_chunks_mut(PART * waves).for_each(|values| {
        for values in values.chunks_exact_mut(waves) {
            for (value, weight) in values.iter_mut().zip(errors) {
                *value *= weight;
            }
        }
    });
}

/// Adds up the copies of the header.
fn header_bits(chips: impl Iterator<Item = f32>) -> [f32; HEADER_BITS] {
    let mut bits = [0.0; HEADER_BITS];
    for (chip, value) in chips.enumerate() {
        bits[chip % HEADER_BITS] += value;
    }
    bits
}

fn parse_bits(bits: &[f32; HEADER_BITS]) -> Option<(Header, u32)> {
    let mut data = [0; HEADER_BYTES];
    for (byte, bits) in data.iter_mut().zip(bits.as_chunks::<8>().0) {
        *byte = bits
            .iter()
            .fold(0, |byte, &bit| byte << 1 | u8::from(bit < 0.0));
    }
    Header::parse(&data)
}

/// Looks for the layer in the first frames of a video, at the size these have.
fn find(frames: &[u8], width: usize, height: usize) -> Option<Header> {
    let blocks = (width / BLOCK) * (height / BLOCK);
    if blocks * HEADER_WAVES < 2 * CHIPS {
        return None;
    }
    let places = header_places(blocks);
    let mut values = Vec::new();
    // The waves at the places of the header, frame by frame.
    let chips: Vec<Vec<f32>> = frames
        .chunks_exact(width * height)
        .map(|frame| {
            measure(frame, width, height, HEADER_WAVES, &mut values);
            let at = |&(block, wave, _): &(u32, u8, bool)| {
                values[block as usize * HEADER_WAVES + usize::from(wave)]
            };
            places.iter().map(at).collect()
        })
        .collect();
    (1..=50u8)
        .into_par_iter()
        .flat_map(|intensity| [(intensity, false), (intensity, true)])
        .find_map_any(|(intensity, plain)| {
            let step = STEP * f32::from(intensity);
            let frames: Vec<[f32; HEADER_BITS]> = chips
                .iter()
                .map(|chips| {
                    header_bits(chips.iter().zip(&places).map(|(value, place)| {
                        let value = certainty(value / step, plain);
                        if place.2 { -value } else { value }
                    }))
                })
                .collect();
            // A picture lasts several frames; together they are clearer.
            [1, 4, 8].into_iter().find_map(|together| {
                frames
                    .windows(together.min(frames.len().max(1)))
                    .find_map(|frames| {
                        let sum = std::array::from_fn(|bit| frames.iter().map(|f| f[bit]).sum());
                        let (header, _) = parse_bits(&sum)?;
                        let same = (header.width, header.height) == (width, height)
                            && (header.intensity, header.plain) == (intensity, plain);
                        same.then_some(header)
                    })
            })
        })
}

/// Finds out whether a video of `width` x `height` has this layer, also when
/// a website made it smaller or larger. A `quick` look only finds it when the
/// size is still the same and the first frames are clear.
pub fn detect(
    tools: &Tools,
    input: &Path,
    width: usize,
    height: usize,
    quick: bool,
) -> Result<Option<Header>> {
    let mut sizes = vec![(width, height)];
    let (others, count) = if quick {
        (&[][..], FIRST)
    } else {
        (&SIDES[..], SEARCH)
    };
    for &side in others {
        let size = scaled(width, height, side);
        // Very wide videos would become enormous.
        if validate_resolution(size.0, size.1).is_ok() && !sizes.contains(&size) {
            sizes.push(size);
        }
    }
    for (width, height) in sizes {
        crate::worker::check()?;
        let mut process = tools.decode_scaled(input, (width, height), Take::First(count))?;
        let mut pipe = process
            .child
            .stdout
            .take()
            .context("missing FFmpeg stdout")?;
        let mut frames = Vec::new();
        // The first frames are nearly always enough.
        for count in [FIRST, count - FIRST] {
            let length = (count * width * height) as u64;
            pipe.by_ref().take(length).read_to_end(&mut frames)?;
            if let Some(header) = find(&frames, width, height) {
                return Ok(Some(header));
            }
        }
    }
    Ok(None)
}

/// What a frame shows.
enum Frame {
    /// The number of the picture, if there is one, and the weighted
    /// certainties of its waves.
    New(Option<u32>, Vec<f32>),
    /// Exactly the same as the previous frame.
    Same,
    /// All frames of a picture together.
    Several(Shown),
}

/// Measures frames while the reader is busy with the previous ones.
struct Measurer {
    header: Header,
    /// The places of the header bits.
    places: Vec<(u32, u8, bool)>,
    /// The last picture that was found.
    picture: u32,
}

impl Measurer {
    /// Gives every frame to `take`, until that says false. It may fill `spare`
    /// with values that it does not need any more. True at the end of the
    /// video, and false when `take` stopped it.
    fn run(
        mut self,
        mut pipe: impl Read,
        spare: &Receiver<Vec<f32>>,
        mut take: impl FnMut(Frame) -> io::Result<bool>,
    ) -> io::Result<bool> {
        let Header { width, height, .. } = self.header;
        let waves = self.header.waves();
        let mut image = vec![0; width * height];
        let mut previous = Vec::new();
        loop {
            match pipe.read_exact(&mut image) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(true),
                Err(error) => return Err(error),
            }
            // In a video that was not compressed again, most frames are
            // exact copies of the previous one.
            let frame = if image == previous {
                Frame::Same
            } else {
                let mut values = spare.try_recv().unwrap_or_default();
                measure(&image, width, height, waves, &mut values);
                let (step, plain) = (self.header.step(), self.header.plain);
                weigh(&mut values, waves, step, plain);
                let picture = self.identify(&values);
                self.picture = picture.unwrap_or(self.picture);
                previous.resize(image.len(), 0);
                std::mem::swap(&mut image, &mut previous);
                Frame::New(picture, values)
            };
            if !take(frame)? {
                return Ok(false);
            }
        }
    }

    /// Finds out which picture a frame shows.
    fn identify(&self, values: &[f32]) -> Option<u32> {
        let waves = self.header.waves();
        let bits = header_bits(self.places.iter().map(|&(block, wave, flip)| {
            let value = values[block as usize * waves + usize::from(wave)];
            if flip { -value } else { value }
        }));
        let last = self.header.pictures() as u32;
        if let Some((header, picture)) = parse_bits(&bits) {
            return (header == self.header && picture < last).then_some(picture);
        }
        // Damaged, but it is probably one of the next pictures.
        let power: f32 = bits.iter().map(|bit| bit * bit).sum();
        (self.picture..last.min(self.picture + 2 * GROUP as u32))
            .map(|picture| {
                let text = self.header.write(picture);
                let sum: f32 = (0..HEADER_BITS)
                    .map(|bit| {
                        let one = text[bit / 8] >> (7 - bit % 8) & 1 == 1;
                        if one { -bits[bit] } else { bits[bit] }
                    })
                    .sum();
                (sum / power.sqrt().max(f32::MIN_POSITIVE), picture)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            // Six standard deviations of noise.
            .filter(|(score, _)| *score > 6.0)
            .map(|(_, picture)| picture)
    }
}

/// Where the reader gets its frames from.
enum Incoming {
    /// All of them in order, and a way to give the space of the values back.
    Frames(Receiver<io::Result<Frame>>, Sender<Vec<f32>>),
    Sections(Box<Sections>),
}

impl Incoming {
    /// The next frame, or `None` at the end of the video.
    fn next(&mut self) -> Option<io::Result<Frame>> {
        match self {
            // The other side hangs up at the end.
            Self::Frames(frames, _) => frames.recv().ok(),
            Self::Sections(sections) => loop {
                if let Some(shown) = sections.waiting.pop_front() {
                    return Some(Ok(Frame::Several(shown)));
                }
                match sections.ordered.next()? {
                    Ok((complete, shown)) => {
                        sections.complete.push(complete);
                        sections.waiting.extend(shown);
                    }
                    Err(error) => {
                        sections.failed = true;
                        return Some(Err(error));
                    }
                }
            },
        }
    }
}

/// How to read a long video.
pub struct Plan {
    tools: Tools,
    input: PathBuf,
    header: Header,
    /// The places of the header bits.
    places: Vec<(u32, u8, bool)>,
    seconds: f64,
    sections: Vec<Section>,
    jobs: usize,
    /// One of this many frames is enough when the video is not damaged.
    every: u8,
    /// For the pictures of all sections in memory.
    space: Space,
    /// The FFmpegs that are busy, by their number in the system, so that they
    /// can be stopped while something waits for their frames.
    running: Mutex<HashMap<u32, Process>>,
}

/// Which frames are needed when nothing is damaged: in a video that no
/// website changed the others only repeat them.
pub fn every(tools: &Tools, input: &Path, header: &Header) -> u8 {
    if tools.repeats(input, header.hold) {
        header.hold
    } else {
        1
    }
}

/// The frames of one picture in a section.
struct Shown {
    picture: u32,
    values: Vec<f32>,
    frames: u64,
    space: Taken,
}

/// How many pictures may still be added to the memory.
#[derive(Clone)]
struct Space(Arc<AtomicUsize>);

/// Room for one picture, until it is dropped.
struct Taken(Space);

impl Space {
    fn new(pictures: usize) -> Self {
        Self(Arc::new(AtomicUsize::new(pictures)))
    }

    fn take(&self) -> io::Result<Taken> {
        self.0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            })
            .map(|_| Taken(self.clone()))
            .map_err(|_| io::Error::other("the sections need too much memory"))
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        self.0.0.fetch_add(1, Ordering::Relaxed);
    }
}

impl Plan {
    /// A website never gives a perfect copy, but this many frames of a picture
    /// are nearly always enough, and when they are not, the others help.
    const LOOKS: u8 = 2;

    /// `None` when it is better to read the video from start to end.
    pub fn new(tools: &Tools, input: &Path, header: &Header) -> Option<Self> {
        let threads = match tools.threads {
            0 => std::thread::available_parallelism().map_or(1, usize::from),
            threads => threads,
        };
        // Two threads per FFmpeg need less memory than one, and are as fast.
        let threads_each = if threads < 4 { 1 } else { 2 };
        // One more than fits, because they also wait for this program.
        let spare = usize::from(tools.threads == 0);
        if threads < 2 {
            return None;
        }
        let seconds = tools.duration(input)?;
        if seconds < 2.0 * Section::SECONDS {
            return None;
        }
        let sections = tools.sections(input, seconds)?;
        let every = match every(tools, input, header) {
            1 => (header.hold / Self::LOOKS).max(1),
            every => every,
        };
        // The values of a section, and what FFmpeg needs for its frames.
        let picture = header.blocks() * header.waves() * size_of::<f32>();
        let longest = (0..sections.len())
            .map(|at| length(&sections, at, seconds))
            .fold(0.0, f64::max);
        let shown = longest / seconds * header.pictures() as f64;
        let frames = header.width * header.height * 3 / 2 * 24;
        // Half of it, because other programs need some too.
        let memory = crate::space::memory().unwrap_or(2 << 30) as f64 / 2.0;
        let fitting = fitting(memory, picture as f64 * shown, frames as f64);
        let jobs = (threads / threads_each + spare)
            .min(fitting)
            .min(sections.len());
        (jobs > 1).then(|| Self {
            tools: Tools {
                threads: threads_each,
                ..tools.clone()
            },
            input: input.to_owned(),
            header: *header,
            places: header_places(header.blocks()),
            seconds,
            sections,
            jobs,
            every,
            // The pictures may be divided differently than expected.
            space: Space::new(((memory - (jobs * frames) as f64) / picture as f64) as usize),
            running: Mutex::default(),
        })
    }

    /// Stops every FFmpeg. Their readers would wait for the next frame first.
    /// Those also clean up: waiting for that here, with the lock, could take
    /// forever.
    fn kill(&self) {
        for process in self.running().values_mut() {
            let _ = process.child.kill();
        }
    }

    fn running(&self) -> MutexGuard<'_, HashMap<u32, Process>> {
        self.running
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// The picture that should be visible at a time.
    fn picture_at(&self, seconds: f64) -> f64 {
        seconds / self.seconds * self.header.pictures() as f64
    }

    /// Reads one section and adds up the frames of every picture in it.
    fn read(&self, at: usize, every: u8, signals: &Signals) -> io::Result<Vec<Shown>> {
        let section = self.sections[at];
        let size = (self.header.width, self.header.height);
        let mut process = self
            .tools
            .decode_scaled(&self.input, size, Take::Section(section, every))
            .map_err(io::Error::other)?;
        let pipe = process.child.stdout.take();
        let pipe = pipe.ok_or_else(|| io::Error::other("missing FFmpeg stdout"))?;
        let id = process.child.id();
        self.running().insert(id, process);
        // After the insert: whoever stops the work looks there after that.
        let result = if signals.stopped() {
            // Nothing that still writes to it may keep FFmpeg waiting.
            drop(pipe);
            Ok((false, Vec::new()))
        } else {
            self.measure(at, every, pipe, signals)
        };
        // Dropping it stops FFmpeg.
        let process = self.running().remove(&id);
        let (ended, shown) = result?;
        if ended && let Some(process) = process {
            // An FFmpeg that failed may have left out frames.
            process.done()?;
        }
        Ok(shown)
    }

    /// Adds up the frames of every picture that FFmpeg gives, and tells whether
    /// that was until the end.
    fn measure(
        &self,
        at: usize,
        every: u8,
        pipe: impl Read,
        signals: &Signals,
    ) -> io::Result<(bool, Vec<Shown>)> {
        let section = self.sections[at];
        let expected = self.picture_at(section.start.unwrap_or(0.0)) as u32;
        let measurer = Measurer {
            header: self.header,
            places: self.places.clone(),
            picture: expected.saturating_sub(GROUP as u32 / 2),
        };
        let (give, spare) = mpsc::channel();
        let mut shown: Vec<Shown> = Vec::new();
        let mut last = (None, Vec::new());
        let ended = measurer.run(pipe, &spare, |frame| {
            crate::worker::check()?;
            signals.step();
            if let Frame::New(picture, values) = frame {
                let (_, old) = std::mem::replace(&mut last, (picture, values));
                let _ = give.send(old);
            }
            let (Some(picture), values) = &last else {
                return Ok(!signals.stopped());
            };
            let known = shown
                .iter_mut()
                .rev()
                .find(|shown| shown.picture == *picture);
            if let Some(shown) = known {
                add(&mut shown.values, values);
                shown.frames += u64::from(every);
            } else {
                shown.push(Shown {
                    space: self.space.take()?,
                    picture: *picture,
                    values: values.clone(),
                    frames: u64::from(every),
                });
            }
            Ok(!signals.stopped())
        })?;
        Ok((ended, shown))
    }
}

/// How many sections fit in the memory at the same time, when each has this
/// many bytes of values and its FFmpeg needs this many for frames.
fn fitting(memory: f64, values: f64, frames: f64) -> usize {
    /// Besides those that are being read: one that is ready, the one that is
    /// used, and up to three that are read again.
    const OTHERS: f64 = 5.0;
    // Below zero becomes zero.
    ((memory - OTHERS * values) / (values + frames)) as usize
}

/// How long a section is, in a video of this many seconds.
fn length(sections: &[Section], at: usize, seconds: f64) -> f64 {
    let Section { start, length } = sections[at];
    length.unwrap_or(seconds - start.unwrap_or(0.0)).max(0.0)
}

/// A video that is read in sections.
struct Sections {
    plan: Arc<Plan>,
    /// Whether sections that did not start yet are read with all frames.
    full: Arc<AtomicBool>,
    ordered: Ordered<(bool, Vec<Shown>)>,
    /// Whether each section so far was read with all frames.
    complete: Vec<bool>,
    waiting: VecDeque<Shown>,
    /// The last sections that were read again with all frames.
    again: Vec<(usize, Vec<Shown>)>,
    /// Whether a section could not be read.
    failed: bool,
}

impl Drop for Sections {
    fn drop(&mut self) {
        self.ordered.stop();
        self.plan.kill();
    }
}

impl Sections {
    /// Adds up all frames of the pictures from `first` in `group`. False when
    /// that cannot help.
    fn read_again(&mut self, first: u32, group: &mut [f32], size: usize) -> io::Result<bool> {
        /// The times of a website may be a little different.
        const MARGIN: f64 = 1.0;
        let plan = Arc::clone(&self.plan);
        let time = |picture: u32| f64::from(picture) / plan.header.pictures() as f64 * plan.seconds;
        let pictures = first..first + GROUP as u32;
        let from = time(pictures.start) - MARGIN;
        let to = time(pictures.end) + MARGIN;
        let starts = |at: usize| plan.sections[at].start.unwrap_or(0.0);
        let needed: Vec<usize> = (0..plan.sections.len())
            .filter(|&at| {
                starts(at) < to && (at + 1 == plan.sections.len() || starts(at + 1) > from)
            })
            .collect();
        // The pictures of this group do not come from later sections.
        if needed
            .iter()
            .all(|&at| *self.complete.get(at).unwrap_or(&true))
        {
            return Ok(false);
        }
        if !self.full.swap(true, Ordering::Relaxed) {
            crate::log::note(format_args!(
                "Damage at picture {first}: from here on all frames are read"
            ));
        }
        self.again.retain(|(at, _)| needed.contains(at));
        let missing: Vec<usize> = needed
            .into_iter()
            .filter(|at| !self.again.iter().any(|(known, _)| known == at))
            .collect();
        let reader = Arc::clone(&plan);
        let count = missing.len();
        let mut reading = Ordered::new(count, 1, move |piece, signals: &Signals| {
            let at = missing[piece];
            Ok((at, reader.read(at, 1, signals)?))
        });
        while let Some(shown) = reading.next() {
            if shown.is_err() {
                self.failed = true;
                reading.stop();
                plan.kill();
            }
            self.again.push(shown?);
        }
        group
            .par_chunks_mut(1 << 16)
            .for_each(|part| part.fill(0.0));
        for shown in self.again.iter().flat_map(|(_, shown)| shown) {
            if pictures.contains(&shown.picture) {
                let start = (shown.picture - first) as usize * size;
                add(&mut group[start..start + size], &shown.values);
            }
        }
        Ok(true)
    }
}

fn add(sums: &mut [f32], values: &[f32]) {
    const PART: usize = 1 << 14;
    sums.par_chunks_mut(PART)
        .zip(values.par_chunks(PART))
        .for_each(|(sums, values)| {
            for (sum, value) in sums.iter_mut().zip(values) {
                *sum += value;
            }
        });
}

pub struct Reader {
    incoming: Incoming,
    header: Header,
    map: Map,
    code: Code,
    /// The certainties of the pictures of the current group, added up.
    group: Vec<f32>,
    /// Which bits of the code blocks are the other way around.
    flips: Vec<bool>,
    /// The weighted certainties of the last frame, the picture that it shows,
    /// and whether that belongs to the next group.
    values: Vec<f32>,
    /// The room in memory for `values`, when those are from a section.
    space: Option<Taken>,
    picture: Option<u32>,
    ahead: bool,
    first: u32,
    buffer: Vec<u8>,
    pos: usize,
    frames: u64,
    every: u8,
    bytes: u64,
    ended: bool,
    /// Code blocks that could not be repaired.
    broken: u64,
    damage: Damage,
    waiting: Watch,
    repairing: Watch,
    progress: Progress,
}

/// How many bits of the code blocks were wrong or lost.
#[derive(Default)]
struct Damage {
    /// Blocks by the share of wrong bits; see `LIMITS`.
    blocks: [u64; Damage::LIMITS.len() + 1],
    wrong: u64,
    worst: usize,
    /// Blocks that could not be repaired, so nobody knows how wrong they are.
    broken: u64,
}

impl Damage {
    /// Percentages of the bits in a block.
    const LIMITS: [usize; 5] = [0, 1, 2, 4, 6];

    /// Adds a block with this many wrong bits, or one that is lost.
    fn add(&mut self, wrong: Option<usize>) {
        let Some(wrong) = wrong else {
            self.broken += 1;
            return;
        };
        let at = Self::LIMITS
            .iter()
            .position(|limit| wrong * 100 <= limit * BLOCK_BITS)
            .unwrap_or(Self::LIMITS.len());
        self.blocks[at] += 1;
        self.wrong += wrong as u64;
        self.worst = self.worst.max(wrong);
    }

    fn plus(mut self, other: Self) -> Self {
        for (sum, blocks) in self.blocks.iter_mut().zip(other.blocks) {
            *sum += blocks;
        }
        self.wrong += other.wrong;
        self.worst = self.worst.max(other.worst);
        self.broken += other.broken;
        self
    }
}

impl Damage {
    /// For people.
    fn short(&self) -> String {
        let right: u64 = self.blocks.iter().sum();
        if right == 0 {
            return format!("all {} parts are lost", self.broken);
        }
        let share = |wrong: f64| 100.0 * wrong / BLOCK_BITS as f64;
        let mut text = format!(
            "{:.2}% of the bits were wrong, {:.2}% in the worst part; up to about 8% can be repaired",
            share(self.wrong as f64 / right as f64),
            share(self.worst as f64),
        );
        if self.broken > 0 {
            text.push_str(&format!(
                "; {} of {} parts are lost",
                self.broken,
                right + self.broken
            ));
        }
        text
    }
}

impl std::fmt::Display for Damage {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let right: u64 = self.blocks.iter().sum();
        if right == 0 {
            return write!(f, "all {} blocks lost", self.broken);
        }
        let share = |wrong: f64, bits: f64| 100.0 * wrong / bits.max(1.0);
        let bits = BLOCK_BITS as f64;
        write!(
            f,
            "{} of {} blocks lost; in the others {:.2}% of the bits were wrong, {:.2}% in the worst one (about 8% can be repaired). Blocks without errors: {}",
            self.broken,
            right + self.broken,
            share(self.wrong as f64, right as f64 * bits),
            share(self.worst as f64, bits),
            self.blocks[0],
        )?;
        for (limit, blocks) in Self::LIMITS[1..].iter().zip(&self.blocks[1..]) {
            write!(f, ", up to {limit}%: {blocks}")?;
        }
        write!(f, ", more: {}", self.blocks[Self::LIMITS.len()])
    }
}

impl Reader {
    /// Every frame stands for `every` frames of the video.
    pub fn new(pipe: Prefetch, header: Header, every: u8) -> Self {
        let map = Map::new(&header);
        let (outgoing, incoming) = mpsc::sync_channel(3);
        let (spare, spares) = mpsc::channel();
        let measurer = Measurer {
            header,
            places: map.header.clone(),
            picture: 0,
        };
        std::thread::spawn(move || {
            let send = |frame| Ok(outgoing.send(Ok(frame)).is_ok());
            if let Err(error) = measurer.run(pipe, &spares, send) {
                let _ = outgoing.send(Err(error));
            }
        });
        Self::with(header, map, every, Incoming::Frames(incoming, spare))
    }

    /// Reads a video in sections.
    pub fn sections(plan: Plan, header: Header) -> Self {
        let map = Map::new(&header);
        crate::details::show(
            "Reading",
            &format!("{} sections of the video at the same time", plan.jobs),
        );
        let every = plan.every;
        let (count, jobs) = (plan.sections.len(), plan.jobs);
        let plan = Arc::new(plan);
        let full = Arc::new(AtomicBool::new(every == 1));
        let work = {
            let (plan, full) = (Arc::clone(&plan), Arc::clone(&full));
            move |at: usize, signals: &Signals| {
                let every = if full.load(Ordering::Relaxed) {
                    1
                } else {
                    plan.every
                };
                Ok((every == 1, plan.read(at, every, signals)?))
            }
        };
        let sections = Sections {
            plan,
            full,
            ordered: Ordered::new(count, jobs, work),
            complete: Vec::new(),
            waiting: VecDeque::new(),
            again: Vec::new(),
            failed: false,
        };
        Self::with(header, map, every, Incoming::Sections(Box::new(sections)))
    }

    fn with(header: Header, map: Map, every: u8, incoming: Incoming) -> Self {
        let places = header.blocks() * header.waves();
        let flips = flips(0x9e37_79b9).take(map.order.len()).collect();
        Self {
            incoming,
            map,
            code: Code::new(),
            group: vec![0.0; places * GROUP],
            flips,
            values: Vec::new(),
            space: None,
            picture: None,
            ahead: false,
            first: 0,
            buffer: Vec::new(),
            pos: 0,
            frames: 0,
            every,
            bytes: 0,
            ended: false,
            broken: 0,
            damage: Damage::default(),
            waiting: Watch::default(),
            repairing: Watch::default(),
            progress: Progress::new("Decode", header.frames()),
            header,
        }
    }

    pub fn broken(&self) -> u64 {
        self.broken
    }

    /// Whether something was wrong that reading the video from start to end may
    /// not have.
    pub fn may_differ(&self) -> bool {
        let failed = matches!(&self.incoming, Incoming::Sections(sections) if sections.failed);
        failed || self.broken > 0
    }

    fn next_group(&mut self) -> io::Result<()> {
        self.group
            .par_chunks_mut(1 << 16)
            .for_each(|part| part.fill(0.0));
        let end = self.first + GROUP as u32;
        let mut waiting = std::mem::take(&mut self.ahead);
        loop {
            if let Some(picture) = self.picture.filter(|_| waiting) {
                if picture >= end {
                    self.ahead = true;
                    break;
                }
                if let Some(at) = picture.checked_sub(self.first) {
                    let start = at as usize * self.map.size;
                    let sums = &mut self.group[start..start + self.map.size];
                    add(sums, &self.values);
                }
            }
            let incoming = &mut self.incoming;
            let frame = (!self.ended).then(|| self.waiting.time(|| incoming.next()));
            let Some(frame) = frame.flatten() else {
                self.ended = true;
                break;
            };
            waiting = true;
            let mut frames = u64::from(self.every);
            match frame? {
                Frame::New(picture, values) => {
                    self.picture = picture;
                    let old = std::mem::replace(&mut self.values, values);
                    if let Incoming::Frames(_, spare) = &self.incoming {
                        let _ = spare.send(old);
                    }
                }
                Frame::Same => {}
                Frame::Several(shown) => {
                    self.picture = Some(shown.picture);
                    self.values = shown.values;
                    // After the old values are gone.
                    self.space = Some(shown.space);
                    frames = shown.frames;
                }
            }
            self.frames += frames;
            // A website may have added frames.
            let frame = self.frames.min(self.progress.total());
            self.progress.update(frame, self.bytes)?;
        }
        let mut damage = self.repair();
        if damage.broken > 0
            && let Incoming::Sections(sections) = &mut self.incoming
        {
            let (group, size) = (&mut self.group, self.map.size);
            let first = self.first;
            if self
                .waiting
                .time(|| sections.read_again(first, group, size))?
            {
                damage = self.repair();
            }
        }
        self.broken += damage.broken;
        self.damage = std::mem::take(&mut self.damage).plus(damage);
        crate::details::damage(self.damage.short());
        self.first = end;
        self.bytes += self.buffer.len() as u64;
        self.pos = 0;
        Ok(())
    }

    fn repair(&mut self) -> Damage {
        let mut repairing = std::mem::take(&mut self.repairing);
        let damage = repairing.time(|| self.decode_group());
        self.repairing = repairing;
        damage
    }

    fn decode_group(&mut self) -> Damage {
        self.buffer.resize(self.header.group_bytes(), 0);
        let (order, flips) = (&self.map.order, &self.flips);
        let (group, code) = (&self.group, &self.code);
        self.buffer
            .par_chunks_mut(LANES * DATA_BYTES)
            .enumerate()
            .map(|(index, out)| {
                let count = out.len() / DATA_BYTES;
                // Lanes without a block decode an easy block of zeros.
                let mut bits = vec![[1.0; LANES]; BLOCK_BITS];
                for lane in 0..count {
                    let start = (index * LANES + lane) * BLOCK_BITS;
                    let places = order[start..][..BLOCK_BITS].iter();
                    let places = places.zip(&flips[start..][..BLOCK_BITS]);
                    for (value, (&place, &flip)) in bits.iter_mut().zip(places) {
                        let certainty = group[place as usize];
                        value[lane] = if flip { -certainty } else { certainty };
                    }
                }
                let mut data = [[0; DATA_BYTES]; LANES];
                let before: Vec<Lanes> = bits.clone();
                let right = code.decode(&mut bits, &mut data);
                for (out, data) in out.as_chunks_mut::<DATA_BYTES>().0.iter_mut().zip(&data) {
                    out.copy_from_slice(data);
                }
                let mut damage = Damage::default();
                for (lane, &right) in right[..count].iter().enumerate() {
                    let wrong = before.iter().zip(&bits).filter(|(before, after)| {
                        before[lane] == 0.0 || (before[lane] < 0.0) != (after[lane] < 0.0)
                    });
                    damage.add(right.then(|| wrong.count()));
                }
                damage
            })
            .reduce(Damage::default, Damage::plus)
    }

    /// Writes to the log how well the video survived.
    pub fn report(&self) {
        let header = &self.header;
        crate::log::note(format_args!(
            "Pattern: {} waves per block at intensity {}, {} frames per picture, {} pictures, {} parity symbols, {}",
            header.waves,
            header.intensity,
            header.hold,
            header.pictures(),
            header.parity,
            if header.plain {
                "over grey"
            } else {
                "over a video"
            },
        ));
        crate::log::note(format_args!("Damage: {}", self.damage));
        crate::log::note(format_args!(
            "Time: waiting for frames {:.2} s, repairing {:.2} s; {} frames read",
            self.waiting.seconds(),
            self.repairing.seconds(),
            self.frames,
        ));
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos == self.buffer.len() {
            if u64::from(self.first) >= self.header.pictures() {
                return Ok(0);
            }
            self.next_group()?;
        }
        let n = out.len().min(self.buffer.len() - self.pos);
        out[..n].copy_from_slice(&self.buffer[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl ecc::Reread for Reader {}

pub struct Settings<'a> {
    pub header: Header,
    pub background: Option<&'a Path>,
    pub fps: u8,
    pub crf: u8,
    pub preset: String,
    pub audio: bool,
}

/// The H.264 quantiser whose smallest step is as strong as the waves of a
/// picture over grey.
fn quality(intensity: u8) -> u8 {
    // The strength doubles every six steps.
    (QUALITY + 6.0 * (f32::from(intensity) / 40.0).log2())
        .round()
        .clamp(1.0, 51.0) as u8
}

/// The frames of a video over grey, made without a video encoder.
enum Frames {
    H264 {
        headers: Headers,
        greys: [Vec<u8>; 2],
        /// Repeated pictures only differ in their number.
        repeats: Vec<Vec<u8>>,
        quality: u8,
    },
    Vp9 {
        /// Hidden, below all pictures up to the next key frame.
        grey: Vec<u8>,
        quality: Quality,
    },
}

impl Frames {
    fn h264(header: &Header, fps: u8, longest: u32) -> Self {
        let (width, height) = (header.width, header.height);
        let bits = header.blocks() * avc::WAVES * usize::from(fps);
        // Every wave takes little more than its sign.
        let kilobits = 2 * bits / usize::from(header.hold) / 1000;
        Self::H264 {
            headers: Headers::new(Kind::Waves, width, height, fps, kilobits),
            greys: [0, 1].map(|id| avc::grey(width, height, id)),
            repeats: (0..=longest)
                .into_par_iter()
                .map(|number| avc::repeat(width, height, number, avc::NUMBER_BITS))
                .collect(),
            quality: quality(header.intensity),
        }
    }

    fn vp9(header: &Header) -> Self {
        Self::Vp9 {
            grey: vp9::grey(header.width, header.height),
            // Every wave is one step up or down.
            quality: Quality::new(header.step() / 2.0),
        }
    }

    fn codec(&self) -> mp4::Codec<'_> {
        match self {
            Self::H264 { headers, .. } => mp4::Codec::H264(headers),
            Self::Vp9 { .. } => mp4::Codec::Vp9,
        }
    }

    /// Draws a picture, which is frame `number` after the grey one.
    fn draw(&self, header: &Header, number: u32, bits: &[u8]) -> Vec<u8> {
        let (width, height) = (header.width, header.height);
        let blocks = bits.as_chunks::<MOST>().0;
        match self {
            Self::H264 { quality, .. } => {
                /// The order of the waves in H.264.
                const ORDER: [usize; avc::WAVES] = [0, 1, 4, 2, 3];
                let signs: Vec<bool> = blocks
                    .iter()
                    .flat_map(|bits| ORDER.map(|wave| bits[wave] == 1))
                    .collect();
                avc::waves(width, height, number, *quality, &signs)
            }
            Self::Vp9 { quality, .. } => {
                /// The order of the waves in VP9, after the average.
                const ORDER: [usize; MOST] = [1, 0, 4, 2, 3];
                let columns = width.div_ceil(BLOCK);
                let mut values = vec![0; columns * height.div_ceil(BLOCK) * AREA];
                for (row, bits) in values
                    .chunks_exact_mut(columns * AREA)
                    .zip(blocks.chunks(width / BLOCK))
                {
                    for (values, bits) in row.as_chunks_mut::<AREA>().0.iter_mut().zip(bits) {
                        for (value, wave) in values[1..].iter_mut().zip(ORDER) {
                            *value = 1 - 2 * i16::from(bits[wave]);
                        }
                    }
                }
                vp9::overlay(&vp9::Picture {
                    width,
                    height,
                    qualities: &[*quality],
                    parts: &[],
                    count: AREA,
                    ends: Ends::Early,
                    values: &values,
                })
            }
        }
    }
}

/// Writes a video over grey without a video encoder.
pub fn encode_waves<R: Read + Send>(
    header: Header,
    fps: u8,
    h264: bool,
    layout: Layout,
    dir: &Path,
    stream: R,
    journal: Option<&Journal>,
) -> Result<(NamedTempFile, u64)> {
    let video = mp4::Video {
        width: header.width,
        height: header.height,
        fps,
    };
    mp4::check(&video)?;
    let hold = u32::from(header.hold);
    // Pictures between the grey key frames, which are four seconds apart.
    let distance = (u32::from(fps) * 4).div_ceil(hold);
    let kind = if h264 {
        Frames::h264(&header, fps, distance * hold)
    } else {
        Frames::vp9(&header)
    };
    let codec = kind.codec();
    // In H.264 a key frame takes the place of a frame of a picture that has
    // enough. In VP9 it is hidden.
    let shown = u32::from(h264);
    let shorter = u32::from(h264 && hold >= 4);
    let pictures = header.pictures() as u32;
    let keys = pictures.div_ceil(distance);
    let frames = pictures * hold + keys * (shown - shorter);

    let tmp = temporary(dir)?;
    crate::details::writes(tmp.path());
    let mut live = match crate::youtube::follows(tmp.path())? {
        true => Some(mp4::Stream::new(
            tmp.as_file(),
            &video,
            codec,
            u64::from(frames),
        )?),
        false => None,
    };
    let mut end = mp4::first_offset(&video, codec, frames as usize, keys as usize);
    let mut samples = Vec::with_capacity(frames as usize);
    let mut key_frames = Vec::with_capacity(keys as usize);

    let mut progress = Progress::new("Encode", u64::from(frames));
    let mut bytes = 0;
    let mut picture = 0;
    let mut number = 0;
    each_group(&header, layout, stream, |group, data| {
        bytes += data as u64;
        let old = |picture: u32| journal?.get(picture as usize, &[]);
        let coded: Vec<(Vec<u8>, bool)> = group
            .par_iter()
            .zip(picture..picture + group.len() as u32)
            .map(|(bits, picture)| {
                if let Some(frame) = old(picture) {
                    return (frame, true);
                }
                let place = picture % distance;
                let number = 1 + place * hold - if place > 0 { shorter } else { 0 };
                let coded = kind.draw(&header, number, bits);
                match &kind {
                    Frames::Vp9 { grey, .. } if place == 0 => (vp9::bundle(&[grey, &coded]), false),
                    _ => (coded, false),
                }
            })
            .collect();
        let mut out = Vec::new();
        let ready = samples.len();
        for (coded, old) in &coded {
            if let Some(journal) = journal {
                journal.put(picture as usize, coded, 0, *old);
            }
            let mut add = |data: &[u8]| {
                let from = out.len();
                // H.264 has the length in front.
                if h264 {
                    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
                }
                out.extend_from_slice(data);
                samples.push(mp4::Sample {
                    offset: end + from as u64,
                    size: (out.len() - from) as u32,
                });
                samples.len() as u32
            };
            let first = picture % distance == 0;
            match &kind {
                Frames::H264 { greys, repeats, .. } => {
                    let mut left = hold;
                    if first {
                        key_frames.push(add(&greys[(picture / distance % 2) as usize]));
                        number = 1;
                        left -= shorter;
                    }
                    add(coded);
                    number += 1;
                    for _ in 1..left {
                        add(&repeats[number as usize]);
                        number += 1;
                    }
                }
                Frames::Vp9 { .. } => {
                    let place = add(coded);
                    if first {
                        key_frames.push(place);
                    }
                    for _ in 1..hold {
                        add(&vp9::AGAIN);
                    }
                }
            }
            picture += 1;
        }
        if let Some(live) = &mut live {
            for (sample, number) in samples[ready..].iter().zip(ready as u32 + 1..) {
                let from = (sample.offset - end) as usize;
                let key = key_frames.binary_search(&number).is_ok();
                live.push(&out[from..from + sample.size as usize], key)?;
            }
        } else {
            mp4::write_at(tmp.as_file(), &out, end)
                .context("could not write the video (check free disk space)")?;
        }
        end += out.len() as u64;
        progress.update(samples.len() as u64, bytes)?;
        Ok(())
    })?;
    match live {
        Some(live) => live.finish()?,
        None => mp4::finish(tmp.as_file(), &video, codec, &samples, &key_frames, end)?,
    }
    Ok((tmp, u64::from(frames)))
}

fn temporary(dir: &Path) -> Result<NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".file2video-")
        .tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))
}

/// Turns the stream into pictures, one group at a time.
fn each_group<R: Read + Send>(
    header: &Header,
    layout: Layout,
    stream: R,
    mut write: impl FnMut(Vec<Vec<u8>>, usize) -> Result<()>,
) -> Result<()> {
    let (map, code) = (Map::new(header), Code::new());
    let size = header.group_bytes();
    let mut waiting: Vec<u8> = Vec::with_capacity(2 * size);
    let mut first = 0;
    let mut write_group = |data: &[u8]| -> Result<()> {
        write(draw_group(header, &map, &code, first, data), data.len())?;
        first += GROUP as u32;
        Ok(())
    };
    let codec = ecc::Codec::new(usize::from(header.parity));
    let start = layout.ecc_header(usize::from(header.parity));
    let length = start.len() as u64 + layout.encrypted;
    codec.encode(start.as_slice().chain(stream), length, |data| {
        waiting.extend_from_slice(data);
        let whole = waiting.len() / size * size;
        for data in waiting[..whole].chunks(size) {
            write_group(data)?;
        }
        waiting.drain(..whole);
        Ok(())
    })?;
    if !waiting.is_empty() {
        let missing = size - waiting.len();
        waiting.extend(filler().take(missing));
        write_group(&waiting)?;
    }
    Ok(())
}

/// Lays the pictures over a clean background without a video encoder for them.
pub fn overlay<R: Read + Send>(
    tools: &Tools,
    settings: &Settings,
    layout: Layout,
    dir: &Path,
    stream: R,
    journal: Option<&Journal>,
) -> Result<NamedTempFile> {
    let header = settings.header;
    let size = (header.width, header.height);
    let path = settings.background.context("there is no background")?;
    let tmp = temporary(dir)?;
    crate::details::writes(tmp.path());
    let hold = u32::from(header.hold);
    let economy = Economy {
        fps: settings.fps,
        hold,
        // The pattern hides what is missing.
        crf: 60,
        limit: 0,
        level: header.level(),
        // Every ten seconds, because key frames take most of the bytes.
        interval: (u32::from(settings.fps) * 10).div_ceil(hold),
        pictures: header.pictures(),
    };
    // Websites encode the sound again as well, and it takes as long as the
    // video, so it would be a quarter of the file at a higher quality.
    let sound = settings.audio.then_some(SOUND);
    let (clean, muxer) = overlay::start(tools, path, size, &economy, sound, tmp.path(), dir)?;
    crate::details::runs_on_cpu();
    crate::details::show("Encoder", overlay::NAME);
    let quality = Quality::new(header.step() / 2.0);
    let shape = Shape {
        size,
        waves: Waves::new(1, header.waves()),
        step: header.step(),
        slack: header.step() / 16.0,
        tolerance: 0.3,
        single: (0.3, 1.7),
        cycle: 0,
        ends: Ends::Early,
        qualities: vec![quality, quality.finer(0.6)],
    };
    let count = header.waves();
    let mut progress = Progress::new("Encode", header.frames());
    overlay::lay(
        clean,
        muxer,
        hold,
        journal,
        |bits: &Vec<u8>, picture| {
            let aim = Bits { bits, count };
            shape.draw(&picture.luma, &aim)
        },
        |frames| Ok(progress.update(frames, 0)?),
        |send| {
            each_group(&header, layout, stream, |group, _| {
                group.into_iter().try_for_each(&mut *send)
            })
        },
    )?;
    Ok(tmp)
}

/// The bits for the waves of a picture, each in a byte.
struct Bits<'a> {
    bits: &'a [u8],
    /// Waves per block.
    count: usize,
}

impl Aim for Bits<'_> {
    #[inline(always)]
    fn aim(&self, block: usize, values: &mut [f32]) {
        for (value, bit) in values.iter_mut().zip(&self.bits[block * self.count..]) {
            *value = middle(*value, *bit == 1);
        }
    }
}

/// Writes the Reed-Solomon stream as a video.
pub fn encode<R: Read + Send>(
    tools: &Tools,
    settings: &Settings,
    layout: Layout,
    dir: &Path,
    stream: R,
    _: Option<&Journal>,
) -> Result<NamedTempFile> {
    let header = settings.header;
    let (width, height) = (header.width, header.height);
    let tmp = temporary(dir)?;
    crate::details::writes(tmp.path());
    let index = mp4::index_flags(crate::youtube::follows(tmp.path())?);
    let mut background = settings
        .background
        .map(|path| {
            let rate = format!("{}/{}", settings.fps, header.hold);
            Background::start(tools, path, (width, height), &rate, header.level())
        })
        .transpose()?;
    let encoder = tools.select_encoder(settings.crf, &settings.preset)?;
    // x264 only gets every picture once. `Repeater` adds the frames in which
    // nothing changes, which would take x264 most of its time.
    let repeats = match encoder {
        Encoder::Cpu => 1,
        Encoder::Gpu(_) => u32::from(header.hold),
    };
    let finish = |cmd: &mut Command| {
        cmd.args(["-movflags", index, "-f", "mp4"])
            .arg(local_path(tmp.path()))
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
    };
    let add_audio = |cmd: &mut Command| {
        if let Some(path) = settings.background.filter(|_| settings.audio) {
            cmd.args(["-stream_loop", "-1", "-i"])
                .arg(local_path(path))
                .args(["-map", "0:v", "-map", "1:a:0?", "-shortest"])
                .args(["-c:a", "aac", "-b:a", SOUND]);
        }
    };
    let fps = settings.fps.to_string();
    let mut cmd = tools.command();
    cmd.args(["-y", "-f", "rawvideo", "-pixel_format", "yuv420p"])
        .args(["-video_size", &format!("{width}x{height}")])
        .args(["-framerate", &fps, "-i", "pipe:0"]);
    // Websites cut a video at its key frames, which are four seconds apart.
    let interval = u32::from(settings.fps) * 4;
    let mut muxer = None;
    match encoder {
        Encoder::Cpu => {
            let interval = interval.div_ceil(u32::from(header.hold)).to_string();
            cmd.args(["-c:v", "libx264", "-preset", &settings.preset])
                .args(["-crf", &settings.crf.to_string(), "-pix_fmt", "yuv420p"])
                .args(["-threads:v", &tools.threads.to_string(), "-g", &interval])
                .args([
                    "-x264-params",
                    "bframes=0:ref=1:weightp=0:sliced-threads=0:slices=1:no-deblock=1",
                ])
                .args(["-f", "h264", "pipe:1"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            let mut mux = tools.command();
            mux.args(["-y", "-f", "ivf", "-i", "pipe:0"]);
            add_audio(&mut mux);
            mux.args(["-c:v", "copy"]);
            finish(&mut mux);
            muxer = Some(tools.spawn(mux)?);
        }
        Encoder::Gpu(backend) => {
            add_audio(&mut cmd);
            cmd.args(["-g", &interval.to_string()])
                .args(backend.device_args())
                .args(["-vf", &backend.filter_chain("format=yuv420p")])
                .args(["-c:v", backend.encoder_name()])
                .args(backend.quality_args(settings.crf, &settings.preset));
            if backend.passes_pix_fmt() {
                cmd.args(["-pix_fmt", "yuv420p"]);
            }
            finish(&mut cmd);
        }
    }
    let mut process = tools.spawn(cmd)?;
    let mut pipe = process.child.stdin.take().context("missing FFmpeg stdin")?;
    let coded = process.child.stdout.take();
    let muxed = muxer.as_mut().and_then(|muxer| muxer.child.stdin.take());

    // One thread draws the next picture while FFmpeg takes the previous one.
    let (ready, images) = std::sync::mpsc::sync_channel::<Vec<u8>>(2);
    let (spare, spares) = std::sync::mpsc::channel::<Vec<u8>>();
    let outcome = std::thread::scope(|scope| -> Result<()> {
        let writer = scope.spawn(move || -> Result<()> {
            let mut progress = Progress::new("Encode", header.frames());
            let mut frame = 0;
            for image in images {
                for _ in 0..repeats {
                    pipe.write_all(&image)
                        .context("could not send a frame to FFmpeg")?;
                    frame += u64::from(header.hold) / u64::from(repeats);
                    progress.update(frame, 0)?;
                }
                let _ = spare.send(image);
            }
            Ok(())
        });
        let repeater = coded.zip(muxed).map(|(mut coded, muxed)| {
            scope.spawn(move || -> Result<()> {
                let times = u32::from(header.hold);
                let mut muxed = BufWriter::new(muxed);
                muxed.write_all(&overlay::ivf_head(b"H264", (width, height), settings.fps)?)?;
                let mut repeater = Repeater::new(muxed, width, height, times);
                let mut buffer = vec![0; 1 << 16];
                loop {
                    match coded.read(&mut buffer)? {
                        0 => return repeater.finish(),
                        count => repeater.push(&buffer[..count])?,
                    }
                }
            })
        });
        let drawn = (|| -> Result<()> {
            each_group(&header, layout, stream, |group, _| {
                for bits in group {
                    let mut image = spares.try_recv().unwrap_or_default();
                    if let Some(background) = &mut background {
                        background.next(&mut image)?;
                    } else {
                        image.clear();
                        image.resize(width * height * 3 / 2, 128);
                    }
                    draw(&header, &bits, &mut image);
                    ready.send(image).ok().context("the encoder stopped")?;
                }
                Ok(())
            })?;
            Ok(())
        })();
        drop(ready);
        let written = writer.join().expect("the writer does not panic");
        let repeated = repeater.map_or(Ok(()), |repeater| {
            repeater.join().expect("the repeater does not panic")
        });
        // When FFmpeg stops, the writer knows why.
        repeated.and(written).and(drawn)
    });
    drop(background);
    if let Err(error) = outcome {
        return Err(match muxer {
            Some(muxer) => muxer.explain(process.explain(error)),
            None => process.explain(error),
        });
    }
    process.finish()?;
    if let Some(muxer) = muxer {
        muxer.finish()?;
    }
    Ok(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_in_memory_have_a_limit() {
        let space = Space::new(2);
        let first = space.take().unwrap();
        let _second = space.take().unwrap();
        assert!(space.take().is_err());
        drop(first);
        let _third = space.take().unwrap();
        assert!(space.take().is_err());
    }

    #[test]
    fn pictures_are_not_larger_than_a_website_shows() {
        let mut header = Header::usual(1000, false).unwrap();
        (header.width, header.height) = (3840, 2160);
        header.shorten(FPS, LARGEST);
        assert_eq!((header.width, header.height), (3840, 2160));
        header.shorten(FPS, 1080);
        assert_eq!((header.width, header.height), (1920, 1080));
        (header.width, header.height) = (2160, 3840);
        header.shorten(FPS, 1080);
        assert_eq!((header.width, header.height), (1080, 1920));
        // More repair data leaves less room.
        let room =
            |header: Header| header.room_on(crate::sites::Site::Bilibili.into(), FPS, None, 28.0);
        let usual = room(header);
        header.parity = 127;
        assert!(room(header) < usual * 6 / 10);
    }

    #[test]
    fn the_picture_in_use_counts_too() {
        let header = header(false);
        let map = Map::new(&header);
        let section = Section {
            start: None,
            length: None,
        };
        let plan = Arc::new(Plan {
            tools: Tools {
                ffmpeg: PathBuf::new(),
                ffprobe: None,
                threads: 1,
                gpu: crate::video::Gpu::Off,
            },
            input: PathBuf::new(),
            header,
            places: Vec::new(),
            seconds: 1.0,
            sections: vec![section],
            jobs: 1,
            every: 1,
            space: Space::new(1),
            running: Mutex::default(),
        });
        let work = {
            let (plan, size) = (Arc::clone(&plan), map.size);
            move |_, _: &Signals| {
                let shown = Shown {
                    picture: 0,
                    values: vec![0.0; size],
                    frames: 1,
                    space: plan.space.take()?,
                };
                Ok((true, vec![shown]))
            }
        };
        let sections = Sections {
            plan: Arc::clone(&plan),
            full: Arc::default(),
            ordered: Ordered::new(1, 1, work),
            complete: Vec::new(),
            waiting: VecDeque::new(),
            again: Vec::new(),
            failed: false,
        };
        let incoming = Incoming::Sections(Box::new(sections));
        let mut reader = Reader::with(header, map, 1, incoming);
        reader.next_group().unwrap();
        // The reader still has the values of the picture.
        assert!(!reader.values.is_empty());
        assert!(plan.space.take().is_err());
        drop(reader);
        assert!(plan.space.take().is_ok());
    }

    #[test]
    fn all_sections_in_memory_count() {
        // Three with their frames, and five without.
        assert_eq!(fitting(3.0 * 30.0 + 5.0 * 10.0, 10.0, 20.0), 3);
        assert_eq!(fitting(139.0, 10.0, 20.0), 2);
        assert_eq!(fitting(20.0, 10.0, 20.0), 0);
    }

    fn header(plain: bool) -> Header {
        Header {
            width: 640,
            height: 360,
            plain,
            waves: WAVES,
            intensity: 40,
            hold: 8,
            parity: 16,
            words: 40,
        }
    }

    #[test]
    fn the_log_tells_how_much_was_wrong() {
        let mut damage = Damage::default();
        damage.add(None);
        assert_eq!(damage.to_string(), "all 1 blocks lost");
        let mut damage = Damage::default();
        damage.add(Some(0));
        damage.add(Some(BLOCK_BITS / 20));
        let mut other = Damage::default();
        other.add(None);
        let text = damage.plus(other).to_string();
        assert!(text.starts_with("1 of 3 blocks lost"), "{text}");
        assert!(text.contains("Blocks without errors: 1"), "{text}");
        assert!(
            text.ends_with("up to 4%: 0, up to 6%: 1, more: 0"),
            "{text}"
        );
    }

    #[test]
    fn the_chosen_intensity_can_be_found_again() {
        for plain in [false, true] {
            for intensity in 5..=50 {
                let made = Header {
                    intensity: strength(intensity, plain),
                    ..header(plain)
                };
                assert_eq!(strength(chosen(&made), plain), made.intensity);
            }
        }
        // Older versions made the waves as strong as somebody chose.
        let old = Header {
            waves: HEADER_WAVES as u8,
            intensity: 25,
            ..header(false)
        };
        assert_eq!(chosen(&old), 25);
    }

    #[test]
    fn headers_are_read_back_and_damage_is_noticed() {
        assert_eq!(checksum(b"123456789"), 0xcbf4_3926);
        let text = header(true).write(77);
        assert_eq!(Header::parse(&text), Some((header(true), 77)));
        for bit in 0..HEADER_BITS {
            let mut damaged = text;
            damaged[bit / 8] ^= 1 << (bit % 8);
            assert_eq!(Header::parse(&damaged), None);
        }
    }

    #[test]
    fn long_videos_get_larger_pictures() {
        let size = |bytes| {
            let header = Header::usual(bytes, false).unwrap();
            let hours = header.frames() as f64 / f64::from(FPS) / 3600.0;
            (header.height, hours)
        };
        assert_eq!(size(1_000_000).0, 1080);
        let mut header = Header::usual(4_000_000, false).unwrap();
        (header.width, header.height) = (1280, 720);
        header.shorten(FPS, LARGEST);
        assert_eq!(header.height, 720);
        header.words *= 2;
        header.shorten(FPS, LARGEST);
        assert_eq!(header.height, 1080);
        assert_eq!(size(120_000_000).0, 1440);
        let (height, hours) = size(1 << 30);
        assert_eq!(height, 2160);
        assert!((3.0..4.0).contains(&hours), "{hours}");
        // Upright videos keep their shape.
        let mut header = Header::usual(1 << 30, false).unwrap();
        (header.width, header.height) = (720, 1280);
        header.shorten(FPS, LARGEST);
        assert_eq!((header.width, header.height), (2160, 3840));
    }

    #[test]
    fn sizes_are_those_of_websites() {
        assert_eq!(standard_size(1920, 1080), (1920, 1080));
        assert_eq!(standard_size(1366, 768), (1280, 720));
        assert_eq!(standard_size(854, 480), (854, 480));
        assert_eq!(standard_size(1080, 1920), (1080, 1920));
        assert_eq!(standard_size(320, 240), (480, 360));
        assert_eq!(standard_size(2560, 1080), (2560, 1080));
        assert_eq!(scaled(640, 360, 1080), (1920, 1080));
        assert!(is_standard(640, 360) && is_standard(1080, 1920));
        assert!(!is_standard(640, 400) && !is_standard(1280, 1000));
    }

    #[test]
    fn certainty_is_a_sine() {
        for index in -4000..4000 {
            let value = index as f32 / 100.0;
            let exact = (value * std::f32::consts::PI).sin();
            assert!((certainty(value, false) - exact).abs() < 0.002, "{value}");
        }
    }

    #[test]
    fn a_picture_is_found_and_read_through_noise() {
        for plain in [false, true] {
            let header = header(plain);
            let (map, code) = (Map::new(&header), Code::new());
            let data: Vec<u8> = filler().take(header.group_bytes()).collect();
            let pictures = draw_group(&header, &map, &code, 0, &data);
            let mut random = Random::new(5);
            let mut image: Vec<u8> = (0..640 * 360 * 3 / 2)
                .map(|at| {
                    if plain {
                        128
                    } else {
                        (60 + at % 640 / 5) as u8
                    }
                })
                .collect();
            assert_eq!(find(&image, 640, 360), None);
            draw(&header, &pictures[3], &mut image);
            for pixel in &mut image {
                *pixel = pixel.saturating_add_signed(random.below(61) as i8 - 30);
            }
            assert_eq!(find(&image, 640, 360), Some(header));

            let mut values = Vec::new();
            measure(&image, 640, 360, header.waves(), &mut values);
            weigh(&mut values, header.waves(), header.step(), plain);
            let wrong = values
                .iter()
                .zip(&pictures[3])
                .filter(|(value, bit)| (**value < 0.0) != (**bit == 1))
                .count();
            assert!(wrong < values.len() / 100, "{wrong} of {}", values.len());
        }
    }
}
