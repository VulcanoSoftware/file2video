//! The stealth layers that write data straight into the coefficients of
//! H.264's own 8x8 transform, so the video encoder spends its bits on data
//! instead of on a pattern it has to approximate.
//!
//! The robust layer stores one bit in each of the eight lowest frequencies of
//! a block: whether the coefficient lies in an even or an odd interval. The
//! intervals are so wide that the data survives another, coarser video
//! encoder. All its frames stand alone, which turned out both smaller and
//! sturdier than predicting one noisy frame from another.
//!
//! The dense layer comes in two kinds. The first is made for `overlay.rs`: all
//! its coefficients carry one of three meanings, in turn. The nearest right
//! value is always the present one or one step up or down, and VP9 stores that
//! in exactly as many bits as it is worth. So nothing is smaller, and nothing
//! but the size of the steps decides how visible it is.
//!
//! The rest is about the other kind, which x264 writes. Two coefficients together carry one byte. Their values, counted in steps,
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
use crate::format::{TRANSPORT_SIZE, Transport, filler, parse_transport, validate_resolution};
use crate::overlay::{Aim, Shape};
use crate::stealth::{INTENSITIES, MARKER, resembles_marker};
use crate::video::Progress;
use crate::vp9::{Ends, Quality, SCAN};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::io::Read;
use std::sync::OnceLock;

/// What the transport header records as the modulation depth of the layers.
const DENSE_BITS: usize = 8;
const ROBUST_BITS: usize = 1;
const THIRDS_BITS: usize = 3;
const STRONG_BITS: usize = 5;
/// The side of the transform block.
pub const BLOCK: usize = 8;
const HALF: usize = BLOCK / 2;
pub const AREA: usize = BLOCK * BLOCK;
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
const DENSE_PARITY: u8 = 16;
/// The bytes are read back while writing, so this is only a reserve.
const THIRDS_PARITY: u8 = 4;
/// How many waves of a block carry a third, the most first. VP9 has chances of
/// its own for the waves up to each of these, so that the end of a block does
/// not take any bits.
const THIRDS: [usize; 5] = [64, 21, 10, 6, 3];
/// Smaller steps get lost in the rounding of the pixels.
const THIRDS_STEP: f32 = 14.0;
/// Blocks that fill whole bytes together.
const TOGETHER: usize = 8;
const ROBUST_PARITY: u8 = 48;
/// Frequencies of the robust layer, which has one byte per block.
const ROBUST_COEFFICIENTS: usize = 8;
/// The first frequency it uses: the average brightness stays as it is.
const ROBUST_FIRST: usize = 1;
/// The same for the one that VP9 writes. It uses all waves of the first groups
/// that have chances of their own, for the reason given at `THIRDS`.
const STRONG_COEFFICIENTS: usize = 9;
/// Interval width per unit of intensity. The changes are about as strong as
/// those of the block pairs then.
const ROBUST_STEP: f32 = 5.0;

pub(crate) type Block = [f32; AREA];
type Line = [f32; BLOCK];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// For x264: a byte in every two waves.
    Pairs,
    /// For VP9: one of three meanings in every wave.
    Thirds,
    /// Survives another video encoder; for x264.
    Robust,
    /// The same for VP9.
    Strong,
}

/// The layer's layout, which follows from the resolution and the intensity.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub width: usize,
    pub height: usize,
    pub intensity: i16,
    /// Whether some frames are plain, which makes the video smaller.
    pub gaps: bool,
    pub kind: Kind,
    columns: usize,
    rows: usize,
    /// The distance between two values of a coefficient.
    step: f32,
    /// Coefficients in use per block; always even.
    coefficients: usize,
    /// Consecutive bytes lie this many slots apart, so that damage in one
    /// spot of the picture is spread over many codewords.
    stride: usize,
    /// Bytes per frame.
    slots: usize,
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

/// All coefficients, column by column.
pub(crate) const EVERY: [usize; AREA] = {
    let mut out = [0; AREA];
    let mut at = 0;
    while at < AREA {
        out[at] = at % BLOCK * BLOCK + at / BLOCK;
        at += 1;
    }
    out
};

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

/// The strengths of all waves, those of the first column first.
#[inline(always)]
fn forward_all(basis: &[Line; BLOCK], block: &Block) -> Block {
    let mut lines = [[0.0; BLOCK]; BLOCK];
    for at in 0..AREA {
        lines[at / BLOCK][at % BLOCK] = block[at];
    }
    let across = one_way(basis, &transpose(&one_way(basis, &lines)));
    let mut out = [0.0; AREA];
    for at in 0..AREA {
        out[at] = across[at / BLOCK][at % BLOCK];
    }
    out
}

#[inline(always)]
fn transpose(lines: &[Line; BLOCK]) -> [Line; BLOCK] {
    let mut out = [[0.0; BLOCK]; BLOCK];
    for x in 0..BLOCK {
        for y in 0..BLOCK {
            out[x][y] = lines[y][x];
        }
    }
    out
}

