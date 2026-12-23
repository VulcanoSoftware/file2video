//! The dense stealth layer. It writes data straight into the coefficients of
//! H.264's own 8x8 transform, so the video encoder spends its bits on data
//! instead of on a pattern it has to approximate.
//!
//! Two coefficients together carry one byte. Their values, counted in steps,
//! form a point (a, b), and the byte is `(11a + 12b) mod 265`. With that rule
//! every byte has a point within 11 steps of any background value (a perfect
//! code), so the encoder only nudges the background to the nearest one, and
//! reading the byte does not take the background.
//!
//! Every frame carries data, unless the user accepts [gaps](Grid::gaps): then
//! every [`PERIOD`]th frame is plain. The others are predicted from those only,
//! so the noise of one frame is never paid for again in the next, but it
//! visibly blinks. A constant quantiser that is finer than the step bounds the
//! error, which is why little parity is enough.

use crate::ecc;
use crate::format::{TRANSPORT_SIZE, filler, parse_transport, validate_resolution};
use crate::stealth::{INTENSITIES, MARKER, resembles_marker};
use crate::video::Progress;
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::io::Read;
use std::sync::OnceLock;

/// What the transport header records as the modulation depth of this layer.
pub const SYMBOL_BITS: usize = 8;
/// The side of the transform block.
pub const BLOCK: usize = 8;
const AREA: usize = BLOCK * BLOCK;
/// Points on the lattice with different meanings; the first 256 are bytes.
const POINTS: i32 = 265;
/// With gaps: one plain frame, then `PERIOD - 1` data frames.
const PERIOD: usize = 8;
/// With gaps: frames between key frames. A group also ends with a plain frame,
/// because the frame before a key frame serves as a reference.
const GROUP: usize = 32 * PERIOD + 1;
const GROUP_DATA: usize = 32 * (PERIOD - 1);
/// With fewer, whole macroblocks differ so little from the background that
/// x264 skips them.
const MIN_COEFFICIENTS: usize = 6;
const MAX_COEFFICIENTS: usize = 28;
const HEADER_BYTES: usize = MARKER.len() + TRANSPORT_SIZE;
const OPENING_BYTES: usize = HEADER_BYTES + ecc::WORD;
/// Parity symbols per codeword unless the user chooses another number.
pub const PARITY: u8 = 16;

type Block = [f32; AREA];

/// The layer's layout, which follows from the resolution and the intensity.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub width: usize,
    pub height: usize,
    pub intensity: i16,
    /// Whether some frames are plain, which makes the video smaller.
    pub gaps: bool,
    columns: usize,
    rows: usize,
    /// The distance between two values of a coefficient.
    step: f32,
    /// Coefficients in use per block; always even.
    coefficients: usize,
    /// Consecutive bytes lie this many slots apart, so that damage in one
    /// spot of the picture is spread over many codewords.
    stride: usize,
}

/// The coefficients in the order they are used: low frequencies first, as
/// (row, column) of the transform.
fn order() -> &'static [usize; AREA] {
    static ORDER: OnceLock<[usize; AREA]> = OnceLock::new();
    ORDER.get_or_init(|| {
        let mut order: [usize; AREA] = std::array::from_fn(|index| index);
        order.sort_by_key(|index| {
            let (v, u) = (index / BLOCK, index % BLOCK);
            (v + u, v.abs_diff(u), v)
        });
        order
    })
}

/// The basis functions of the orthonormal DCT, one row per frequency.
fn basis() -> &'static [[f32; BLOCK]; BLOCK] {
    static BASIS: OnceLock<[[f32; BLOCK]; BLOCK]> = OnceLock::new();
    BASIS.get_or_init(|| {
        std::array::from_fn(|frequency| {
            std::array::from_fn(|at| {
                let scale: f64 = if frequency == 0 { 0.125 } else { 0.25 };
                let angle = (2 * at + 1) as f64 * frequency as f64 * std::f64::consts::PI / 16.0;
                (scale.sqrt() * angle.cos()) as f32
            })
        })
    })
}

fn transpose(block: &Block) -> Block {
    std::array::from_fn(|index| block[index % BLOCK * BLOCK + index / BLOCK])
}

