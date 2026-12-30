//! Puts a layer of data over a background video without showing the data to
//! a video encoder.
//!
//! FFmpeg only makes a small, clean version of the background, which becomes
//! hidden pictures in the video. The data lies on top of those, frame by
//! frame, with exactly the strengths it needs (see `vp9.rs`). Frames with
//! noise are never predicted from each other, so noise is paid for once.
//!
//! VP9 defines the result down to the last bit. So the values of a block are
//! tried here first, and changed until every wave means the right thing.

use crate::details::Watch;
use crate::journal::Journal;
use crate::lattice::{AREA, BLOCK, Block, EVERY, Waves, extremes, forward, modulate_block, round};
use crate::video::{Prefetch, Process, Tools, local_path};
use crate::vp9::{self, Ends, Quality, SCAN};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;
use tempfile::TempPath;

/// Waves that carry data, and how precise they must be.
pub(crate) struct Shape {
    pub size: (usize, usize),
    pub waves: Waves,
    /// The distance between two strengths with different meanings.
    pub step: f32,
    /// How far pixels may end up outside of the range.
    pub slack: f32,
    /// How far a wave may be from its goal, in steps.
    pub tolerance: f32,
    /// Between these sizes, a value is rounded to one.
    pub single: (f32, f32),
    /// Values that are this far apart mean the same, unless this is zero.
    pub cycle: i32,
    pub ends: Ends,

    /// The coarsest one first. Blocks that need it get a finer one.
    pub qualities: Vec<Quality>,
}

/// The inverse transform of VP9 in one direction, for eight lines at once.
#[inline(always)]
fn inverse(input: &[[i32; BLOCK]; BLOCK]) -> [[i32; BLOCK]; BLOCK] {
    type Line = [i32; BLOCK];
    #[inline(always)]
    fn each(a: Line, b: Line, f: impl Fn(i32, i32) -> i32) -> Line {
        let mut out = [0; BLOCK];
        for at in 0..BLOCK {
            out[at] = f(a[at], b[at]);
        }
        out
    }
    /// `a` times `x` plus `b` times `y`, which are fractions of 2^14.
    #[inline(always)]
    fn mix(a: Line, b: Line, x: i32, y: i32) -> Line {
        each(a, b, |a, b| (a * x + b * y + (1 << 13)) >> 14)
    }
    #[inline(always)]
    fn plus(a: Line, b: Line) -> Line {
        each(a, b, |a, b| a + b)
    }
    #[inline(always)]
    fn minus(a: Line, b: Line) -> Line {
        each(a, b, |a, b| a - b)
    }
    let [i0, i1, i2, i3, i4, i5, i6, i7] = *input;
    // The outer sums, then the inner ones.
    let (a4, a7) = (mix(i1, i7, 3196, -16069), mix(i1, i7, 16069, 3196));
    let (a5, a6) = (mix(i5, i3, 13623, -9102), mix(i5, i3, 9102, 13623));
    let (b0, b1) = (mix(i0, i4, 11585, 11585), mix(i0, i4, 11585, -11585));
    let (b2, b3) = (mix(i2, i6, 6270, -15137), mix(i2, i6, 15137, 6270));
    let (b4, b5) = (plus(a4, a5), minus(a4, a5));
    let (b6, b7) = (minus(a7, a6), plus(a6, a7));
    let (c0, c3) = (plus(b0, b3), minus(b0, b3));
    let (c1, c2) = (plus(b1, b2), minus(b1, b2));
    let (c5, c6) = (mix(b6, b5, 11585, -11585), mix(b5, b6, 11585, 11585));
    [
        plus(c0, b7),
        plus(c1, c6),
        plus(c2, c5),
        plus(c3, b4),
        minus(c3, b4),
        minus(c2, c5),
        minus(c1, c6),
        minus(c0, b7),
    ]
}

fn transpose(lines: &[[i32; BLOCK]; BLOCK]) -> [[i32; BLOCK]; BLOCK] {
    let mut out = [[0; BLOCK]; BLOCK];
    for x in 0..BLOCK {
        for y in 0..BLOCK {
            out[x][y] = lines[y][x];
        }
    }
    out
}

/// The pixels that a decoder makes of a clean block and its values, and how
/// far they were outside of the range.
#[inline(always)]
fn decode(clean: &[u8; AREA], values: &[i32; AREA], steps: [i32; 2]) -> (Block, i32) {
    add(clean, &changes(values, steps))
}

/// How much the values change every pixel.
#[inline(always)]
fn changes(values: &[i32; AREA], steps: [i32; 2]) -> [i32; AREA] {
    let mut scaled = [[0; BLOCK]; BLOCK];
    for y in 0..BLOCK {
        for x in 0..BLOCK {
            scaled[y][x] = values[y * BLOCK + x] * steps[1];
        }
    }
    scaled[0][0] = values[0] * steps[0];
    // Along the lines first; the other way around rounds differently.
    let lines = inverse(&transpose(&scaled));
    let pixels = inverse(&transpose(&lines));
    let mut out = [0; AREA];
    for at in 0..AREA {
        out[at] = (pixels[at / BLOCK][at % BLOCK] + 16) >> 5;
    }
    out
}

#[inline(always)]
fn add(clean: &[u8; AREA], changes: &[i32; AREA]) -> (Block, i32) {
    let mut out = [0.0; AREA];
    let mut outside = 0;
    for at in 0..AREA {
        let value = i32::from(clean[at]) + changes[at];
        let inside = value.clamp(0, 255);
        outside = outside.max((value - inside).abs());
        out[at] = inside as f32;
    }
    (out, outside)
}

/// What the waves of a block must become.
pub(crate) trait Aim: Sync {
    /// Moves the strengths of the waves of a block, counted in steps, to the
    /// nearest ones with the right meaning.
    fn aim(&self, block: usize, values: &mut [f32]);
}