/// The strengths of eight waves, for every column of eight lines.
#[inline(always)]
fn one_way(basis: &[Line; BLOCK], lines: &[Line; BLOCK]) -> [Line; BLOCK] {
    // Only plain loops over a line turn into vector instructions everywhere.
    let mut halves = [[[0.0; BLOCK]; HALF]; 2];
    for at in 0..HALF {
        for x in 0..BLOCK {
            halves[0][at][x] = lines[at][x] + lines[BLOCK - 1 - at][x];
        }
        for x in 0..BLOCK {
            halves[1][at][x] = lines[at][x] - lines[BLOCK - 1 - at][x];
        }
    }
    let mut out = [[0.0; BLOCK]; BLOCK];
    for index in 0..BLOCK {
        let (wave, [a, b, c, d]) = (&basis[index], &halves[index % 2]);
        let mut sum = [0.0; BLOCK];
        for x in 0..BLOCK {
            sum[x] = (wave[0] * a[x] + wave[1] * b[x]) + (wave[2] * c[x] + wave[3] * d[x]);
        }
        out[index] = sum;
    }
    out
}

/// The coefficients at `frequencies`, which all lie in the first `reach` rows
/// and columns of the transform. When those are all there are, they are the ones
/// of `EVERY`.
#[inline(always)]
pub(crate) fn forward(block: &Block, frequencies: &[usize], reach: usize, out: &mut [f32]) {
    let basis = basis();
    if frequencies.len() == AREA {
        let all = forward_all(basis, block);
        let out = &mut out[..AREA];
        out[..AREA].copy_from_slice(&all[..AREA]);
        return;
    }
    // Every wave is symmetric (even ones) or the opposite in its other half
    // (odd ones), so half of the multiplications are enough.
    let lines = block.as_chunks::<BLOCK>().0;
    let mut halves = [[[0.0; BLOCK]; HALF]; 2];
    let [sums, differences] = &mut halves;
    for y in 0..HALF {
        for x in 0..BLOCK {
            sums[y][x] = lines[y][x] + lines[BLOCK - 1 - y][x];
            differences[y][x] = lines[y][x] - lines[BLOCK - 1 - y][x];
        }
    }
    let mut rows = [[[0.0; HALF]; 2]; BLOCK];
    for (index, (row, wave)) in rows.iter_mut().zip(&basis[..reach]).enumerate() {
        let half = &halves[index % 2];
        let mut line = [0.0; BLOCK];
        for (x, value) in line.iter_mut().enumerate() {
            *value = wave[0] * half[0][x]
                + wave[1] * half[1][x]
                + wave[2] * half[2][x]
                + wave[3] * half[3][x];
        }
        for x in 0..HALF {
            row[0][x] = line[x] + line[BLOCK - 1 - x];
            row[1][x] = line[x] - line[BLOCK - 1 - x];
        }
    }
    for (value, at) in out.iter_mut().zip(frequencies) {
        let (row, wave) = (&rows[at / BLOCK][at % BLOCK % 2], &basis[at % BLOCK]);
        *value = (row[0] * wave[0] + row[1] * wave[1]) + (row[2] * wave[2] + row[3] * wave[3]);
    }
}

/// Adds the waves at `frequencies` with the given strengths to `block`.
#[inline(always)]
fn add_waves(block: &mut Block, frequencies: &[usize], reach: usize, strengths: &[f32]) {
    let basis = basis();
    let mut rows = [[0.0; BLOCK]; BLOCK];
    for (strength, at) in strengths.iter().zip(frequencies) {
        for (sum, value) in rows[at / BLOCK].iter_mut().zip(&basis[at % BLOCK]) {
            *sum += strength * value;
        }
    }
    for (row, wave) in rows.iter().zip(&basis[..reach]) {
        for (line, weight) in block.as_chunks_mut::<BLOCK>().0.iter_mut().zip(wave) {
            for (sum, value) in line.iter_mut().zip(row) {
                *sum += weight * value;
            }
        }
    }
}