/// Transforms the columns and transposes; twice gives the whole transform.
fn forward_pass(block: &Block, basis: &[[f32; BLOCK]; BLOCK]) -> Block {
    let mut out = [0.0; AREA];
    for (row, wave) in out.as_chunks_mut::<BLOCK>().0.iter_mut().zip(basis) {
        for (line, weight) in block.as_chunks::<BLOCK>().0.iter().zip(wave) {
            for (sum, value) in row.iter_mut().zip(line) {
                *sum += weight * value;
            }
        }
    }
    transpose(&out)
}

fn inverse_pass(block: &Block, basis: &[[f32; BLOCK]; BLOCK]) -> Block {
    let mut out = [0.0; AREA];
    for (line, wave) in block.as_chunks::<BLOCK>().0.iter().zip(basis) {
        for (row, weight) in out.as_chunks_mut::<BLOCK>().0.iter_mut().zip(wave) {
            for (sum, value) in row.iter_mut().zip(line) {
                *sum += weight * value;
            }
        }
    }
    transpose(&out)
}

fn forward(block: &Block) -> Block {
    forward_pass(&forward_pass(block, basis()), basis())
}

fn inverse(block: &Block) -> Block {
    inverse_pass(&inverse_pass(block, basis()), basis())
}

const fn meaning(a: i32, b: i32) -> i32 {
    (11 * a + 12 * b).rem_euclid(POINTS)
}

/// For every difference in meaning the shortest move that makes it.
const MOVES: [(i8, i8); POINTS as usize] = {
    let mut moves = [(0, 0); POINTS as usize];
    let mut a = -11i32;
    while a <= 11 {
        let mut b = -11i32;
        while b <= 11 {
            if a.abs() + b.abs() <= 11 {
                moves[meaning(a, b) as usize] = (a as i8, b as i8);
            }
            b += 1;
        }
        a += 1;
    }
    moves
};

/// The point that means `byte`, close to the pair of coefficients.
fn nearest(first: f32, second: f32, byte: u8) -> (f32, f32) {
    let (a, b) = (first.round() as i32, second.round() as i32);
    let (da, db) = MOVES[(i32::from(byte) - meaning(a, b)).rem_euclid(POINTS) as usize];
    ((a + i32::from(da)) as f32, (b + i32::from(db)) as f32)
}

/// The byte at a pair of coefficients. The nine points without a byte only
/// appear through damage; any answer is as good as another then.
fn decide(first: f32, second: f32) -> u8 {
    meaning(first.round() as i32, second.round() as i32) as u8
}

const fn coprime(mut a: usize, mut b: usize) -> bool {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a == 1
}

impl Grid {
    pub fn new(width: usize, height: usize, intensity: i16) -> Result<Self> {
        validate_resolution(width, height)?;
        ensure!(
            INTENSITIES.contains(&intensity),
            "the stealth intensity must be in {}..={}",
            INTENSITIES.start(),
            INTENSITIES.end()
        );
        let (columns, rows) = (width / BLOCK, height / BLOCK);
        // Steps below 4 drown in the rounding of the pixels, so faint layers
        // use fewer coefficients instead. The sum of the changes then follows
        // the intensity the way the levels of the other layers do.
        let step = (f32::from(intensity) / 5.0).round().max(4.0);
        let share = (0.6 * f32::from(intensity) / (4.6 * step)).powi(2);
        let coefficients = ((share * AREA as f32 / 2.0).round() as usize * 2)
            .clamp(MIN_COEFFICIENTS, MAX_COEFFICIENTS);
        let slots = columns * rows * coefficients / 2;
        ensure!(
            slots >= OPENING_BYTES,
            "the video is too small for the dense stealth layer at this intensity"
        );
        let stride = (slots * 618 / 1000..slots)
            .find(|&stride| coprime(stride, slots))
            .unwrap_or(1);
        Ok(Self {
            width,
            height,
            intensity,
            gaps: false,
            columns,
            rows,
            step,
            coefficients,
            stride,
        })
    }

    pub fn frame_bytes(&self) -> usize {
        self.columns * self.rows * self.coefficients / 2
    }

    /// Whether `size` bytes are enough for this layer. Its frames are full
    /// whatever they hold, so a tiny file is smaller in the other layer.
    pub fn suits(&self, size: u64) -> bool {
        size >= self.frame_bytes() as u64 / 8
    }