/// What `Shape::direct` has to know about blocks with a few waves. The
/// transforms are linear, so there is no need to calculate them every time.
struct Direct {
    /// How much a value of one changes every pixel, for every wave.
    changes: [Block; Direct::WAVES],
    /// The same for the brightness of the whole block.
    lighter: f32,
    /// How far a value of one moves its wave, in steps.
    unit: f32,
    /// The places of the waves in `SCAN`.
    places: [usize; Direct::WAVES],
}

impl Direct {
    const WAVES: usize = 5;
    /// How much the rounding of pixels may move a wave, in steps.
    const MARGIN: f32 = 0.04;
}

thread_local! {
    /// The values of the previous picture. Getting this much memory from the
    /// system takes longer than clearing it.
    static SPARE: Cell<Vec<i16>> = const { Cell::new(Vec::new()) };
}

/// How many times to look for better values for a block.
const TRIES: usize = 96;

/// Nanoseconds of all threads for finding the values of the pattern, and for
/// that and writing them down. Only the first could be work for a GPU.
static COUNTING: AtomicU64 = AtomicU64::new(0);
static DRAWING: AtomicU64 = AtomicU64::new(0);

impl Shape {
    /// The values for all blocks of a picture, for `vp9::Picture`, and the
    /// numbers of the qualities they are for.
    pub fn values(&self, luma: &[u8], aim: &impl Aim) -> (Vec<i16>, Vec<u8>) {
        let (width, height) = self.size;
        let columns = width.div_ceil(BLOCK);
        let direct = self.prepare();
        let mut out = SPARE.take();
        out.clear();
        out.resize(columns * height.div_ceil(BLOCK) * AREA, 0);
        let mut parts = vec![0; columns * height.div_ceil(BLOCK)];
        out.par_chunks_mut(columns * AREA)
            .zip(parts.par_chunks_mut(columns))
            .zip(luma.par_chunks_exact(width * BLOCK))
            .enumerate()
            .for_each(|(row, ((out, parts), strip))| {
                #[cfg(target_arch = "x86_64")]
                if std::arch::is_x86_feature_detected!("avx2") {
                    // SAFETY: the processor has these instructions.
                    unsafe { self.row_avx2(row, strip, aim, direct.as_ref(), out, parts) };
                    return;
                }
                self.row(row, strip, aim, direct.as_ref(), out, parts);
            });
        (out, parts)
    }