/// Gives the block at column `left` other coefficients. `write` gets those of
/// all waves, counted in steps, and moves them to values that mean something.
/// Pixels may end up `slack` outside of the range.
#[inline(always)]
pub(crate) fn modulate_block(
    strip: &mut [u8],
    (width, left): (usize, usize),
    Waves { frequencies, reach }: Waves,
    (step, slack): (f32, f32),
    write: impl Fn(&mut [f32]),
) {
    let mut block = [0.0; AREA];
    load(strip, width, left, &mut block);
    let count = frequencies.len();
    let mut found = [0.0; AREA];
    forward(&block, frequencies, reach, &mut found[..count]);
    let average = average(&block);
    // Clipped pixels damage the data. Very dark, bright or contrasty
    // blocks move away from the limits until everything fits.
    let (mut contrast, mut brightness) = (1.0f32, average);
    let mut result = block;
    let per_step = 1.0 / step;
    for round in 0..8 {
        let mut before = [0.0; AREA];
        for index in 0..count {
            before[index] = match frequencies[index] {
                0 => brightness * BLOCK as f32,
                _ => found[index] * contrast,
            };
        }
        if round > 0 {
            for (value, original) in result.iter_mut().zip(&block) {
                *value = (original - average) * contrast + brightness;
            }
        }
        let mut changes = [0.0; AREA];
        for (change, before) in changes.iter_mut().zip(&before) {
            *change = before * per_step;
        }
        write(&mut changes[..count]);
        for (change, before) in changes.iter_mut().zip(&before) {
            *change = *change * step - before;
        }
        add_waves(&mut result, frequencies, reach, &changes[..count]);
        let (low, high) = extremes(&result);
        if low >= -slack && high <= 255.0 + slack {
            break;
        }
        let shift = (2.0 - low).max(0.0) - (high - 253.0).max(0.0);
        brightness = (brightness + shift).clamp(0.0, 255.0);
        contrast *= 0.8;
    }
    let lines = strip.chunks_exact_mut(width);
    for (line, values) in lines.zip(result.as_chunks::<BLOCK>().0) {
        for (pixel, value) in line[left..left + BLOCK].iter_mut().zip(values) {
            // This offset moves the rounded value to the lowest bits, which
            // is much faster than a conversion.
            *pixel = (value.clamp(0.0, 255.0) + 12_582_912.0).to_bits() as u8;
        }
    }
}

#[inline(always)]
fn average(block: &Block) -> f32 {
    let mut sums = [0.0; BLOCK];
    for line in block.as_chunks::<BLOCK>().0 {
        for (sum, value) in sums.iter_mut().zip(line) {
            *sum += value;
        }
    }
    sums.iter().sum::<f32>() / AREA as f32
}

/// Copies the block that starts at column `left` out of a row of blocks.
#[inline(always)]
fn load(strip: &[u8], width: usize, left: usize, block: &mut Block) {
    let lines = strip.chunks_exact(width);
    for (line, out) in lines.zip(block.as_chunks_mut::<BLOCK>().0) {
        for (value, &pixel) in out.iter_mut().zip(&line[left..left + BLOCK]) {
            *value = f32::from(pixel);
        }
    }
}

/// The coefficients of the block at column `left`.
#[inline(always)]
pub(crate) fn measure_block(
    strip: &[u8],
    (width, left): (usize, usize),
    Waves { frequencies, reach }: Waves,
    out: &mut [f32],
) {
    let mut block = [0.0; AREA];
    load(strip, width, left, &mut block);
    forward(&block, frequencies, reach, out);
}

/// Some of the waves of the transform.
#[derive(Clone, Copy)]
pub(crate) struct Waves {
    pub(crate) frequencies: &'static [usize],
    /// All of them lie in this many rows and columns.
    pub(crate) reach: usize,
}

impl Waves {
    /// `count` waves from number `first` on in the order of VP9.
    fn scan(first: usize, count: usize) -> Self {
        static ORDER: OnceLock<[usize; AREA]> = OnceLock::new();
        if count == AREA {
            return Self::all(&EVERY);
        }
        let order = ORDER.get_or_init(|| SCAN.map(usize::from));
        Self::all(&order[first..first + count])
    }

    /// `count` waves from number `first` on, the longest ones first. Number
    /// zero is the average brightness.
    pub(crate) fn new(first: usize, count: usize) -> Self {
        Self::all(&order()[first..first + count])
    }

    fn all(frequencies: &'static [usize]) -> Self {
        let furthest = |at: &usize| (at / BLOCK).max(at % BLOCK) + 1;
        Self {
            frequencies,
            reach: frequencies.iter().map(furthest).max().unwrap_or(0),
        }
    }
}

#[inline(always)]
pub(crate) fn extremes(block: &Block) -> (f32, f32) {
    let (mut low, mut high) = ([f32::INFINITY; BLOCK], [f32::NEG_INFINITY; BLOCK]);
    // Without `f32::min` and with plain indices, the compiler handles a whole
    // line at once.
    for line in block.as_chunks::<BLOCK>().0 {
        for x in 0..BLOCK {
            low[x] = if line[x] < low[x] { line[x] } else { low[x] };
        }
        for x in 0..BLOCK {
            high[x] = if line[x] > high[x] { line[x] } else { high[x] };
        }
    }
    (
        low.into_iter().fold(f32::INFINITY, f32::min),
        high.into_iter().fold(f32::NEG_INFINITY, f32::max),
    )
}

/// Rounds down. `f32::floor` is a slow function call on older processors;
/// coefficients never come near the offset.
fn floor(value: f32) -> i32 {
    const OFFSET: f32 = 4096.0;
    (value + OFFSET) as i32 - OFFSET as i32
}

pub(crate) fn round(value: f32) -> i32 {
    floor(value + 0.5)
}

/// The number of combinations of 32 thirds.
const HALF_THIRDS: u128 = 3u128.pow(32);