    /// The coarsest quantiser that left less than one wrong byte per codeword
    /// on average in measured round trips; the default parity corrects 8. A
    /// coarser one with more parity ends up larger. The rounding of the
    /// pixels weighs more on small steps.
    pub fn safe_qp(&self, parity: usize) -> u8 {
        /// H.264's quantiser steps for QP 0 to 5; every 6 more double them.
        const STEPS: [f32; 6] = [0.625, 0.6875, 0.8125, 0.875, 1.0, 1.125];
        let limit = 1.02 * self.step - 2.34;
        let fits = |qp: &u8| STEPS[usize::from(qp % 6)] * f32::from(1u16 << (qp / 6)) <= limit;
        let qp = (0..=51).take_while(fits).last().unwrap_or(0);
        let margin = match parity {
            0..8 => 3,
            8..16 => 2,
            _ => 0,
        };
        qp.saturating_sub(margin + u8::from(self.coefficients < 14))
    }

    /// The x264 settings this layer is made for: exact rounding, one
    /// quantiser for all frames, coarse quantisation of every coefficient
    /// that carries no data, and data frames that nothing refers to.
    pub fn x264_params(&self, qp: u8, preset: &str) -> String {
        let used = &order()[..self.coefficients];
        let list = |values: &mut dyn Iterator<Item = u8>| {
            values
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
                .join(",")
        };
        let large = list(&mut (0..AREA).map(|index| if used.contains(&index) { 16 } else { 80 }));
        let small = list(&mut [12; 16].into_iter());
        let chroma = list(&mut [64; 16].into_iter());
        // Weighing the real cost of a block saves about 15%; only the
        // fastest presets go without.
        let search = if matches!(preset, "ultrafast" | "superfast") {
            ""
        } else {
            ":subme=7"
        };
        // Without plain frames, averaging two frames halves the noise in a
        // prediction, and blocks for which that is still too noisy are
        // predicted from within.
        let (group, references, partitions) = if self.gaps {
            (GROUP, 1, "none")
        } else {
            (250, 3, "i8x8")
        };
        format!(
            "qp={qp}:ipratio=1:pbratio=1:aq-mode=0:mbtree=0:scenecut=0:bframes={}:b-adapt=0:b-pyramid=0:keyint={group}:min-keyint={group}:open-gop=0:weightp=0:ref={references}:cabac=1:8x8dct=1:trellis=0:no-psy=1:no-deblock=1:no-dct-decimate=1:no-fast-pskip=1:deadzone-inter=0:deadzone-intra=0:partitions={partitions}:cqm8p={large}:cqm8i={large}:cqm4py={small}:cqm4iy={small}:cqm4pc={chroma}:cqm4ic={chroma}{search}",
            PERIOD - 1
        )
    }

    fn slot(&self, index: usize) -> usize {
        (index as u64 * self.stride as u64 % self.frame_bytes() as u64) as usize
    }

    /// Whether frame `index` of the video carries no data.
    pub fn is_plain(&self, index: u64) -> bool {
        self.gaps && (index % GROUP as u64).is_multiple_of(PERIOD as u64)
    }

    /// The length of a video with `data` data frames. With gaps it also ends
    /// with a plain frame, so that no data frame is used as a reference.
    pub fn total_frames(&self, data: u64) -> u64 {
        if !self.gaps {
            return data;
        }
        let last = data.saturating_sub(1);
        let (groups, rest) = (last / GROUP_DATA as u64, last % GROUP_DATA as u64);
        groups * GROUP as u64 + rest + rest / (PERIOD as u64 - 1) + 3
    }

    /// Writes `payload` into the brightness of a frame. Noise fills the rest
    /// of a short payload, because x264 skips macroblocks that hardly differ
    /// from their prediction.
    pub fn modulate(&self, image: &mut [u8], payload: &[u8]) {
        let mut slots = vec![0; self.frame_bytes()];
        let bytes = payload.iter().copied().chain(filler());
        for (index, byte) in (0..slots.len()).zip(bytes) {
            slots[self.slot(index)] = byte;
        }
        let per_block = self.coefficients / 2;
        image[..self.width * self.rows * BLOCK]
            .par_chunks_mut(self.width * BLOCK)
            .zip(slots.par_chunks(self.columns * per_block))
            .for_each(|(strip, slots)| {
                for (column, bytes) in slots.chunks_exact(per_block).enumerate() {
                    self.modulate_block(strip, column * BLOCK, bytes);
                }
            });
    }