    /// The frame that draws the waves over the hidden picture, of which `luma`
    /// is the brightness.
    pub fn draw(&self, luma: &[u8], aim: &impl Aim) -> Vec<u8> {
        let started = Instant::now();
        let (values, parts) = self.values(luma, aim);
        let counted = started.elapsed();
        let coded = vp9::overlay(&vp9::Picture {
            width: self.size.0,
            height: self.size.1,
            qualities: &self.qualities,
            parts: &parts,
            count: AREA,
            ends: self.ends,
            values: &values,
        });
        SPARE.set(values);
        COUNTING.fetch_add(counted.as_nanos() as u64, Ordering::Relaxed);
        DRAWING.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        coded
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn row_avx2(
        &self,
        row: usize,
        strip: &[u8],
        aim: &impl Aim,
        direct: Option<&Direct>,
        out: &mut [i16],
        parts: &mut [u8],
    ) {
        self.row(row, strip, aim, direct, out, parts);
    }

    /// The values for one row of blocks.
    #[inline(always)]
    fn row(
        &self,
        row: usize,
        strip: &[u8],
        aim: &impl Aim,
        direct: Option<&Direct>,
        out: &mut [i16],
        parts: &mut [u8],
    ) {
        let width = self.size.0;
        let across = width / BLOCK;
        let blocks = out.as_chunks_mut::<AREA>().0[..across].iter_mut();
        for (column, (out, part)) in blocks.zip(parts).enumerate() {
            let number = row * across + column;
            let mut clean = [0; AREA];
            let lines = strip.chunks_exact(width);
            for (y, line) in lines.enumerate() {
                let line = &line[column * BLOCK..][..BLOCK];
                for x in 0..BLOCK {
                    clean[y * BLOCK + x] = line[x];
                }
            }
            if direct.is_some_and(|known| self.direct(known, &clean, aim, number, out)) {
                continue;
            }
            let mut values = [0; AREA];
            for (index, quality) in self.qualities.iter().enumerate() {
                let right;
                (values, right) = self.block(&clean, *quality, aim, number);
                *part = index as u8;
                if right {
                    break;
                }
            }
            for at in 0..AREA {
                out[at] = values[usize::from(SCAN[at]) % AREA] as i16;
            }
        }
    }

    /// What `direct` needs, unless it cannot be used.
    fn prepare(&self) -> Option<Direct> {
        let frequencies = self.waves.frequencies;
        if frequencies.len() != Direct::WAVES || frequencies.contains(&0) || self.cycle > 0 {
            return None;
        }
        let steps = self.qualities[0].steps();
        let changes = std::array::from_fn(|wave| {
            // A large value, so that rounding does not matter.
            const LARGE: i32 = 64;
            let mut values = [0; AREA];
            values[frequencies[wave]] = LARGE;
            changes(&values, steps).map(|change| change as f32 / LARGE as f32)
        });
        let place = |at: usize| SCAN.iter().position(|place| usize::from(*place) == at);
        Some(Direct {
            changes,
            lighter: steps[0] as f32 / 64.0,
            unit: steps[1] as f32 / 8.0 / self.step,
            places: std::array::from_fn(|wave| place(frequencies[wave]).unwrap_or(0)),
        })
    }

    /// Finds the values for most blocks at once, without the search of
    /// `block`, or returns false. Dark and bright blocks move as a whole.
    #[inline(always)]
    fn direct(
        &self,
        known: &Direct,
        clean: &[u8; AREA],
        aim: &impl Aim,
        number: usize,
        out: &mut [i16; AREA],
    ) -> bool {
        let most = self.tolerance - Direct::MARGIN;
        // A loop, because `map` handles the pixels one at a time.
        let mut block = [0.0; AREA];
        for at in 0..AREA {
            block[at] = f32::from(clean[at]);
        }
        let distances = self.look(aim, number, &block);
        let mut values = [0.0; Direct::WAVES];
        for (value, distance) in values.iter_mut().zip(distances) {
            // One takes the fewest bits.
            let size = distance.abs();
            let fits = |value: &f32| (size - value * known.unit).abs() <= most;
            let Some(best) = [1.0, 0.0, 2.0].into_iter().find(fits) else {
                return false;
            };
            *value = best * distance.signum();
        }
        for (value, changes) in values.iter().zip(&known.changes) {
            for at in 0..AREA {
                block[at] += value * changes[at];
            }
        }
        let (low, high) = extremes(&block);
        let (below, above) = (-low, high - 255.0);
        let mut lighter = 0.0;
        if below > 0.0 || above > 0.0 {
            let up = ((below - self.slack) / known.lighter).ceil().max(0.0);
            let down = ((above - self.slack) / known.lighter).ceil().max(0.0);
            lighter = up - down;
            let change = lighter * known.lighter;
            if below - change > self.slack || above + change > self.slack {
                return false;
            }
            for pixel in &mut block {
                *pixel = (*pixel + change).clamp(0.0, 255.0);
            }
            // The end of the range cuts something off.
            let left = self.look(aim, number, &block);
            if left.iter().any(|left| left.abs() > most) {
                return false;
            }
        }
        *out = [0; AREA];
        out[0] = lighter as i16;
        for (value, &place) in values.iter().zip(&known.places) {
            out[place] = *value as i16;
        }
        true
    }

    /// How far the waves of a block are from their goals.
    #[inline(always)]
    fn look(&self, aim: &impl Aim, number: usize, block: &Block) -> [f32; AREA] {
        let Waves { frequencies, reach } = self.waves;
        let count = frequencies.len();
        let per_step = 1.0 / self.step;
        let mut found = [0.0; AREA];
        forward(block, frequencies, reach, &mut found[..count]);
        for value in &mut found {
            *value *= per_step;
        }
        let mut distances = found;
        aim.aim(number, &mut distances[..count]);
        for at in 0..AREA {
            distances[at] -= found[at];
        }
        distances
    }

    /// The values for one block, and whether all waves are right.
    #[inline(always)]
    fn block(
        &self,
        clean: &[u8; AREA],
        quality: Quality,
        aim: &impl Aim,
        number: usize,
    ) -> ([i32; AREA], bool) {
        let frequencies = self.waves.frequencies;
        let count = frequencies.len();
        let steps = quality.steps();
        let worth = steps.map(|step| step as f32 / 8.0);
        let worth = |place: usize| worth[usize::from(place > 0)];
        let first = frequencies.iter().position(|&place| place == 0);
        let mut values = [0; AREA];
        let mut pixels = [0.0; AREA];
        for at in 0..AREA {
            pixels[at] = f32::from(clean[at]);
        }
        let distances = self.look(aim, number, &pixels);
        let mut wanted = [0; AREA];
        for at in 0..AREA {
            wanted[at] = round(distances[at] * (self.step / worth(1)));
            // One step takes the fewest bits.
            let size = (distances[at] * (self.step / worth(1))).abs();
            if size > self.single.0 && size < self.single.1 {
                wanted[at] = distances[at].signum() as i32;
            }
        }
        for at in 0..count {
            values[frequencies[at]] = wanted[at];
        }
        if let Some(at) = first {
            values[0] = round(distances[at] * (self.step / worth(0)));
        }
        let (mut block, outside) = decode(clean, &values, steps);
        if outside as f32 > self.slack {
            // Very dark or bright: the whole block has to move.
            let mut moved = *clean;
            let place = (BLOCK, 0);
            modulate_block(
                &mut moved,
                place,
                self.waves,
                (self.step, self.slack),
                |values| {
                    aim.aim(number, values);
                },
            );
            let change = std::array::from_fn(|at| f32::from(moved[at]) - f32::from(clean[at]));
            let mut strengths = [0.0; AREA];
            forward(&change, &EVERY, BLOCK, &mut strengths);
            for (&place, strength) in EVERY.iter().zip(strengths) {
                let exact = strength / worth(place);
                values[place] = if frequencies.contains(&place) || exact.abs() > 0.6 {
                    round(exact)
                } else {
                    0
                };
            }
            block = decode(clean, &values, steps).0;
        }

        // The rounding of the pixels moves every wave a little, so one that is
        // nearly halfway between two meanings may be wrong. Another value for
        // one wave rounds differently for all; keep what gets better.
        let wrong = |distances: &[f32; AREA]| {
            let mut sum = 0;
            for distance in distances {
                sum += u32::from(distance.abs() > self.tolerance);
            }
            sum as usize
        };
        let mut distances = self.look(aim, number, &block);
        let mut left = wrong(&distances);
        let mut random = 0x9e37_79b9u32;
        let mut next = |below: usize| {
            random = random.wrapping_mul(0x2c1b_3c6d).wrapping_add(0x297a_2d39);
            (random >> 16) as usize % below
        };
        // One of the wrong ones moves to the other side of its goal.
        let turn = |values: &mut [i32; AREA], distances: &[f32; AREA], mut skip: usize| {
            for (distance, &place) in distances.iter().zip(frequencies) {
                if distance.abs() > self.tolerance {
                    if skip == 0 {
                        let change = round(distance * self.step / worth(place));
                        let least = distance.signum() as i32;
                        values[place] += if change == 0 { least } else { change };
                        return;
                    }
                    skip -= 1;
                }
            }
        };
        for attempt in 0..TRIES {
            if left == 0 {
                break;
            }
            let mut other = values;
            if attempt >= 4 && self.cycle > 0 {
                // A value that is a whole cycle away means the same, and is
                // only a little larger when it was one.
                let place = frequencies[next(count)];
                if other[place].abs() != 1 {
                    continue;
                }
                other[place] -= other[place] * self.cycle;
            } else {
                turn(&mut other, &distances, next(left));
            }
            let mut seen = self.look(aim, number, &decode(clean, &other, steps).0);
            let mut still = wrong(&seen);
            if still == 1 && attempt >= 4 {
                turn(&mut other, &seen, 0);
                seen = self.look(aim, number, &decode(clean, &other, steps).0);
                still = wrong(&seen);
            }
            if still < left || still == left && attempt < 4 {
                (values, distances, left) = (other, seen, still);
            }
        }
        (values, left == 0)
    }
}

/// A picture of the background.
pub(crate) struct Picture {
    hidden: Vec<u8>,
    pub luma: Vec<u8>,
}

/// The clean background, both as hidden frames and as brightness.
pub(crate) struct Clean {
    frames: Receiver<io::Result<Vec<u8>>>,
    luma: Prefetch,
    size: (usize, usize),
    /// The first round, when it fits in memory.
    kept: Option<Vec<Arc<Picture>>>,
    round: u64,
    number: u64,
    // The programs stop when this goes away.
    _encoder: Process,
    _decoder: Process,
}

/// The quality of the background (CRF). The noise of the data hides more than
/// this loses.
pub(crate) const QUALITY: u8 = 40;
/// What the user sees as the encoder.
pub(crate) const NAME: &str = "libvpx-vp9 for the background, built in for the data";
/// Samples per second of the sound, and samples per packet of AAC.
const SAMPLES: u64 = 48_000;
const PACKET: u64 = 1024;
/// The most pixels that get a thorough search: a minute on four slow cores.
const THOROUGH: u64 = 2_000_000_000;

/// The most memory for pictures of the background.
fn budget() -> u64 {
    let all = crate::diag::memory_bytes().unwrap_or(4 << 30);
    (all / 8).clamp(256 << 20, 3 << 30)
}

/// How the background is stored.
pub(crate) struct Economy {
    /// Frames per second.
    pub fps: u8,
    /// Frames for which a picture stays.
    pub hold: u32,
    pub crf: u8,
    /// The most bits per second, or zero when only the quality counts.
    pub limit: u64,
    /// The darkest that the background may be, and how far from white it stays.
    pub level: u8,
    /// Pictures between two key frames.
    pub interval: u32,
    /// Pictures in the whole video.
    pub pictures: u64,
}

impl Economy {
    /// The number of pictures after which the background starts again, for a
    /// background of `seconds`. Everything after that is a copy, so it only
    /// has to be read and encoded once.
    ///
    /// The sound of a round has to be a whole number of packets, or it would
    /// slowly get out of step. So a round can hold the background a few times,
    /// and end a fraction of a second early or late.
    fn round(&self, seconds: f64) -> Option<u64> {
        let samples = SAMPLES * u64::from(self.hold);
        let packet = PACKET * u64::from(self.fps);
        let unit = packet / gcd(samples, packet);
        let once = seconds * f64::from(self.fps) / f64::from(self.hold);
        let late = |round: u64, times: u32| (round as f64 - once * f64::from(times)).abs();
        let (round, _) = (1..=8)
            .map(|times| {
                let units = (once * f64::from(times) / unit as f64).round().max(1.0);
                let round = units as u64 * unit;
                let late = late(round, times) * f64::from(self.hold) / f64::from(self.fps);
                // Short rounds are best, if they end at about the right time.
                (round, late.max(0.3) * f64::from(times).sqrt())
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        (round < self.pictures).then_some(round)
    }

    /// The packets of sound in a round.
    fn packets(&self, round: u64) -> u64 {
        round * SAMPLES * u64::from(self.hold) / (PACKET * u64::from(self.fps))
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Sends the encoded background on to the decoder, and hides it. `store` gets
/// the first round when it has to be sent again and again.
fn relay(
    coded: impl Read,
    mut pipe: impl Write,
    width: usize,
    mut store: Option<File>,
    ready: &mpsc::Sender<io::Result<Vec<u8>>>,
) -> io::Result<()> {
    let mut coded = io::BufReader::with_capacity(1 << 20, coded);
    let mut head = [0; 32];
    coded.read_exact(&mut head)?;
    pipe.write_all(&head)?;
    let mut time = 0u64;
    // Returns whether anyone still wants more.
    let mut send = |frame: &[u8]| -> io::Result<bool> {
        let hidden = vp9::hide(frame, width)
            .ok_or_else(|| io::Error::other("unknown kind of VP9 stream"))?;
        if ready.send(Ok(hidden)).is_err() {
            return Ok(false);
        }
        pipe.write_all(&(frame.len() as u32).to_le_bytes())?;
        pipe.write_all(&time.to_le_bytes())?;
        pipe.write_all(frame)?;
        pipe.flush()?;
        time += 1;
        Ok(true)
    };
    let mut sizes = Vec::new();
    while let Some(size) = next_size(&mut coded)? {
        let mut frame = vec![0; size];
        coded.read_exact(&mut frame)?;
        if let Some(store) = &mut store {
            store.write_all(&frame)?;
            sizes.push(size);
        }
        if !send(&frame)? {
            return Ok(());
        }
    }
    let Some(mut store) = store.filter(|_| !sizes.is_empty()) else {
        return Ok(());
    };
    loop {
        store.seek(SeekFrom::Start(0))?;
        let mut stored = io::BufReader::with_capacity(1 << 20, &store);
        for &size in &sizes {
            let mut frame = vec![0; size];
            stored.read_exact(&mut frame)?;
            if !send(&frame)? {
                return Ok(());
            }
        }
    }
}

/// The size of the next frame, or nothing at the end.
fn next_size(coded: &mut impl BufRead) -> io::Result<Option<usize>> {
    if coded.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut head = [0; 12];
    coded.read_exact(&mut head)?;
    let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    Ok(Some(size as usize))
}

/// Gives a background its size, and keeps it `level` away from black and white.
pub(crate) fn filters((width, height): (usize, usize), level: u8) -> String {
    let scale = format!("scale={width}:{height}:flags=bicubic,setsar=1,format=yuv420p");
    match level {
        0 => scale,
        low => format!("{scale},lutyuv=y=clip(val\\,{low}\\,{})", 255 - low),
    }
}

impl Clean {
    /// `dir` is for temporary files, and `round` is the number of pictures
    /// after which the background starts again.
    pub fn start(
        tools: &Tools,
        path: &Path,
        (width, height): (usize, usize),
        economy: &Economy,
        round: Option<u64>,
        dir: &Path,
    ) -> Result<Self> {
        let length = width * height;
        // The hidden frames are far smaller than the brightness.
        let budget = if round.is_some() { budget() } else { 0 };
        let pictures = round.unwrap_or(0).saturating_mul(length as u64);
        let keep = round.is_some() && pictures <= budget;
        let store = (round.is_some() && !keep)
            .then(|| tempfile::tempfile_in(dir))
            .transpose()
            .with_context(|| format!("could not create a temporary file in {}", dir.display()))?;
        let mut cmd = tools.command();
        let scale = filters((width, height), economy.level);
        let rate = format!("{}/{}", economy.fps, economy.hold);
        // A thorough search halves the size and takes over twice the time.
        let work = economy.pictures.min(round.unwrap_or(u64::MAX)) * length as u64;
        let (deadline, speed) = if economy.limit == 0 && work < THOROUGH {
            ("good", "4")
        } else {
            ("realtime", "8")
        };
        cmd.args(["-stream_loop", "-1", "-i"])
            .arg(local_path(path))
            .args(["-an", "-sn", "-dn", "-vf", &scale, "-r", &rate])
            .args(tools.frame_sync_cfr_args()?)
            .stdin(Stdio::null());
        if let Some(round) = round {
            cmd.args(["-frames:v", &round.to_string()]);
        }
        cmd.args(["-c:v", "libvpx-vp9", "-pix_fmt", "yuv420p"])
            .args(["-deadline", deadline, "-cpu-used", speed])
            .args(["-crf", &economy.crf.to_string()])
            .args(["-b:v", &economy.limit.to_string()])
            .args(["-g", &economy.interval.to_string()])
            .args(["-error-resilient", "default", "-lag-in-frames", "0"])
            .args(["-auto-alt-ref", "0", "-aq-mode", "0"])
            .args(["-row-mt", "1", "-tile-columns", "2"])
            .args(["-threads:v", &tools.threads.to_string()])
            .args(["-flush_packets", "1", "-f", "ivf", "pipe:1"])
            .stdout(Stdio::piped());
        let mut encoder = tools.spawn(cmd)?;
        let coded = encoder
            .child
            .stdout
            .take()
            .context("missing FFmpeg stdout")?;
        let mut cmd = tools.command();
        let frame_sync = tools.frame_sync_args()?;
        cmd.args(["-threads", &tools.threads.to_string()])
            .args(["-f", "ivf", "-i", "pipe:0", "-an"])
            .args(["-vf", "format=yuv420p,extractplanes=y"])
            .args(frame_sync)
            .args(["-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut decoder = tools.spawn(cmd)?;
        let luma = decoder
            .child
            .stdout
            .take()
            .context("missing FFmpeg stdout")?;
        let pipe = decoder.child.stdin.take().context("missing FFmpeg stdin")?;

        // The brightness arrives later than the frame it belongs to, so there
        // is no limit here; the pipes hold back the encoder.
        let (ready, frames) = mpsc::channel();
        std::thread::spawn(move || {
            if let Err(error) = relay(coded, pipe, width, store, &ready) {
                let _ = ready.send(Err(error));
            }
        });
        Ok(Self {
            frames,
            luma: Prefetch::new(luma),
            size: (width, height),
            kept: keep.then(Vec::new),
            round: round.unwrap_or(u64::MAX),
            number: 0,
            _encoder: encoder,
            _decoder: decoder,
        })
    }

    pub fn next(&mut self) -> Result<Arc<Picture>> {
        let place = (self.number % self.round) as usize;
        self.number += 1;
        if let Some(picture) = self.kept.as_ref().and_then(|kept| kept.get(place)) {
            return Ok(picture.clone());
        }
        let hidden = self
            .frames
            .recv()
            .context("the background encoder stopped")?
            .context("could not read the encoded background")?;
        let mut luma = vec![0; self.size.0 * self.size.1];
        self.luma
            .read_exact(&mut luma)
            .context("could not read the encoded background")?;
        let picture = Arc::new(Picture { hidden, luma });
        if let Some(kept) = &mut self.kept {
            kept.push(picture.clone());
        }
        Ok(picture)
    }
}

/// The sound of a background.
pub(crate) struct Sound<'a> {
    pub path: &'a Path,
    /// Bits per second.
    pub rate: &'a str,
}

/// Encodes the sound of one round, which is then repeated without encoding it
/// again.
fn sound_round(
    tools: &Tools,
    sound: &Sound,
    economy: &Economy,
    round: u64,
    dir: &Path,
) -> Result<TempPath> {
    let file = tempfile::Builder::new()
        .prefix(".file2video-")
        .suffix(".aac")
        .tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))?
        .into_temp_path();
    let mut cmd = tools.command();
    cmd.args(["-y", "-stream_loop", "-1", "-i"])
        .arg(local_path(sound.path))
        .args(["-map", "0:a:0", "-af", "aresample=async=1:first_pts=0"])
        .args(["-ar", &SAMPLES.to_string(), "-ac", "2"])
        .args(["-c:a", "aac", "-b:a", sound.rate])
        .args(["-frames:a", &economy.packets(round).to_string()])
        .args(["-f", "adts"])
        .arg(local_path(&file))
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    tools.spawn(cmd)?.finish()?;
    Ok(file)
}

/// Starts everything that writes a video over a background.
pub(crate) fn start(
    tools: &Tools,
    path: &Path,
    size: (usize, usize),
    economy: &Economy,
    sound: Option<&str>,
    output: &Path,
    dir: &Path,
) -> Result<(Clean, Muxer)> {
    let round = tools
        .duration(path)
        .and_then(|seconds| economy.round(seconds));
    let clean = Clean::start(tools, path, size, economy, round, dir)?;
    let sound = sound
        .filter(|_| tools.has_sound(path))
        .map(|rate| Sound { path, rate });
    let muxer = Muxer::start(tools, size, economy, sound, round, output, dir)?;
    Ok((clean, muxer))
}

/// The start of a simple file with the frames of a codec (`VP90` or `H264`),
/// each with its time. FFmpeg needs those to add sound of the right length.
pub(crate) fn ivf_head(
    codec: &[u8; 4],
    (width, height): (usize, usize),
    fps: u8,
) -> Result<Vec<u8>> {
    ensure!(width.max(height) < 1 << 16, "the video is too large");
    let mut head = b"DKIF\0\0\x20\0".to_vec();
    head.extend_from_slice(codec);
    head.extend_from_slice(&(width as u16).to_le_bytes());
    head.extend_from_slice(&(height as u16).to_le_bytes());
    head.extend_from_slice(&u32::from(fps).to_le_bytes());
    head.extend_from_slice(&1u32.to_le_bytes());
    head.extend_from_slice(&[0; 8]);
    Ok(head)
}

/// Sends finished frames to FFmpeg, which adds the sound and writes the MP4.
pub(crate) struct Muxer {
    pipe: io::BufWriter<std::process::ChildStdin>,
    process: Process,
    frames: u64,
    /// FFmpeg reads the sound from here until it is done.
    _sound: Option<TempPath>,
}

impl Muxer {
    /// The sound repeats until the frames end.
    fn start(
        tools: &Tools,
        size: (usize, usize),
        economy: &Economy,
        sound: Option<Sound>,
        round: Option<u64>,
        output: &Path,
        dir: &Path,
    ) -> Result<Self> {
        let mut cmd = tools.command();
        cmd.args(["-y", "-f", "ivf", "-i", "pipe:0"]);
        let mut ready = None;
        if let Some(sound) = &sound {
            cmd.args(["-stream_loop", "-1"]);
            let codec = if let Some(round) = round {
                let file = sound_round(tools, sound, economy, round, dir)?;
                cmd.args(["-f", "aac", "-i"]).arg(local_path(&file));
                ready = Some(file);
                // FFmpeg only finds this out by itself for some kinds of MP4.
                ["-c:a", "copy", "-bsf:a", "aac_adtstoasc"].as_slice()
            } else {
                cmd.arg("-i").arg(local_path(sound.path));
                &["-c:a", "aac", "-b:a", sound.rate]
            };
            cmd.args(["-map", "0:v", "-map", "1:a:0", "-shortest"])
                .args(codec);
        }
        let index = crate::mp4::index_flags(crate::youtube::follows(output)?);
        cmd.args(["-c:v", "copy", "-movflags", index, "-f", "mp4"])
            .arg(local_path(output))
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
        let mut process = tools.spawn(cmd)?;
        let pipe = process.child.stdin.take().context("missing FFmpeg stdin")?;
        let mut pipe = io::BufWriter::with_capacity(1 << 20, pipe);
        pipe.write_all(&ivf_head(b"VP90", size, economy.fps)?)?;
        Ok(Self {
            pipe,
            process,
            frames: 0,
            _sound: ready,
        })
    }

    pub fn push(&mut self, frame: &[u8]) -> Result<()> {
        let mut send = || {
            self.pipe.write_all(&(frame.len() as u32).to_le_bytes())?;
            self.pipe.write_all(&self.frames.to_le_bytes())?;
            self.pipe.write_all(frame)
        };
        send().context("could not send a frame to FFmpeg")?;
        self.frames += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<u64> {
        let pipe = self.pipe.into_inner().map_err(|error| error.into_error());
        match pipe {
            Ok(pipe) => drop(pipe),
            Err(error) => return Err(self.process.explain(error.into())),
        }
        self.process.finish()?;
        Ok(self.frames)
    }
}

/// Lays data over the background and writes the video. Returns the number of
/// frames.
///
/// `feed` gets a function that takes the data of one picture after the other,
/// and `draw` makes the frame of one from the data and the brightness below.
/// Every picture stays for `hold` frames.
pub(crate) fn lay<T: Send + Sync>(
    mut clean: Clean,
    mut muxer: Muxer,
    hold: u32,
    journal: Option<&Journal>,
    draw: impl Fn(&T, &Picture) -> Vec<u8> + Sync + Send,
    mut show: impl FnMut(u64) -> Result<()> + Send,
    feed: impl FnOnce(&mut dyn FnMut(T) -> Result<()>) -> Result<()>,
) -> Result<u64> {
    let batch = rayon::current_num_threads().max(2);
    let started = Instant::now();
    std::thread::scope(|scope| -> Result<u64> {
        let (pictures, incoming) = mpsc::sync_channel::<T>(2 * batch);
        let (prepared, batches) = mpsc::sync_channel(1);
        // Every frame, the size of the background in it, and whether an earlier
        // job made it.
        let (finished, frames) = mpsc::sync_channel::<Vec<(Vec<u8>, usize, bool)>>(1);
        // Collects what belongs together.
        let collector = scope.spawn(move || -> Result<[Watch; 2]> {
            let [mut data, mut background] = <[Watch; 2]>::default();
            loop {
                let mut group = Vec::with_capacity(batch);
                while group.len() < batch {
                    let Ok(data) = data.time(|| incoming.recv()) else {
                        break;
                    };
                    group.push((data, background.time(|| clean.next())?));
                }
                if group.is_empty() || prepared.send(group).is_err() {
                    return Ok([data, background]);
                }
            }
        });
        let drawer = scope.spawn(move || {
            let mut drawing = Watch::default();
            let mut hidden = 0;
            // Every picture depends on the background of the one before it, so
            // one difference ends this.
            let mut number = 0;
            let mut earlier = journal;
            for group in batches {
                let frames = drawing.time(|| {
                    let old: Vec<Option<Vec<u8>>> = group
                        .iter()
                        .map(|(_, picture)| {
                            let frame = earlier?.get(number, &picture.hidden);
                            number += 1;
                            if frame.is_none() {
                                earlier = None;
                            }
                            frame
                        })
                        .collect();
                    group
                        .par_iter()
                        .zip(old)
                        .map(|((data, picture), old)| {
                            let below = picture.hidden.len();
                            if let Some(frame) = old {
                                return (frame, below, true);
                            }
                            let frame = vp9::bundle(&[&picture.hidden, &draw(data, picture)]);
                            (frame, below, false)
                        })
                        .collect()
                });
                hidden += group
                    .iter()
                    .map(|(_, picture)| picture.hidden.len() as u64)
                    .sum::<u64>();
                if finished.send(frames).is_err() {
                    break;
                }
            }
            (drawing, hidden)
        });
        let writer = scope.spawn(move || -> Result<(u64, Watch, u64)> {
            let mut writing = Watch::default();
            let mut bytes = 0;
            let mut number = 0;
            for group in frames {
                writing.time(|| -> Result<()> {
                    for (frame, below, old) in &group {
                        if let Some(journal) = journal {
                            journal.put(number, frame, *below, *old);
                            number += 1;
                        }
                        bytes += frame.len() as u64;
                        muxer.push(frame)?;
                        for _ in 1..hold {
                            muxer.push(&vp9::AGAIN)?;
                        }
                    }
                    Ok(())
                })?;
                show(muxer.frames)?;
            }
            let written = writing.time(|| muxer.finish())?;
            Ok((written, writing, bytes))
        });
        let fed = feed(&mut |data| {
            ensure!(
                pictures.send(data).is_ok(),
                "the video could not be written"
            );
            Ok(())
        });
        drop(pictures);
        // The first one that failed knows why.
        let collected = collector.join().expect("a thread stopped");
        let (drawing, hidden) = drawer.join().expect("a thread stopped");
        let (written, writing, bytes) = writer.join().expect("a thread stopped")?;
        let [data, background] = collected?;
        fed?;
        crate::log::note(format_args!(
            "Time: {:.2} s in all; waiting for the background {:.2} s, waiting for data {:.2} s, drawing {:.2} s, writing {:.2} s (these overlap)",
            started.elapsed().as_secs_f64(),
            background.seconds(),
            data.seconds(),
            drawing.seconds(),
            writing.seconds(),
        ));
        crate::details::window(
            crate::details::Group::Result,
            "Where the time went",
            &format!(
                "waiting for the background {:.1} s, waiting for data {:.1} s, drawing {:.1} s, writing {:.1} s (these overlap)",
                background.seconds(),
                data.seconds(),
                drawing.seconds(),
                writing.seconds(),
            ),
        );
        let all = DRAWING.load(Ordering::Relaxed).max(1) as f64;
        crate::log::note(format_args!(
            "Of the drawing, {:.0}% was finding the values of the pattern",
            100.0 * COUNTING.load(Ordering::Relaxed) as f64 / all
        ));
        crate::log::note(format_args!(
            "Pictures: {} bytes for the data, {hidden} bytes for the background; the rest of the file is sound and the index",
            bytes.saturating_sub(hidden)
        ));
        Ok(written)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lattice::Grid;
    use std::process::Command;

    /// The brightness of a video that FFmpeg reads.
    fn read(packets: &[Vec<u8>], (width, height): (usize, usize)) -> Result<Vec<u8>> {
        let mut data = ivf_head(b"VP90", (width, height), 30).unwrap();
        for (packet, time) in packets.iter().zip(0u64..) {
            data.extend_from_slice(&(packet.len() as u32).to_le_bytes());
            data.extend_from_slice(&time.to_le_bytes());
            data.extend_from_slice(packet);
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ivf");
        std::fs::write(&path, data).unwrap();
        let output = Command::new("ffmpeg")
            .args(["-v", "warning", "-i"])
            .arg(&path)
            .args([
                "-vf",
                "format=yuv420p,extractplanes=y",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .context("could not run FFmpeg")?;
        let said = String::from_utf8_lossy(&output.stderr);
        ensure!(
            output.status.success() && said.is_empty(),
            "FFmpeg: {}, {said:?}",
            output.status
        );
        Ok(output.stdout)
    }

    #[test]
    fn a_round_has_whole_packets_of_sound() {
        for (fps, hold) in [
            (30, 8),
            (30, 1),
            (24, 6),
            (25, 7),
            (60, 16),
            (50, 1),
            (15, 4),
        ] {
            for seconds in [0.4, 3.0, 7.3, 20.0, 61.7, 600.1] {
                let economy = Economy {
                    fps,
                    hold,
                    crf: 40,
                    limit: 1,
                    level: 0,
                    interval: 1,
                    pictures: 1 << 40,
                };
                let round = economy.round(seconds).unwrap();
                let hold = u64::from(hold);
                assert_eq!(round * hold * SAMPLES % (PACKET * u64::from(fps)), 0);
                let sound = economy.packets(round) * PACKET * u64::from(fps);
                assert_eq!(sound, round * hold * SAMPLES);
                // It ends about where the background does.
                let time = (round * hold) as f64 / f64::from(fps);
                let times = (time / seconds).round().max(1.0);
                let late = (time - times * seconds).abs();
                assert!(
                    late < 1.1 || seconds < 1.0,
                    "{fps} {hold} {seconds}: {late}"
                );
                let short = Economy {
                    pictures: round,
                    ..economy
                };
                assert_eq!(short.round(seconds), None);
            }
        }
    }

    struct Halves;

    impl Aim for Halves {
        fn aim(&self, block: usize, values: &mut [f32]) {
            for (value, at) in values.iter_mut().zip(0..) {
                *value = crate::lattice::middle(*value, block >> at & 1 == 1);
            }
        }
    }

    #[test]
    fn most_blocks_need_no_search() {
        let mut random = 1u32;
        let mut next = |below: u32| {
            random = random.wrapping_mul(0x2c1b_3c6d).wrapping_add(0x297a_2d39);
            (random >> 8) % below
        };
        let (width, height) = (512, 256);
        let step = 240.0;
        let quality = Quality::new(step / 2.0);
        let shape = Shape {
            size: (width, height),
            waves: Waves::new(1, Direct::WAVES),
            step,
            slack: step / 16.0,
            tolerance: 0.3,
            single: (0.3, 1.7),
            cycle: 0,
            ends: Ends::Early,
            qualities: vec![quality, quality.finer(0.6)],
        };
        let direct = shape.prepare().unwrap();
        let (mut found, mut moved, blocks) = (0, 0, 2000);
        for number in 0..blocks {
            // Everything from dark to bright, with more or less of a slope.
            let (base, slope) = (next(256), next(12));
            let clean: [u8; AREA] = std::array::from_fn(|at| {
                (base + slope * (at % BLOCK) as u32 + next(9)).min(255) as u8
            });
            let mut out = [0; AREA];
            if !shape.direct(&direct, &clean, &Halves, number, &mut out) {
                continue;
            }
            found += 1;
            moved += u32::from(out[0] != 0);
            let mut values = [0; AREA];
            for (value, &place) in out.iter().zip(&SCAN) {
                values[usize::from(place)] = i32::from(*value);
            }
            let (block, outside) = decode(&clean, &values, quality.steps());
            assert!(outside as f32 <= shape.slack + 2.0);
            let left = shape.look(&Halves, number, &block);
            assert!(left.iter().all(|left| left.abs() <= shape.tolerance));
        }
        assert!(found > blocks / 2 && moved > 100, "{found} {moved}");
    }

    struct Thirds;

    impl Aim for Thirds {
        fn aim(&self, block: usize, values: &mut [f32]) {
            for (value, at) in values.iter_mut().zip(0..) {
                let goal = ((block * 7 + at * at * 5) % 11 % 3) as f32;
                *value = goal + 3.0 * ((*value - goal) / 3.0).round();
            }
        }
    }

    /// Compares what FFmpeg makes of a frame over grey with what is expected.
    /// Gives the first difference.
    fn check(size: (usize, usize), luma: &[u8], intensity: i16) -> Result<()> {
        let shape = Grid::thirds(size.0, size.1, intensity).unwrap().shape();
        let (values, parts) = shape.values(luma, &Thirds);
        let data = shape.draw(luma, &Thirds);
        let seen = read(&[vp9::bundle(&[&vp9::grey(size.0, size.1), &data])], size)?;
        ensure!(
            seen.len() == luma.len(),
            "{size:?}, {intensity}: {} pixels",
            seen.len()
        );
        let across = size.0.div_ceil(BLOCK);
        for (block, coded) in values.as_chunks::<AREA>().0.iter().enumerate() {
            let mut values = [0; AREA];
            for (value, &place) in coded.iter().zip(&SCAN) {
                values[usize::from(place)] = i32::from(*value);
            }
            let quality = shape.qualities[usize::from(parts[block])];
            let (pixels, _) = decode(&[128; AREA], &values, quality.steps());
            let (row, column) = (block / across * BLOCK, block % across * BLOCK);
            for (at, pixel) in pixels.iter().enumerate() {
                let (x, y) = (column + at % BLOCK, row + at / BLOCK);
                if x < size.0 && y < size.1 {
                    // Rosetta on a Mac seems to say now and then that two equal
                    // floating point numbers are not equal. Comparing the bits
                    // is at least as strict.
                    let seen = f32::from(seen[y * size.0 + x]).to_bits();
                    let pixel = pixel.to_bits();
                    ensure!(
                        seen == pixel,
                        "{size:?}, {intensity}, block {block}: {seen:#x} is not {pixel:#x}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn decoders_make_exactly_the_same_pixels() {
        check((200, 104), &vec![128; 200 * 104], 40).unwrap();
        // Hard edges need large values and several qualities, and every size
        // is divided in another way.
        let sizes = (0..18).map(|at| (330 + 26 * at, 290 + 14 * (at * 5 % 18)));
        // The message of a panic on another thread can get lost, so give it back.
        let check_all = |size: (usize, usize)| -> Result<()> {
            let mut random = 7u32;
            let luma: Vec<u8> = (0..size.0 * size.1)
                .map(|at| {
                    let (x, y) = (at % size.0, at / size.0);
                    random = random.wrapping_mul(0x2c1b_3c6d).wrapping_add(0x297a_2d39);
                    match (x / 40 + y / 24) % 3 {
                        0 => 100,
                        1 => (random >> 31) as u8 * 255,
                        _ => (random >> 24) as u8,
                    }
                })
                .collect();
            for intensity in [5, 12, 40] {
                check(size, &luma, intensity)?;
            }
            Ok(())
        };
        let sizes: Vec<_> = sizes.collect();
        sizes.into_par_iter().try_for_each(check_all).unwrap();
    }
}