/// The bits that fit in `count` thirds.
const fn third_bits(count: usize) -> usize {
    3u128.pow(count as u32).ilog2() as usize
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
    let (a, b) = (round(first), round(second));
    let (da, db) = MOVES[(i32::from(byte) - meaning(a, b)).rem_euclid(POINTS) as usize];
    ((a + i32::from(da)) as f32, (b + i32::from(db)) as f32)
}

/// The byte at a pair of coefficients. The nine points without a byte only
/// appear through damage; any answer is as good as another then.
fn decide(first: f32, second: f32) -> u8 {
    meaning(round(first), round(second)) as u8
}

const fn coprime(mut a: usize, mut b: usize) -> bool {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a == 1
}

/// The meanings that every wave of the first kind must get.
struct Thirds {
    goals: Vec<f32>,
    /// Waves per block.
    count: usize,
}

impl Aim for Thirds {
    #[inline(always)]
    fn aim(&self, block: usize, values: &mut [f32]) {
        /// Adding this rounds a number.
        const ROUND: f32 = 12_582_912.0;
        let goals = &self.goals[block * self.count..][..self.count];
        let values = &mut values[..goals.len()];
        for at in 0..goals.len() {
            let cycles = (values[at] - goals[at]) * (1.0 / 3.0) + ROUND - ROUND;
            values[at] = goals[at] + 3.0 * cycles;
        }
    }
}

/// The bits for the waves of layers with one bit per wave, one after the other.
pub(crate) struct Halves<'a> {
    pub bits: &'a [u8],
    /// Waves per block.
    pub count: usize,
}

impl Aim for Halves<'_> {
    #[inline(always)]
    fn aim(&self, block: usize, values: &mut [f32]) {
        for (value, at) in values.iter_mut().zip(block * self.count..) {
            // The last blocks may not fill a byte.
            let byte = self.bits.get(at / 8).copied().unwrap_or_default();
            *value = middle(*value, byte >> (7 - at % 8) & 1 == 1);
        }
    }
}