    fn modulate_block(&self, strip: &mut [u8], left: usize, bytes: &[u8]) {
        let line = |row: usize| row * self.width + left..row * self.width + left + BLOCK;
        let mut block = [0.0; AREA];
        for (row, out) in block.as_chunks_mut::<BLOCK>().0.iter_mut().enumerate() {
            for (value, &pixel) in out.iter_mut().zip(&strip[line(row)]) {
                *value = f32::from(pixel);
            }
        }
        let mut target = forward(&block);
        let mut result = block;
        // Clipped pixels damage the data. Very dark, bright or contrasty
        // blocks move away from the limits until everything fits.
        for _ in 0..8 {
            let mut chosen = target;
            for (pair, &byte) in order().as_chunks::<2>().0.iter().zip(bytes) {
                let (a, b) = (target[pair[0]] / self.step, target[pair[1]] / self.step);
                let (a, b) = nearest(a, b, byte);
                chosen[pair[0]] = a * self.step;
                chosen[pair[1]] = b * self.step;
            }
            result = inverse(&chosen);
            let low = result.iter().copied().fold(f32::INFINITY, f32::min);
            let high = result.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            if low >= 0.0 && high <= 255.0 {
                break;
            }
            let shift = (2.0 - low).max(0.0) - (high - 253.0).max(0.0);
            let mean = target[0] + shift * BLOCK as f32;
            for value in &mut target {
                *value *= 0.8;
            }
            target[0] = mean.clamp(0.0, 255.0 * BLOCK as f32);
        }
        for (row, values) in result.as_chunks::<BLOCK>().0.iter().enumerate() {
            for (pixel, value) in strip[line(row)].iter_mut().zip(values) {
                *pixel = value.round() as u8;
            }
        }
    }

    /// The coefficient pairs of a frame, counted in steps, slot by slot.
    fn measure(&self, image: &[u8], out: &mut Vec<[f32; 2]>) {
        let per_block = self.coefficients / 2;
        out.resize(self.frame_bytes(), [0.0; 2]);
        image[..self.width * self.rows * BLOCK]
            .par_chunks(self.width * BLOCK)
            .zip(out.par_chunks_mut(self.columns * per_block))
            .for_each(|(strip, slots)| {
                for (column, pairs) in slots.chunks_exact_mut(per_block).enumerate() {
                    let block: Block = std::array::from_fn(|index| {
                        let (row, at) = (index / BLOCK, index % BLOCK);
                        f32::from(strip[row * self.width + column * BLOCK + at])
                    });
                    let values = forward(&block);
                    for (pair, &[a, b]) in pairs.iter_mut().zip(order().as_chunks::<2>().0) {
                        *pair = [values[a] / self.step, values[b] / self.step];
                    }
                }
            });
    }

    fn decide(&self, pairs: &[[f32; 2]], out: &mut [u8]) {
        for (index, byte) in out.iter_mut().enumerate() {
            let [first, second] = pairs[self.slot(index)];
            *byte = decide(first, second);
        }
    }
}

/// Reads the layer without knowing the background.
pub(crate) struct Reader<R> {
    pipe: R,
    image: Vec<u8>,
    grid: Grid,
    /// Measurements of recent data frames, oldest first, for second readings.
    history: VecDeque<Vec<[f32; 2]>>,
    buffer: Vec<u8>,
    pos: usize,
    parity: usize,
    protected: u64,
    pub(crate) strict: bool,
    /// Frames taken from the pipe.
    frames: u64,
    bytes: u64,
    progress: Progress,
}

/// Finds the layer in the first data frame of a video.
fn find(image: &[u8], width: usize, height: usize) -> Option<(Grid, usize, u64)> {
    let mut tried = Vec::new();
    let mut pairs = Vec::new();
    for intensity in INTENSITIES {
        let Ok(grid) = Grid::new(width, height, intensity) else {
            continue;
        };
        let layout = (grid.step.to_bits(), grid.coefficients);
        if tried.contains(&layout) {
            continue;
        }
        tried.push(layout);
        grid.measure(image, &mut pairs);
        let mut opening = [0; OPENING_BYTES];
        grid.decide(&pairs, &mut opening);
        if !resembles_marker(&opening) {
            continue;
        }
        let parsed = parse_transport(&opening[MARKER.len()..HEADER_BYTES])
            .ok()
            .filter(|parsed| {
                (parsed.width, parsed.height) == (width, height)
                    && usize::from(parsed.symbol_bits) == SYMBOL_BITS
            });
        let word = &opening[HEADER_BYTES..];
        let expected = parsed.as_ref().map(|parsed| parsed.parity);
        if let Some((parity, layout)) = ecc::first_layout(word, expected) {
            return Some((grid, parity, layout.protected));
        }
        if let Some(parsed) = parsed {
            return Some((grid, parsed.parity, parsed.protected));
        }
    }
    None
}

impl<R: Read> Reader<R> {
    /// Continues behind `image` when that frame carries this layer; otherwise
    /// hands the pipe back. It is the first frame, or the second with `gaps`.
    pub(crate) fn open(
        pipe: R,
        image: &[u8],
        width: usize,
        height: usize,
        gaps: bool,
    ) -> std::result::Result<Self, R> {
        let Some((mut grid, parity, protected)) = find(image, width, height) else {
            return Err(pipe);
        };
        let stream = HEADER_BYTES as u64 + protected - crate::format::ECC_SIZE as u64;
        grid.gaps = gaps;
        let frames = grid.total_frames(stream.div_ceil(grid.frame_bytes() as u64));
        let mut reader = Self {
            pipe,
            image: image.to_vec(),
            grid,
            history: VecDeque::new(),
            buffer: vec![0; grid.frame_bytes()],
            pos: HEADER_BYTES,
            parity,
            protected,
            strict: false,
            frames: 1 + u64::from(gaps),
            bytes: 0,
            progress: Progress::new("Decode", frames),
        };
        reader.demodulate();
        Ok(reader)
    }

    pub(crate) fn parity(&self) -> usize {
        self.parity
    }

    pub(crate) fn protected(&self) -> u64 {
        self.protected
    }

    fn demodulate(&mut self) {
        let keep = ecc::BATCH_BYTES.div_ceil(self.grid.frame_bytes()) + 1;
        let mut pairs = if self.history.len() >= keep {
            self.history.pop_front().unwrap_or_default()
        } else {
            Vec::new()
        };
        self.grid.measure(&self.image, &mut pairs);
        self.grid.decide(&pairs, &mut self.buffer);
        self.history.push_back(pairs);
    }

    fn next_frame(&mut self) -> std::io::Result<()> {
        loop {
            self.pipe.read_exact(&mut self.image)?;
            self.frames += 1;
            if !self.grid.is_plain(self.frames - 1) {
                break;
            }
        }
        self.demodulate();
        self.pos = 0;
        self.bytes += self.buffer.len() as u64;
        self.progress.update(self.frames, self.bytes)
    }

    /// Only the closing plain frame of a video with gaps may follow the data.
    pub(crate) fn finish(mut self) -> Result<()> {
        let allowed = self.image.len() as u64 * u64::from(self.grid.gaps);
        let mut rest = (&mut self.pipe).take(allowed + 1);
        let left = std::io::copy(&mut rest, &mut std::io::sink())?;
        ensure!(left <= allowed, "unexpected extra video frames");
        Ok(())
    }
}

/// How many of a codeword's least certain bytes second readings vary.
const DOUBTFUL: usize = 64;

/// The doubtful bytes that reading number `attempt` changes: none, then every
/// single one, then every two of them.
fn choice(attempt: usize) -> Option<[usize; 2]> {
    match attempt {
        0 => Some([DOUBTFUL; 2]),
        1..=DOUBTFUL => Some([attempt - 1, DOUBTFUL]),
        _ => {
            let mut rest = attempt - DOUBTFUL - 1;
            let mut second = 1;
            while rest >= second {
                rest -= second;
                second += 1;
            }
            (second < DOUBTFUL).then_some([rest, second])
        }
    }
}