/// The middle of the nearest interval that means `odd`.
pub(crate) fn middle(value: f32, odd: bool) -> f32 {
    let odd = f32::from(odd);
    2.0 * round((value - 0.5 - odd) / 2.0) as f32 + odd + 0.5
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
        // Steps below 4 drown in the rounding of the pixels, so faint layers
        // use fewer coefficients instead. The sum of the changes then follows
        // the intensity the way the levels of the other layers do.
        let step = (f32::from(intensity) / 5.0).round().max(4.0);
        let share = (0.6 * f32::from(intensity) / (4.6 * step)).powi(2);
        let coefficients = ((share * AREA as f32 / 2.0).round() as usize * 2)
            .clamp(MIN_COEFFICIENTS, MAX_COEFFICIENTS);
        Self::build((width, height), intensity, step, coefficients, Kind::Pairs)
    }

    /// The dense layer that only `overlay.rs` writes.
    pub fn thirds(width: usize, height: usize, intensity: i16) -> Result<Self> {
        validate_resolution(width, height)?;
        // As much noise as the other kind has.
        let step = |count: &usize| {
            (0.735 * f32::from(intensity) * (AREA as f32 / *count as f32).sqrt()).round()
        };
        let count = THIRDS
            .into_iter()
            .find(|count| step(count) >= THIRDS_STEP)
            .unwrap_or(THIRDS[THIRDS.len() - 1]);
        Self::build(
            (width, height),
            intensity,
            step(&count),
            count,
            Kind::Thirds,
        )
    }

    /// The layer that survives another video encoder, as only `overlay.rs`
    /// writes it.
    pub fn strong(width: usize, height: usize, intensity: i16) -> Result<Self> {
        validate_resolution(width, height)?;
        let step = ROBUST_STEP * f32::from(intensity);
        Self::build(
            (width, height),
            intensity,
            step,
            STRONG_COEFFICIENTS,
            Kind::Strong,
        )
    }

    /// The layer that survives another video encoder.
    pub fn robust(width: usize, height: usize, intensity: i16) -> Result<Self> {
        validate_resolution(width, height)?;
        let step = ROBUST_STEP * f32::from(intensity);
        Self::build(
            (width, height),
            intensity,
            step,
            ROBUST_COEFFICIENTS,
            Kind::Robust,
        )
    }

    fn build(
        (width, height): (usize, usize),
        intensity: i16,
        step: f32,
        coefficients: usize,
        kind: Kind,
    ) -> Result<Self> {
        let (columns, rows) = (width / BLOCK, height / BLOCK);
        let slots = match kind {
            Kind::Pairs => columns * rows * coefficients / 2,
            Kind::Thirds => columns * rows / TOGETHER * third_bits(coefficients),
            Kind::Robust | Kind::Strong => columns * rows * coefficients / 8,
        };
        ensure!(
            slots >= OPENING_BYTES,
            "the video is too small for this stealth layer at this intensity"
        );
        let stride = (slots * 618 / 1000..slots)
            .find(|&stride| coprime(stride, slots))
            .unwrap_or(1);
        Ok(Self {
            width,
            height,
            intensity,
            gaps: false,
            kind,
            columns,
            rows,
            step,
            coefficients,
            stride,
            slots,
        })
    }

    pub fn is_robust(&self) -> bool {
        matches!(self.kind, Kind::Robust | Kind::Strong)
    }

    /// Coefficients that together make one byte.
    pub(crate) fn per_byte(&self) -> usize {
        if self.is_robust() { 8 } else { 2 }
    }

    fn block_bytes(&self) -> usize {
        self.coefficients / self.per_byte()
    }

    pub fn frame_bytes(&self) -> usize {
        self.slots
    }

    pub fn symbol_bits(&self) -> usize {
        match self.kind {
            Kind::Pairs => DENSE_BITS,
            Kind::Thirds => THIRDS_BITS,
            Kind::Robust => ROBUST_BITS,
            Kind::Strong => STRONG_BITS,
        }
    }

    pub fn parity(&self) -> u8 {
        match self.kind {
            Kind::Pairs => DENSE_PARITY,
            Kind::Thirds => THIRDS_PARITY,
            Kind::Robust | Kind::Strong => ROBUST_PARITY,
        }
    }

    /// The coefficients in use, in the order of the bits.
    fn waves(&self) -> Waves {
        match self.kind {
            Kind::Pairs => Waves::new(0, self.coefficients),
            Kind::Thirds => Waves::scan(0, self.coefficients),
            Kind::Strong => Waves::scan(1, self.coefficients),
            Kind::Robust => Waves::new(ROBUST_FIRST, self.coefficients),
        }
    }

    /// Whether `size` bytes are enough for this layer. Its frames are full
    /// whatever they hold, so a tiny file is smaller in block pairs.
    pub fn suits(&self, size: u64) -> bool {
        self.is_robust() || size >= self.frame_bytes() as u64 / 8
    }

    /// Moves the coefficients (counted in steps) as little as possible to
    /// make them mean `byte`.
    pub(crate) fn write(&self, values: &mut [f32], byte: u8) {
        if self.is_robust() {
            for (bit, value) in values.iter_mut().enumerate() {
                *value = middle(*value, byte >> (7 - bit) & 1 == 1);
            }
        } else {
            (values[0], values[1]) = nearest(values[0], values[1], byte);
        }
    }

    /// The byte that the coefficients of one slot mean.
    fn read(&self, values: &[f32]) -> u8 {
        if self.is_robust() {
            values
                .iter()
                .fold(0, |byte, value| byte << 1 | (floor(*value) & 1) as u8)
        } else {
            decide(values[0], values[1])
        }
    }

    /// The second most likely byte, and how far away it is.
    fn doubt(&self, values: &[f32]) -> (f32, u8) {
        if self.is_robust() {
            let distance = |value: f32| (value - value.round()).abs();
            let (bit, value) = (0..)
                .zip(values)
                .min_by(|a, b| distance(*a.1).total_cmp(&distance(*b.1)))
                .expect("a byte has eight coefficients");
            return (distance(*value), self.read(values) ^ (0x80 >> bit));
        }
        // An error is nearly always one coefficient just past a boundary.
        let (first, second) = (values[0], values[1]);
        let off = |value: f32| value - value.round();
        let (a, b) = (off(first), off(second));
        let other = if a.abs() > b.abs() {
            decide(first.round() + a.signum(), second)
        } else {
            decide(first, second.round() + b.signum())
        };
        (0.5 - a.abs().max(b.abs()), other)
    }

    /// The coarsest quantiser that left less than one wrong byte per codeword
    /// on average in measured round trips; the default parity corrects 8. A
    /// coarser one with more parity ends up larger. The rounding of the
    /// pixels weighs more on small steps.
    pub fn safe_qp(&self, parity: usize) -> u8 {
        /// H.264's quantiser steps for QP 0 to 5; every 6 more double them.
        const STEPS: [f32; 6] = [0.625, 0.6875, 0.8125, 0.875, 1.0, 1.125];
        let limit = if self.is_robust() {
            0.49 * self.step
        } else {
            1.02 * self.step - 2.34
        };
        let fits = |qp: &u8| STEPS[usize::from(qp % 6)] * f32::from(1u16 << (qp / 6)) <= limit;
        let qp = (0..=51).take_while(fits).last().unwrap_or(0);
        if self.is_robust() {
            return qp.saturating_sub(if parity < 32 { 2 } else { 0 });
        }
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
        if self.is_robust() {
            // The slower presets weigh every coefficient, which saves about
            // 15% but takes three times as long.
            let effort = match preset {
                "ultrafast" | "superfast" | "veryfast" | "faster" => "trellis=0:subme=1",
                _ => "trellis=1:subme=9",
            };
            return format!(
                "qp={qp}:ipratio=1:aq-mode=0:mbtree=0:scenecut=0:keyint=1:cabac=1:8x8dct=1:no-psy=1:no-deblock=1:partitions=i8x8:{effort}"
            );
        }
        let used = self.waves().frequencies;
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

    /// The bytes of a frame in the order of the picture.
    fn slots(&self, payload: &[u8]) -> Vec<u8> {
        let mut slots = vec![0; self.frame_bytes()];
        let bytes = payload.iter().copied().chain(filler());
        for (index, byte) in (0..slots.len()).zip(bytes) {
            slots[self.slot(index)] = byte;
        }
        slots
    }

    /// The darkest that a background may be, and how far from white it stays.
    /// Closer to the end of the range whole blocks would have to move, which
    /// shows as spots and takes more bytes.
    pub(crate) fn level(&self) -> u8 {
        let share = if self.is_robust() { 2.4 } else { 1.6 };
        (f32::from(self.intensity) * share).min(80.0) as u8
    }

    /// How `overlay` draws this layer.
    pub(crate) fn shape(&self) -> Shape {
        // The robust layer is right in the middle of its intervals. The other
        // one only has to stay nearest to the right point.
        let robust = self.is_robust();
        let step = if robust { self.step / 2.0 } else { self.step };
        let quality = Quality::new(step);
        Shape {
            size: (self.width, self.height),
            waves: self.waves(),
            step: self.step,
            slack: if robust {
                self.step / 16.0
            } else {
                self.step / 4.0
            },
            single: if robust { (0.3, 1.7) } else { (0.5, 1.5) },
            tolerance: if robust { 0.41 } else { 0.4995 },
            cycle: if robust { 0 } else { 3 },
            ends: if self.coefficients == AREA {
                Ends::Alike
            } else {
                Ends::Early
            },
            qualities: vec![quality, quality.finer(0.6)],
        }
    }

    /// The meaning of every wave, block by block.
    fn thirds_of(&self, slots: &[u8]) -> Vec<f32> {
        let (count, bits) = (self.coefficients, third_bits(self.coefficients));
        let fours: [[f32; 4]; 81] =
            std::array::from_fn(|number| [1, 3, 9, 27].map(|power| (number / power % 3) as f32));
        let mut out = vec![0.0; self.columns * self.rows * count];
        out.par_chunks_exact_mut(TOGETHER * count)
            .zip(slots.par_chunks_exact(bits))
            .for_each(|(out, bytes)| {
                for (index, out) in out.chunks_exact_mut(count).enumerate() {
                    let (from, end) = (index * bits, (index + 1) * bits);
                    let number = bytes[from / 8..end.div_ceil(8)]
                        .iter()
                        .fold(0, |number, &byte| number << 8 | u128::from(byte));
                    let number = number >> (end.next_multiple_of(8) - end) & ((1 << bits) - 1);
                    // Most divisions are of small numbers this way.
                    let mut parts = [number % HALF_THIRDS, number / HALF_THIRDS].map(|n| n as u64);
                    for (out, part) in out.chunks_mut(32).zip(&mut parts) {
                        for out in out.chunks_mut(4) {
                            let four = &fours[(*part % 81) as usize];
                            *part /= 81;
                            out.copy_from_slice(&four[..out.len()]);
                        }
                    }
                }
            });
        out
    }

    /// The bytes of a slot order again.
    fn bytes_of(&self, measured: &[f32]) -> Vec<u8> {
        let (count, bits) = (self.coefficients, third_bits(self.coefficients));
        let mut out = vec![0; measured.len() / (TOGETHER * count) * bits];
        out.par_chunks_exact_mut(bits)
            .zip(measured.par_chunks_exact(TOGETHER * count))
            .for_each(|(out, measured)| {
                for (index, values) in measured.chunks_exact(count).enumerate() {
                    let mut parts = [0u64; 2];
                    for (at, value) in values.iter().enumerate().rev() {
                        let part = &mut parts[at / 32];
                        *part = 3 * *part + round(*value).rem_euclid(3) as u64;
                    }
                    let number = u128::from(parts[1]) * HALF_THIRDS + u128::from(parts[0]);
                    // Damage can make numbers that are too large.
                    let number = number & ((1 << bits) - 1);
                    let (from, end) = (index * bits, (index + 1) * bits);
                    let mut number = number << (end.next_multiple_of(8) - end);
                    for byte in out[from / 8..end.div_ceil(8)].iter_mut().rev() {
                        *byte |= number as u8;
                        number >>= 8;
                    }
                }
            });
        out
    }

    /// The frame that puts `payload` over the brightness of a hidden picture.
    pub(crate) fn overlay(&self, shape: &Shape, luma: &[u8], payload: &[u8]) -> Vec<u8> {
        let slots = self.slots(payload);
        if self.kind == Kind::Thirds {
            let goals = self.thirds_of(&slots);
            let count = self.coefficients;
            shape.draw(luma, &Thirds { goals, count })
        } else {
            let count = self.coefficients;
            shape.draw(
                luma,
                &Halves {
                    bits: &slots,
                    count,
                },
            )
        }
    }

    /// Writes `payload` into the brightness of a frame. Noise fills the rest
    /// of a short payload, because x264 skips macroblocks that hardly differ
    /// from their prediction.
    pub fn modulate(&self, image: &mut [u8], payload: &[u8]) {
        let slots = self.slots(payload);
        let per_block = self.block_bytes();
        let waves = self.waves();
        // A little clipping is nothing to the wide intervals of the robust
        // layer.
        let slack = if self.is_robust() {
            self.step / 16.0
        } else {
            0.0
        };
        image[..self.width * self.rows * BLOCK]
            .par_chunks_mut(self.width * BLOCK)
            .zip(slots.par_chunks(self.columns * per_block))
            .for_each(|(strip, slots)| {
                for (column, bytes) in slots.chunks_exact(per_block).enumerate() {
                    let place = (self.width, column * BLOCK);
                    modulate_block(strip, place, waves, (self.step, slack), |values| {
                        for (values, &byte) in values.chunks_exact_mut(self.per_byte()).zip(bytes) {
                            self.write(values, byte);
                        }
                    });
                }
            });
    }

    /// The coefficients of a frame, counted in steps, slot by slot.
    fn measure(&self, image: &[u8], out: &mut Vec<f32>) {
        out.resize(self.columns * self.rows * self.coefficients, 0.0);
        image[..self.width * self.rows * BLOCK]
            .par_chunks(self.width * BLOCK)
            .zip(out.par_chunks_mut(self.columns * self.coefficients))
            .for_each(|(strip, out)| {
                #[cfg(target_arch = "x86_64")]
                if std::arch::is_x86_feature_detected!("avx2") {
                    // SAFETY: the processor has these instructions.
                    unsafe { self.measure_strip_avx2(strip, out) };
                    return;
                }
                self.measure_strip(strip, out);
            });
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn measure_strip_avx2(&self, strip: &[u8], out: &mut [f32]) {
        self.measure_strip(strip, out);
    }

    #[inline(always)]
    fn measure_strip(&self, strip: &[u8], out: &mut [f32]) {
        let waves = self.waves();
        for (column, out) in out.chunks_exact_mut(self.coefficients).enumerate() {
            measure_block(strip, (self.width, column * BLOCK), waves, out);
            for value in out {
                *value /= self.step;
            }
        }
    }

    /// The measurements of the byte with number `index` in the stream.
    fn values<'a>(&self, measured: &'a [f32], index: usize) -> &'a [f32] {
        let start = self.slot(index) * self.per_byte();
        &measured[start..start + self.per_byte()]
    }

    fn decide(&self, measured: &[f32], out: &mut [u8]) {
        if self.kind == Kind::Thirds {
            if out.len() < self.slots / 64 {
                let bytes = third_bits(self.coefficients);
                let size = TOGETHER * self.coefficients;
                for (index, byte) in out.iter_mut().enumerate() {
                    let (group, at) = (self.slot(index) / bytes, self.slot(index) % bytes);
                    *byte = self.bytes_of(&measured[group * size..][..size])[at];
                }
                return;
            }
            let slots = self.bytes_of(measured);
            for (index, byte) in out.iter_mut().enumerate() {
                *byte = slots[self.slot(index)];
            }
            return;
        }
        for (index, byte) in out.iter_mut().enumerate() {
            *byte = self.read(self.values(measured, index));
        }
    }

    /// The first bytes of the stream when this is the layout of the frame.
    fn start(&self, measured: &[f32]) -> Option<[u8; OPENING_BYTES]> {
        let mut opening = [0; OPENING_BYTES];
        self.decide(measured, &mut opening);
        resembles_marker(&opening).then_some(opening)
    }

    fn transport(&self, opening: &[u8; OPENING_BYTES]) -> Option<Transport> {
        parse_transport(&opening[MARKER.len()..HEADER_BYTES])
            .ok()
            .filter(|parsed| {
                (parsed.width, parsed.height) == (self.width, self.height)
                    && usize::from(parsed.symbol_bits) == self.symbol_bits()
            })
    }

    /// The parity and the length of the stream that starts in this frame.
    fn opening(&self, measured: &[f32]) -> Option<(usize, u64)> {
        let opening = self.start(measured)?;
        let parsed = self.transport(&opening);
        let word = &opening[HEADER_BYTES..];
        let expected = parsed.as_ref().map(|parsed| parsed.parity);
        ecc::first_layout(word, expected)
            .map(|(parity, layout)| (parity, layout.protected))
            .or_else(|| parsed.map(|parsed| (parsed.parity, parsed.protected)))
    }
}

/// Reads the layer without knowing the background.
pub(crate) struct Reader<R> {
    pipe: R,
    image: Vec<u8>,
    grid: Grid,
    /// Measurements of recent data frames, oldest first, for second readings.
    history: VecDeque<Vec<f32>>,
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

/// Finds a layer in the first data frame of a video.
fn find(image: &[u8], width: usize, height: usize) -> Option<(Grid, usize, u64)> {
    find_scaled(image, |intensity| Grid::thirds(width, height, intensity))
        .or_else(|| find_dense(image, width, height))
        .or_else(|| find_scaled(image, |intensity| Grid::strong(width, height, intensity)))
        .or_else(|| find_scaled(image, |intensity| Grid::robust(width, height, intensity)))
}

fn find_dense(image: &[u8], width: usize, height: usize) -> Option<(Grid, usize, u64)> {
    let mut tried = Vec::new();
    let mut measured = Vec::new();
    for intensity in INTENSITIES {
        let Ok(grid) = Grid::new(width, height, intensity) else {
            continue;
        };
        let layout = (grid.step.to_bits(), grid.coefficients);
        if tried.contains(&layout) {
            continue;
        }
        tried.push(layout);
        grid.measure(image, &mut measured);
        if let Some((parity, protected)) = grid.opening(&measured) {
            return Some((grid, parity, protected));
        }
    }
    None
}

/// Small values mean the same with wrong steps, so several intensities can
/// give the right opening. The one in the transport header is the real one.
fn find_scaled(image: &[u8], build: impl Fn(i16) -> Result<Grid>) -> Option<(Grid, usize, u64)> {
    // Without steps, most of the grids have the same measurements.
    let mut last = 0;
    let mut measured = Vec::new();
    let mut scaled = |grid: &Grid| -> Vec<f32> {
        if grid.coefficients != last {
            last = grid.coefficients;
            Grid { step: 1.0, ..*grid }.measure(image, &mut measured);
        }
        let values = measured.par_iter();
        values.map(|value| value / grid.step).collect()
    };
    INTENSITIES.rev().find_map(|intensity| {
        let grid = build(intensity).ok()?;
        let written = grid.transport(&grid.start(&scaled(&grid))?)?.intensity;
        let grid = build(i16::from(written)).ok()?;
        let (parity, protected) = grid.opening(&scaled(&grid))?;
        Some((grid, parity, protected))
    })
}

impl<R: Read> Reader<R> {
    /// Whether the layer is dense, and how visible it is.
    pub(crate) fn look(&self) -> (bool, Option<u16>) {
        let dense = matches!(self.grid.kind, Kind::Pairs | Kind::Thirds);
        (dense, u16::try_from(self.grid.intensity).ok())
    }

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
        if self.strict || self.parity < 16 || self.grid.kind == Kind::Thirds {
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
        let mut doubtful = Vec::with_capacity(out.len());
        for (index, byte) in out.iter_mut().enumerate() {
            let at = start + index;
            let values = self
                .grid
                .values(&self.history[at / frame_bytes], at % frame_bytes);
            *byte = self.grid.read(values);
            let (distance, other) = self.grid.doubt(values);
            doubtful.push((distance, index, other));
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
    use super::{DOUBTFUL, Grid, Kind, MOVES, choice, find, meaning};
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
            let grids = INTENSITIES.flat_map(|intensity| {
                [Grid::new, Grid::robust].map(|new| new(width, height, intensity).unwrap())
            });
            for grid in grids {
                let intensity = grid.intensity;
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

    /// A frame with the start of a stream, as the encoder writes it.
    fn first_frame(grid: &Grid) -> Vec<u8> {
        let parity = usize::from(grid.parity());
        let layout = format::Layout::compact(100_000, parity).unwrap();
        let picture = format::Grid {
            width: grid.width,
            height: grid.height,
            block: 8,
        };
        let header = format::stealth_transport(
            picture,
            parity,
            layout.protected,
            grid.symbol_bits() as u8,
            grid.intensity as u8,
        );
        let mut stream = super::MARKER.to_vec();
        stream.extend(header);
        let start = layout.ecc_header(parity);
        crate::ecc::Codec::new(parity)
            .encode(&start[..], start.len() as u64, |word| {
                stream.extend_from_slice(word);
                Ok(())
            })
            .unwrap();
        let mut frame = background(grid.width, grid.height);
        grid.modulate(&mut frame, &stream);
        frame
    }

    #[test]
    fn the_layer_and_its_intensity_are_recognised_through_noise() {
        for intensity in [5, 23, 28, 40, 50] {
            let grid = Grid::robust(320, 240, intensity).unwrap();
            let mut frame = first_frame(&grid);
            // Another encoder changes every pixel a little.
            for (index, pixel) in frame.iter_mut().enumerate() {
                let noise = ((index * 7919) >> 4) as i16 % 7 - 3;
                *pixel = (i16::from(*pixel) + noise).clamp(0, 255) as u8;
            }
            let (found, parity, _) = find(&frame, 320, 240).unwrap();
            assert!(found.kind == Kind::Robust);
            assert_eq!(found.intensity, intensity);
            assert_eq!(parity, usize::from(grid.parity()));
        }
    }

    #[test]
    fn rounding_matches_the_standard_library() {
        for index in -40_000..40_000 {
            let value = index as f32 / 16.0;
            assert_eq!(super::floor(value), value.floor() as i32);
            assert_eq!(super::round(value), (value + 0.5).floor() as i32);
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