impl<R: Read> ecc::Reread for Reader<R> {
    fn reread(&self, behind: usize, attempt: usize, out: &mut [u8]) -> bool {
        // With little parity a wrong guess can look like a codeword.
        if self.strict || self.parity < 16 {
            return false;
        }
        let Some(changes) = choice(attempt) else {
            return false;
        };
        let frame_bytes = self.grid.frame_bytes();
        // Unread bytes of the newest frame also lie before the history's end.
        let end = self.history.len() * frame_bytes;
        let Some(start) = end.checked_sub(behind + self.buffer.len() - self.pos) else {
            return false;
        };
        // An error is nearly always one coefficient just past a boundary.
        let mut doubtful = Vec::with_capacity(out.len());
        for (index, byte) in out.iter_mut().enumerate() {
            let at = start + index;
            let [first, second] = self.history[at / frame_bytes][self.grid.slot(at % frame_bytes)];
            *byte = decide(first, second);
            let off = |value: f32| value - value.round();
            let (a, b) = (off(first), off(second));
            let other = if a.abs() > b.abs() {
                decide(first.round() + a.signum(), second)
            } else {
                decide(first, second.round() + b.signum())
            };
            doubtful.push((0.5 - a.abs().max(b.abs()), index, other));
        }
        doubtful.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        for change in changes {
            if change < DOUBTFUL
                && let Some(&(_, index, other)) = doubtful.get(change)
            {
                out[index] = other;
            }
        }
        true
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.pos == self.buffer.len() {
            self.next_frame()?;
        }
        let n = out.len().min(self.buffer.len() - self.pos);
        out[..n].copy_from_slice(&self.buffer[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::{DOUBTFUL, Grid, MOVES, choice, find, meaning};
    use crate::format;
    use crate::stealth::INTENSITIES;

    /// Smooth areas, noise, and pixels at both ends of the range.
    fn background(width: usize, height: usize) -> Vec<u8> {
        (0..width * height * 3 / 2)
            .map(|index| {
                let (x, y) = (index % width, index / width);
                match (x * 4 / width, y * 2 / height) {
                    (0, _) => 0,
                    (1, _) => 255,
                    (2, 0) => (x + y) as u8,
                    (2, _) => ((x / 3 + y / 5) % 2 * 255) as u8,
                    _ => (index * 37 + y * 11) as u8,
                }
            })
            .collect()
    }

    #[test]
    fn every_byte_is_near_every_point() {
        for (difference, &(a, b)) in MOVES.iter().enumerate() {
            assert_eq!(meaning(a.into(), b.into()), difference as i32);
            assert!(a.unsigned_abs() + b.unsigned_abs() <= 11);
        }
    }

    #[test]
    fn round_trips_at_every_intensity_and_odd_sizes() {
        for (width, height) in [(320, 240), (426, 238)] {
            let image = background(width, height);
            for intensity in INTENSITIES {
                let grid = Grid::new(width, height, intensity).unwrap();
                let payload: Vec<u8> = format::filler().take(grid.frame_bytes()).collect();
                let mut frame = image.clone();
                grid.modulate(&mut frame, &payload);
                assert_eq!(frame[width * height..], image[width * height..]);
                let mut pairs = Vec::new();
                grid.measure(&frame, &mut pairs);
                let mut read = vec![0; payload.len()];
                grid.decide(&pairs, &mut read);
                let wrong = read.iter().zip(&payload).filter(|(a, b)| a != b).count();
                assert!(wrong * 200 < payload.len(), "{intensity}: {wrong}");
            }
        }
    }

    #[test]
    fn a_short_payload_fills_the_whole_frame() {
        let image = background(320, 240);
        let grid = Grid::new(320, 240, 40).unwrap();
        let mut frame = image.clone();
        grid.modulate(&mut frame, &[1, 2, 3]);
        let same = frame.iter().zip(&image).filter(|(a, b)| a == b).count();
        assert!(same < image.len() / 2);
    }

    #[test]
    fn frames_are_counted_like_they_are_written() {
        let mut grid = Grid::new(320, 240, 40).unwrap();
        assert_eq!(grid.total_frames(1000), 1000);
        grid.gaps = true;
        for data in 1..=1000u64 {
            let mut index = 0;
            for _ in 0..data {
                while grid.is_plain(index) {
                    index += 1;
                }
                index += 1;
            }
            assert_eq!(grid.total_frames(data), index + 1, "{data}");
        }
    }

    #[test]
    fn finds_nothing_in_plain_footage() {
        assert!(find(&background(320, 240), 320, 240).is_none());
    }

    #[test]
    fn second_readings_try_every_pair_once() {
        let all: std::collections::HashSet<_> = (0..).map_while(choice).collect();
        assert_eq!(all.len(), 1 + DOUBTFUL + DOUBTFUL * (DOUBTFUL - 1) / 2);
        assert_eq!((0..).map_while(choice).count(), all.len());
    }
}
