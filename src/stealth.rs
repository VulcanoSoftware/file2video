//! Stealth mode turns a file into a faint differential-luma data layer over
//! an existing background video (for example gameplay footage). The frames
//! look like the original video with a light digital noise filter, and the
//! decoder recovers the file blindly: it never needs the background video.
//!
//! Every frame keeps the background's chroma planes untouched and carries
//! data only in the luma plane. The frame is divided into square pixel
//! blocks (6x6 by default, `--stealth-block` overrides it); horizontally
//! adjacent block pairs store one bit by shifting their means
//! in opposite directions. A static checkerboard pattern along the frame
//! border gives the decoder exact grid alignment anchors. Anchors keep the
//! modulation inside the safe luma range: the background is clamped to
//! 55..=200 first, so every sample stays within 30..=225 after encoding.

use crate::ecc;
use crate::format::{
    ECC_SIZE, Grid, Layout, TRANSPORT_SIZE, parse_transport, stealth_transport, transport_vote,
    validate_resolution,
};
use crate::journal::Journal;
use crate::lattice;
use crate::overlay::{self, Economy};
use crate::video::{Encoder, Gpu, Process, Progress, Tools, local_path};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use tempfile::NamedTempFile;

pub const NOT_STEALTH: &str =
    "not a stealth file2video video; the sync markers or transport header do not match";

/// Pixels per modulation block; every data symbol occupies a pair of two
/// horizontally adjacent blocks. This is the default; `--stealth-block`
/// overrides it (smaller blocks carry more data per frame). Block 4 gets
/// a 1 GiB archive close to a regular encode's wall time; block 6 stays
/// available for maximum robustness through very aggressive re-encoding.
pub const BLOCK: usize = 4;
/// Even block sizes tried by the blind decoder, in probe order: the default
/// first, then the faster smaller blocks, then the sturdier larger ones.
const CANDIDATE_BLOCKS: [usize; 8] = [4, 6, 2, 8, 10, 12, 14, 16];
/// The data layer's outer luma level: the modulation levels sit at ±`intensity`
/// and, at two bits per pair, ±`intensity`/3. Lower values hide the layer
/// better; higher values are more visible but survive heavy re-encoding
/// (YouTube, streaming platforms) far better. `--stealth-intensity`/
/// `stealth_intensity` override the default.
pub const INTENSITY: i16 = 25;
/// The valid `--stealth-intensity` range. At the maximum the background
/// still keeps 50 luma levels of its own range, and every modulation level
/// stays reachable within the 30..=225 sample clamp at any block brightness.
pub const MIN_INTENSITY: i16 = 5;
pub const MAX_INTENSITY: i16 = 50;
pub const INTENSITIES: std::ops::RangeInclusive<i16> = MIN_INTENSITY..=MAX_INTENSITY;
/// Anchor rows along the top and bottom borders and anchor columns on both
/// side borders carry a static checkerboard pattern for grid alignment.
pub const ANCHOR_TOP_ROWS: usize = 3;
pub const ANCHOR_BOTTOM_ROWS: usize = 1;
pub const ANCHOR_COLS: usize = 1;
/// The luma the anchor checkerboard alternates around.
pub const ANCHOR_MID: u8 = 127;
/// Marks the start of the stealth byte stream (before the transport header).
pub const MARKER: [u8; 8] = [0xA5, 0x3C, 0x9B, 0x7E, 0x51, 0xF2, 0xC8, 0x40];
const HEADER_BYTES: usize = MARKER.len() + TRANSPORT_SIZE;
/// The headers and the first codeword, which confirms them.
const OPENING_BYTES: usize = HEADER_BYTES + ecc::WORD;
/// Minimum accepted anchor-contrast margin per block between the best and
/// second best alignment candidate.
const ANCHOR_MARGIN: u32 = 6;
/// The sum of a block that falls entirely outside of the frame; it keeps a
/// shifted candidate from winning the alignment score.
const DIFFERENT_SUM_SENTINEL: u64 = 0;

/// One of the two ways to hide data in a background.
#[derive(Clone, Copy, Debug)]
pub enum Layer {
    /// Brightness differences between pairs of blocks: large, but made to
    /// survive another video encoder.
    Pairs(Geometry),
    /// Transform coefficients: much smaller, for videos that stay as they are.
    Lattice(lattice::Grid),
}

impl Layer {
    pub fn size(&self) -> (usize, usize) {
        match self {
            Self::Pairs(geometry) => (geometry.width, geometry.height),
            Self::Lattice(grid) => (grid.width, grid.height),
        }
    }

    pub fn block(&self) -> usize {
        match self {
            Self::Pairs(geometry) => geometry.block,
            Self::Lattice(_) => lattice::BLOCK,
        }
    }

    pub fn symbol_bits(&self) -> usize {
        match self {
            Self::Pairs(geometry) => geometry.symbol_bits,
            Self::Lattice(grid) => grid.symbol_bits(),
        }
    }

    pub fn intensity(&self) -> i16 {
        match self {
            Self::Pairs(geometry) => geometry.intensity,
            Self::Lattice(grid) => grid.intensity,
        }
    }

    pub fn frame_bytes(&self) -> usize {
        match self {
            Self::Pairs(geometry) => geometry.frame_bytes(),
            Self::Lattice(grid) => grid.frame_bytes(),
        }
    }

    /// Raised when a layer changes so much that saved measurements of
    /// `--optimise` no longer apply.
    pub fn version(&self) -> u8 {
        match self {
            Self::Pairs(_) => 1,
            Self::Lattice(grid) if grid.is_robust() => 4,
            Self::Lattice(grid) => 2 + u8::from(grid.gaps),
        }
    }

    /// What x264 calls the quality setting of this layer.
    pub fn quality_name(&self) -> &'static str {
        match self {
            Self::Pairs(_) => "CRF",
            Self::Lattice(_) => "QP",
        }
    }

    /// The lossiest quality (CRF, or QP for the lattice) that still restores.
    pub fn safe_quality(&self, parity: usize, intra: bool) -> u8 {
        match self {
            Self::Pairs(geometry) => safe_crf(geometry, parity, intra),
            Self::Lattice(grid) => grid.safe_qp(parity),
        }
    }

    /// The number of frames that store `protected` bytes of codewords.
    pub fn frames(&self, protected: u64) -> u64 {
        let stream = HEADER_BYTES as u64 + protected - ECC_SIZE as u64;
        let data = stream.div_ceil(self.frame_bytes() as u64);
        match self {
            Self::Pairs(_) => data,
            Self::Lattice(grid) => grid.total_frames(data),
        }
    }

    fn is_plain(&self, index: u64) -> bool {
        matches!(self, Self::Lattice(grid) if grid.is_plain(index))
    }

    fn modulate(&self, image: &mut [u8], payload: &[u8]) {
        match self {
            Self::Pairs(geometry) => modulate(image, *geometry, payload),
            Self::Lattice(grid) => grid.modulate(image, payload),
        }
    }
}

/// Fixed stealth-layer geometry derived from the output resolution, the
/// modulation block size, the modulation depth and the layer intensity.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub width: usize,
    pub height: usize,
    pub block: usize,
    /// Bits carried by one block pair: 2 for the default quaternary
    /// modulation, 4 for the dense sixteen-level layer, and 1 for the legacy
    /// binary layer (decode compatibility).
    pub symbol_bits: usize,
    /// The layer's outer luma level (see [`INTENSITY`]).
    pub intensity: i16,
    columns: usize,
    rows: usize,
    pairs: usize,
    bits: usize,
}

impl Geometry {
    /// The current stealth layout: two modulation bits per block pair.
    pub fn new(width: usize, height: usize, block: usize) -> Result<Self> {
        Self::build(width, height, block, 2, INTENSITY)
    }

    /// The dense stealth layout: four modulation bits per block pair across
    /// sixteen levels with the same outer span, twice the payload per frame.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn dense(width: usize, height: usize, block: usize) -> Result<Self> {
        Self::build(width, height, block, 4, INTENSITY)
    }

    /// The pre-density-stealth layout: one modulation bit per block pair.
    /// Encoding no longer produces this; the decoder still probes for it so
    /// older videos keep restoring.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn legacy(width: usize, height: usize, block: usize) -> Result<Self> {
        Self::build(width, height, block, 1, INTENSITY)
    }

    /// The full-parameter constructor: `symbol_bits` selects the modulation
    /// depth (1 legacy, 2 default, 4 dense) and `intensity` the outer luma
    /// level of the data layer.
    pub fn build(
        width: usize,
        height: usize,
        block: usize,
        symbol_bits: usize,
        intensity: i16,
    ) -> Result<Self> {
        validate_resolution(width, height)?;
        ensure!(
            width.is_multiple_of(block) && height.is_multiple_of(block),
            "the stealth video resolution must be a multiple of {block} pixels"
        );
        ensure!(
            matches!(symbol_bits, 1 | 2 | 4),
            "unsupported modulation depth"
        );
        ensure!(
            (MIN_INTENSITY..=MAX_INTENSITY).contains(&intensity),
            "the stealth intensity must be in {MIN_INTENSITY}..={MAX_INTENSITY}"
        );
        let columns = width / block;
        let rows = height / block;
        ensure!(
            rows > ANCHOR_TOP_ROWS + ANCHOR_BOTTOM_ROWS && columns > 2 * ANCHOR_COLS,
            "the video is too small for the stealth anchor border"
        );
        let pairs = (columns - 2 * ANCHOR_COLS) / 2;
        ensure!(pairs > 0, "the video is too small to carry stealth data");
        let bits = pairs * (rows - ANCHOR_TOP_ROWS - ANCHOR_BOTTOM_ROWS) * symbol_bits / 8 * 8;
        ensure!(
            bits >= 8 * 32,
            "the video is too small to carry a stealth data layer"
        );
        Ok(Self {
            width,
            height,
            block,
            symbol_bits,
            intensity,
            columns,
            rows,
            pairs,
            bits,
        })
    }

    pub fn frame_bytes(&self) -> usize {
        self.bits / 8
    }

    fn is_anchor(&self, col: usize, row: usize) -> bool {
        row < ANCHOR_TOP_ROWS
            || row >= self.rows - ANCHOR_BOTTOM_ROWS
            || col < ANCHOR_COLS
            || col >= self.columns - ANCHOR_COLS
    }

    /// The data rows also cover the top rows' inner blocks (the encode and
    /// decode agree on that layout), so only the border side columns and the
    /// bottom anchor row's blocks actually carry the checkerboard. The
    /// alignment score and the intensity measurement must not count the
    /// overwritten positions: their data content would dilute both.
    fn carries_anchor(&self, col: usize, row: usize) -> bool {
        self.is_anchor(col, row)
            && (col < ANCHOR_COLS
                || col >= self.columns - ANCHOR_COLS
                || row >= self.rows - ANCHOR_TOP_ROWS - ANCHOR_BOTTOM_ROWS)
    }

    fn anchor_count(&self) -> usize {
        (0..self.rows)
            .map(|row| {
                (0..self.columns)
                    .filter(|&col| self.carries_anchor(col, row))
                    .count()
            })
            .sum()
    }
}

/// Fixed stealth encoding settings resolved from the CLI and config file.
pub struct StealthSettings {
    pub layer: Layer,
    pub fps: u8,
    pub crf: u8,
    pub preset: String,
    pub intra: bool,
    /// Mux the looping background's audio into the output as AAC (the
    /// default); `--stealth-no-audio`/`stealth_no_audio` turns it off.
    pub audio: bool,
    /// Reed-Solomon parity per 255-byte codeword. Stealth defaults to 64
    /// (25% redundancy); the older 96-symbol default cost ~25% more frames
    /// and output size without rescuing a re-encoded dense layer in any
    /// measured round trip.
    pub parity: usize,
}

fn anchor_value(col: usize, row: usize, intensity: i16) -> u8 {
    if (col + row).is_multiple_of(2) {
        ANCHOR_MID + intensity as u8
    } else {
        ANCHOR_MID - intensity as u8
    }
}

fn fill_block(image: &mut [u8], block: usize, width: usize, x0: usize, y0: usize, value: u8) {
    for y in y0..y0 + block {
        let start = y * width + x0;
        image[start..start + block].fill(value);
    }
}

/// Sum distance between adjacent modulation levels for a block of `area`:
/// `n` levels (with `n = 1 << symbol_bits`) span the same ±`intensity` luma
/// range, so the step narrows as the depth grows. Both the modulator and the
/// demodulator derive this from the same formula, so quantisation is exact.
fn level_step(area: i64, symbol_bits: usize, intensity: i16) -> i64 {
    area * 2 * i64::from(intensity) / ((1i64 << symbol_bits) - 1)
}

/// The background luma is clamped to a range that leaves `intensity` levels
/// of headroom to the fixed 30..=225 sample extremes, so every modulation
/// level stays reachable from any clamped block. At the default intensity
/// 25 this reproduces the original 55..=200 window.
fn base_range(intensity: i16) -> (u8, u8) {
    ((30 + intensity) as u8, (225 - intensity) as u8)
}

/// Prepares one frame for encoding: clamps the background luma, stamps the
/// anchor checkerboard onto the border blocks, and applies the pair
/// modulation for `bits` (row-major, most significant bit first). Each pair
/// is modulated around its own mean so a symbol shifts both blocks in
/// opposite directions regardless of the background content; the decoder
/// recovers the symbol from the block-mean difference. Quaternary layers
/// carry two bits per pair across four luma levels; legacy layers one bit.
/// Data blocks past the end of `bits` keep the clamped background.
/// Bit `index` of a big-endian byte-aligned bitstream.
fn fetch_bit(bits: &[u8], index: usize) -> bool {
    bits[index / 8] >> (7 - index % 8) & 1 == 1
}

/// `symbol_bits`-bit symbol `index` of a big-endian byte-aligned bitstream.
fn fetch_symbol(bits: &[u8], index: usize, symbol_bits: usize) -> u8 {
    let offset = index * symbol_bits;
    (bits[offset / 8] >> (8 - offset % 8 - symbol_bits)) & ((1 << symbol_bits) - 1)
}

pub fn modulate_at(image: &mut [u8], geometry: Geometry, dx: usize, dy: usize, bits: &[u8]) {
    let width = geometry.width;
    let (low, high) = base_range(geometry.intensity);
    for value in &mut image[..width * geometry.height] {
        *value = (*value).clamp(low, high);
    }
    for row in 0..geometry.rows {
        modulate_row_at(image, geometry, dx, row * geometry.block + dy, bits, row);
    }
}

/// Per-block scan results gathered in a single read pass: the pixel sum and
/// the extremes that gate the uniform-share fast path of `set_block_sum`.
#[derive(Clone, Copy)]
struct BlockStats {
    sum: i32,
    min: i32,
    max: i32,
}

impl BlockStats {
    #[inline(always)]
    fn scan(image: &[u8], block: usize, width: usize, x0: usize, y0: usize) -> Self {
        let (mut sum, mut min, mut max) = (0u32, u8::MAX, u8::MIN);
        for y in y0..y0 + block {
            let start = y * width + x0;
            for &value in &image[start..start + block] {
                sum += u32::from(value);
                min = min.min(value);
                max = max.max(value);
            }
        }
        Self {
            sum: sum as i32,
            min: i32::from(min),
            max: i32::from(max),
        }
    }
}

/// Rewrites one block so its pixel sum hits `target` exactly. A uniform
/// shift cannot always reach the target (individual pixels clamp against
/// the fixed 30..=225 extremes long before the pair-mean correction is
/// done), and the truncation loss of a uniform shift is up to `area` sum
/// units - more than the dense layer's quantisation half-step.
///
/// The common case shares the needed change evenly: every pixel takes the
/// same step and the first `remaining % area` pixels take one extra unit,
/// taken only when neither the shared step nor the run-up can clamp any
/// pixel (the scan's min/max prove that). The rare
/// clamping case falls back to pixel-by-pixel distribution with suffix
/// headroom bookkeeping: every pixel moves as far as needed while staying
/// inside 30..=225, and the pair's mean-centring and level shift land
/// exactly.
///
/// Feasibility is guaranteed: `base_range` clamps the background to
/// [30+intensity, 225-intensity] and the modulation levels never ask for
/// more than `intensity * area` of sum change, so the target always lies
/// within the block's reachable 30*area..=225*area sum span.
#[inline(always)]
fn set_block_sum(
    image: &mut [u8],
    block: usize,
    width: usize,
    x0: usize,
    y0: usize,
    stats: BlockStats,
    target: i64,
) {
    let area = (block * block) as i32;
    let target = target.clamp(i64::from(30 * area), i64::from(225 * area)) as i32;
    let remaining = target - stats.sum;
    if remaining == 0 {
        return;
    }
    let share = remaining.div_euclid(area);
    let rest = remaining.rem_euclid(area);
    let share_fits = stats.min + share >= 30 && stats.max + share <= 225;
    let run_up_fits = rest == 0 || stats.max + share <= 224;
    if share_fits && run_up_fits {
        // Both bounds hold for every pixel, so the first `rest` pixels can
        // take the extra unit without looking at their values.
        for (y, first) in (y0..y0 + block).zip((0..).step_by(block)) {
            let start = y * width + x0;
            for (inner, value) in image[start..start + block].iter_mut().enumerate() {
                let extra = i32::from(first + (inner as i32) < rest);
                *value = (i32::from(*value) + share + extra) as u8;
            }
        }
        return;
    }
    let mut remaining = remaining;
    // Spread the needed change as an even per-pixel share, then give each
    // pixel the share it can actually take: the share is clamped to the
    // interval that still leaves the not-yet-visited pixels enough headroom
    // to absorb what is left, and to this pixel's own 30..=225 room.
    let head_down = stats.sum - 30 * area;
    let head_up = 225 * area - stats.sum;
    let mut seen_down = 0i32;
    let mut seen_up = 0i32;
    for y in y0..y0 + block {
        let start = y * width + x0;
        for (inner, value) in image[start..start + block].iter_mut().enumerate() {
            let position = (y - y0) * block + inner;
            let (down, up) = (i32::from(*value) - 30, 225 - i32::from(*value));
            let suffix_down = head_down - seen_down - down;
            let suffix_up = head_up - seen_up - up;
            let give = (remaining / (area - position as i32))
                .clamp(remaining - suffix_up, remaining + suffix_down)
                .clamp(-down, up);
            *value = (*value as i32 + give) as u8;
            remaining -= give;
            seen_down += down;
            seen_up += up;
        }
    }
    debug_assert_eq!(remaining, 0, "the modulation target must be reachable");
}

pub fn modulate(image: &mut [u8], geometry: Geometry, bits: &[u8]) {
    let luma = geometry.width * geometry.height;
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    // Every grid row owns a disjoint pixel band, so the rows can spread
    // over the worker pool. Tight machines stay serial: the FFmpeg encoder
    // and reader processes need those cores too, and sharing them measured
    // slower than the serial loop.
    if geometry.rows <= 2 || luma < 1 << 18 || workers < 6 {
        modulate_at(image, geometry, 0, 0, bits);
    } else {
        modulate_parallel(image, geometry, bits);
    }
}

/// Spreads the grid rows over the worker pool, four grid rows per task so a
/// 720p frame offers ~30 stealable chunks. Rows never share pixels (the
/// grid tiles the luma plane exactly), so this is a pure data split.
fn modulate_parallel(image: &mut [u8], geometry: Geometry, bits: &[u8]) {
    const ROWS_PER_TASK: usize = 4;
    let luma = geometry.width * geometry.height;
    let row_bytes = geometry.width * geometry.block;
    let (low, high) = base_range(geometry.intensity);
    image[..luma]
        .par_chunks_mut(row_bytes * ROWS_PER_TASK)
        .enumerate()
        .for_each(|(chunk, slice)| {
            for value in slice.iter_mut() {
                *value = (*value).clamp(low, high);
            }
            for inside in 0..ROWS_PER_TASK {
                let row = chunk * ROWS_PER_TASK + inside;
                if row >= geometry.rows {
                    break;
                }
                let offset = inside * row_bytes;
                modulate_row_at(
                    &mut slice[offset..offset + row_bytes],
                    geometry,
                    0,
                    0,
                    bits,
                    row,
                );
            }
        });
}

/// Applies one grid row's anchor blocks and pair modulation. `y0` is the
/// row's top edge: `dy`-shifted in the offset-aware serial path, band-local
/// zero in the parallel path where every grid row owns a disjoint pixel
/// band.
fn modulate_row_at(
    image: &mut [u8],
    geometry: Geometry,
    dx: usize,
    y0: usize,
    bits: &[u8],
    row: usize,
) {
    // A constant block size lets the compiler unroll the default's pixel
    // loops; the other sizes share the generic copy.
    match geometry.block {
        BLOCK => modulate_row(image, geometry, BLOCK, dx, y0, bits, row),
        block => modulate_row(image, geometry, block, dx, y0, bits, row),
    }
}

#[inline(always)]
fn modulate_row(
    image: &mut [u8],
    geometry: Geometry,
    block: usize,
    dx: usize,
    y0: usize,
    bits: &[u8],
    row: usize,
) {
    let width = geometry.width;
    for col in 0..geometry.columns {
        if geometry.is_anchor(col, row) {
            fill_block(
                image,
                block,
                width,
                col * block + dx,
                y0,
                anchor_value(col, row, geometry.intensity),
            );
        }
    }
    let area = (block * block) as i64;
    let step = if geometry.symbol_bits == 1 {
        area * i64::from(geometry.intensity)
    } else {
        level_step(area, geometry.symbol_bits, geometry.intensity)
    };
    let symbols = bits.len() * 8 / geometry.symbol_bits;
    for pair in 0..geometry.pairs {
        let index = row * geometry.pairs + pair;
        if index >= symbols {
            continue;
        }
        let col = ANCHOR_COLS + 2 * pair;
        let x0 = col * block + dx;
        let x1 = x0 + block;
        let stats_a = BlockStats::scan(image, block, width, x0, y0);
        let stats_b = BlockStats::scan(image, block, width, x1, y0);
        let middle = i64::from((stats_a.sum + stats_b.sum) / 2);
        let (target_a, target_b) = if geometry.symbol_bits == 1 {
            if fetch_bit(bits, index) {
                (middle + step, middle - step)
            } else {
                (middle - step, middle + step)
            }
        } else {
            // `n` evenly spaced levels over ±`intensity` luma; the encoding
            // and decoding steps are identical so target rounding is exact.
            let symbol = fetch_symbol(bits, index, geometry.symbol_bits);
            let delta = (2 * symbol as i64 - ((1i64 << geometry.symbol_bits) - 1)) * step / 2;
            (middle + delta, middle - delta)
        };
        set_block_sum(image, block, width, x0, y0, stats_a, target_a);
        set_block_sum(image, block, width, x1, y0, stats_b, target_b);
    }
}

/// A reusable running-sum (integral image) scratch buffer that averages any
/// block of the frame in constant time.
#[derive(Default)]
pub struct Raster {
    integral: Vec<u64>,
    stride: usize,
    width: usize,
    height: usize,
}

impl Raster {
    pub fn scan(&mut self, y: &[u8], width: usize, height: usize) {
        self.integral.clear();
        self.integral.resize((width + 1) * (height + 1), 0);
        self.stride = width + 1;
        self.width = width;
        self.height = height;
        for row in 0..height {
            let mut sum = 0u64;
            for col in 0..width {
                sum += u64::from(y[row * width + col]);
                self.integral[(row + 1) * self.stride + (col + 1)] =
                    self.integral[row * self.stride + (col + 1)] + sum;
            }
        }
    }

    // Shifted candidate blocks can poke past the frame border, so the sums
    // clamp to the available pixels; partial edge blocks simply score lower.
    fn sum(&self, x0: usize, y0: usize, size: usize) -> u64 {
        let stride = self.stride;
        let x1 = (x0 + size).min(self.width);
        let y1 = (y0 + size).min(self.height);
        if x1 <= x0 || y1 <= y0 {
            return DIFFERENT_SUM_SENTINEL;
        }
        self.integral[y1 * stride + x1] + self.integral[y0 * stride + x0]
            - self.integral[y0 * stride + x1]
            - self.integral[y1 * stride + x0]
    }
}

/// Scores every grid shift by comparing each anchor block's mean luma with
/// the expected checkerboard sign; returns the best shift when it clearly
/// beats every other candidate.
pub fn find_alignment(y: &[u8], geometry: Geometry, raster: &mut Raster) -> Option<(usize, usize)> {
    raster.scan(y, geometry.width, geometry.height);
    let block = geometry.block;
    let mut best: Option<(usize, usize, i64)> = None;
    let mut runner_up = i64::MIN;
    for dy in 0..block {
        for dx in 0..block {
            let mut score = 0i64;
            for row in 0..geometry.rows {
                for col in 0..geometry.columns {
                    if !geometry.carries_anchor(col, row) {
                        continue;
                    }
                    let mean = i64::try_from(raster.sum(col * block + dx, row * block + dy, block))
                        .unwrap_or(i64::MAX);
                    score += if (col + row) % 2 == 0 { mean } else { -mean };
                }
            }
            if score > best.map_or(i64::MIN, |(_, _, score)| score) {
                if let Some((_, _, previous)) = best {
                    runner_up = runner_up.max(previous);
                }
                best = Some((dx, dy, score));
            } else if score > runner_up {
                runner_up = score;
            }
        }
    }
    let (dx, dy, score) = best?;
    let margin = i64::from(ANCHOR_MARGIN) * geometry.anchor_count() as i64;
    (score - runner_up > margin).then_some((dx, dy))
}

/// Demodulates `out.len()` bytes from a frame's integral image; `raster.scan`
/// must have run on the luma plane first. Legacy layers carry one bit per
/// pair (one when the first block's mean luma tops the second's); current
/// layers quantise the block-mean difference into 4 or 16 levels that each
/// stand for `symbol_bits` bits. `gain` is the share of the written
/// amplitude that survived the video encoder (see [`fit_gain`]).
pub fn demodulate(
    geometry: Geometry,
    offset: (usize, usize),
    raster: &Raster,
    gain: f32,
    out: &mut [u8],
) {
    decide(
        geometry,
        &raster_differences(geometry, offset, raster),
        gain,
        out,
    );
}

/// Every data pair's block-sum difference, in stream order.
fn raster_differences(geometry: Geometry, offset: (usize, usize), raster: &Raster) -> Vec<i32> {
    let (dx, dy) = offset;
    let block = geometry.block;
    pair_differences(geometry, |row, sums| {
        for (col, sum) in (ANCHOR_COLS..).zip(sums) {
            *sum = raster.sum(col * block + dx, row * block + dy, block) as u32;
        }
    })
}

/// The same differences straight from the luma plane. Once the alignment is
/// known every block is read exactly once, so summing the pixels beats
/// building the integral image of the whole frame first.
fn plane_differences(geometry: Geometry, offset: (usize, usize), luma: &[u8]) -> Vec<i32> {
    let (dx, dy) = offset;
    let block = geometry.block;
    let first = ANCHOR_COLS * block + dx;
    pair_differences(geometry, |row, sums| {
        sums.fill(0);
        let lines = luma
            .chunks_exact(geometry.width)
            .skip(row * block + dy)
            .take(block);
        for line in lines {
            match block {
                BLOCK => add_line::<BLOCK>(&line[first..], sums),
                _ => {
                    for (sum, pixels) in sums.iter_mut().zip(line[first..].chunks(block)) {
                        *sum += pixels.iter().map(|&value| u32::from(value)).sum::<u32>();
                    }
                }
            }
        }
    })
}

fn add_line<const B: usize>(line: &[u8], sums: &mut [u32]) {
    let (blocks, partial) = line.as_chunks::<B>();
    for (sum, pixels) in sums.iter_mut().zip(blocks) {
        *sum += pixels.iter().map(|&value| u32::from(value)).sum::<u32>();
    }
    // A shifted grid can push the last block past the frame border.
    if let Some(sum) = sums.get_mut(blocks.len()) {
        *sum += partial.iter().map(|&value| u32::from(value)).sum::<u32>();
    }
}

/// `block_sums` fills the sums of one grid row's data blocks.
fn pair_differences(geometry: Geometry, mut block_sums: impl FnMut(usize, &mut [u32])) -> Vec<i32> {
    let pairs = (geometry.frame_bytes() * 8).div_ceil(geometry.symbol_bits);
    let mut differences = Vec::with_capacity(pairs + geometry.pairs);
    let mut sums = vec![0u32; 2 * geometry.pairs];
    for row in 0..pairs.div_ceil(geometry.pairs) {
        block_sums(row, &mut sums);
        let row = sums.as_chunks::<2>().0.iter();
        differences.extend(row.map(|&[a, b]| a as i32 - b as i32));
    }
    differences.truncate(pairs);
    differences
}

/// The difference between two adjacent levels is `2 * step`.
fn decision_step(geometry: Geometry) -> f32 {
    let area = (geometry.block * geometry.block) as i64;
    level_step(area, geometry.symbol_bits, geometry.intensity) as f32
}

/// Quantises the differences and packs the symbols most significant first.
fn decide(geometry: Geometry, differences: &[i32], gain: f32, out: &mut [u8]) {
    let bits = geometry.symbol_bits;
    let levels = 1i32 << bits;
    let scale = 0.5 / (decision_step(geometry) * gain);
    let middle = levels as f32 / 2.0;
    let symbol = |difference: i32| {
        if bits == 1 {
            u8::from(difference > 0)
        } else {
            // The levels sit 2*step apart, centred on zero.
            ((difference as f32 * scale + middle) as i32).clamp(0, levels - 1) as u8
        }
    };
    for (byte, pairs) in out.iter_mut().zip(differences.chunks_exact(8 / bits)) {
        *byte = pairs.iter().fold(0, |value, &pair| {
            (u32::from(value) << bits) as u8 | symbol(pair)
        });
    }
}

/// Estimates how much of the written amplitude survived the video encoder.
/// Quantisation shrinks the pattern by a few percent, which moves the outer
/// levels of a dense layer half way to their neighbours; the right scale is
/// the one that leaves the differences closest to the level centres.
/// `None` without enough data pairs to tell.
fn fit_gain(geometry: Geometry, differences: &[i32]) -> Option<f32> {
    const SAMPLES: usize = 4096;
    if geometry.symbol_bits == 1 || differences.len() < 256 {
        return None;
    }
    let stride = differences.len().div_ceil(SAMPLES);
    let samples: Vec<f32> = differences
        .iter()
        .step_by(stride)
        .map(|&difference| difference as f32)
        .collect();
    let middle = (1i32 << geometry.symbol_bits) as f32 / 2.0;
    let error = |gain: f32| {
        let scale = 0.5 / (decision_step(geometry) * gain);
        samples
            .iter()
            .map(|&sample| {
                // Position in level spacings; the centres sit at n + 0.5.
                let position = sample * scale;
                let level = (position + middle) as i32 as f32;
                let centre = level.clamp(0.0, 2.0 * middle - 1.0) - middle + 0.5;
                (position - centre) * (position - centre)
            })
            .sum::<f32>()
    };
    (70..=108)
        .map(|percent| percent as f32 / 100.0)
        .map(|gain| (gain, error(gain)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(gain, _)| gain)
}

/// The lossiest CRF that left the error correction a comfortable margin in
/// measured x264 round trips (ultrafast to slow, synthetic and noisy
/// backgrounds). It follows the luma spacing of the modulation levels; very
/// faint layers, less parity than the default 64 symbols, all-intra video (no
/// later frame refines a block) and 2 px blocks need more care.
pub fn safe_crf(geometry: &Geometry, parity: usize, intra: bool) -> u8 {
    let (symbol_bits, intensity) = (geometry.symbol_bits, geometry.intensity);
    let spacing = 2.0 * f64::from(intensity) / ((1u32 << symbol_bits) - 1) as f64;
    let faint = 0.4 * f64::from(10 - intensity.min(10));
    let parity = (64.0 / parity.min(64) as f64).log2();
    let intra = if intra { 3.0 } else { 0.0 };
    // The H.264 deblocking filter smooths patterns below its 4 px grid.
    let small = if geometry.block < BLOCK { 5.0 } else { 0.0 };
    (12.5 + 4.2 * (spacing / 3.33).log2() - faint - parity - intra - small).clamp(0.0, 51.0) as u8
}

/// Sizes a fresh frame reservoir before it is filled from FFmpeg.
const fn frame_len((width, height): (usize, usize)) -> usize {
    width * height * 3 / 2
}

/// Spawns the two FFmpeg processes (the looping background reader and the
/// encoder that muxes the looping background audio), modulates the
/// Reed-Solomon stream into the frames, and returns the finished temporary
/// video.
pub(crate) fn encode<R: Read + Send>(
    tools: &Tools,
    background: &Path,
    settings: &StealthSettings,
    layout: Layout,
    dir: &Path,
    mut stream: R,
) -> Result<NamedTempFile> {
    let layer = settings.layer;
    let (width, height) = layer.size();
    let transport_header = stealth_transport(
        Grid {
            width,
            height,
            block: layer.block(),
        },
        settings.parity,
        layout.protected,
        layer.symbol_bits() as u8,
        layer.intensity() as u8,
    );
    let frames = layer.frames(layout.protected);
    let tmp = tempfile::Builder::new()
        .prefix(".file2video-")
        .tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))?;
    crate::details::writes(tmp.path());
    let crf = settings.crf.to_string();
    let fps = settings.fps.to_string();
    let size = format!("{width}x{height}");

    let background_frames = Background::start(tools, background, (width, height), &fps, 0)?;

    let encoder = if matches!(layer, Layer::Lattice(_)) {
        // Only x264 has the settings this layer depends on.
        ensure!(tools.gpu == Gpu::Off, "this stealth layer needs libx264");
        crate::details::runs_on_cpu();
        crate::details::show(
            "Encoder",
            &format!("libx264, preset {}, QP {}", settings.preset, settings.crf),
        );
        Encoder::Cpu
    } else {
        tools.select_encoder(settings.crf, &settings.preset)?
    };
    let mut cmd = Command::new(&tools.ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args([
            "-f",
            "rawvideo",
            "-pixel_format",
            "yuv420p",
            "-video_size",
            &size,
            "-framerate",
            &fps,
            "-i",
            "pipe:0",
            "-stream_loop",
            "-1",
            "-i",
        ])
        .arg(local_path(background))
        .args(if settings.audio {
            vec!["-map", "0:v", "-map", "1:a:0?", "-shortest"]
        } else {
            vec!["-map", "0:v", "-shortest"]
        });
    if let Encoder::Gpu(backend) = encoder {
        for arg in backend.device_args() {
            cmd.arg(arg);
        }
    }
    if settings.intra {
        cmd.args(["-g", "1"]);
    }
    cmd.arg("-filter_threads").arg("1");
    let quality;
    match encoder {
        Encoder::Cpu => {
            cmd.args(["-vf", "format=yuv420p"]).args([
                "-c:v",
                "libx264",
                "-preset",
                &settings.preset,
            ]);
            if let Layer::Lattice(grid) = layer {
                cmd.args([
                    "-x264-params",
                    &grid.x264_params(settings.crf, &settings.preset),
                ]);
            } else {
                cmd.args(["-crf", &crf]);
            }
            cmd.args(["-threads:v", &tools.threads.to_string()])
                .args(["-pix_fmt", "yuv420p"]);
        }
        Encoder::Gpu(backend) => {
            let chain = backend.filter_chain("format=yuv420p");
            cmd.args(["-vf", &chain])
                .args(["-c:v", backend.encoder_name()]);
            quality = backend.quality_args(settings.crf, &settings.preset);
            cmd.args(&quality);
            if backend.passes_pix_fmt() {
                cmd.args(["-pix_fmt", "yuv420p"]);
            }
        }
    }
    if settings.audio {
        cmd.args(["-c:a", "aac", "-b:a", "192k"]);
    }
    cmd.args(["-f", "mp4"])
        .arg(local_path(tmp.path()))
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    let mut process = tools.spawn(cmd)?;
    let pipe = process.child.stdin.take().context("missing FFmpeg stdin")?;
    let mut writer = Writer::start(
        pipe,
        background_frames.frames,
        layer,
        Progress::new("Encode", frames),
    );
    let outcome = (|| -> Result<u64> {
        let codec = ecc::Codec::new(settings.parity);
        writer.push(&MARKER)?;
        writer.push(&transport_header)?;
        let header = layout.ecc_header(settings.parity);
        codec.encode(
            header.as_slice().chain(stream.by_ref()),
            ECC_SIZE as u64 + layout.encrypted,
            |data| writer.push(data),
        )?;
        writer.finish()
    })();
    let sent = match outcome {
        Ok(sent) => sent,
        Err(error) => {
            drop(background_frames.process);
            return Err(process.explain(error));
        }
    };
    drop(background_frames.process);
    process.finish()?;
    ensure!(sent >= 1, "no stealth frames were written");
    Ok(tmp)
}

/// Writes a lattice layer as VP9 over hidden pictures of the background.
pub(crate) fn overlay<R: Read + Send>(
    tools: &Tools,
    background: &Path,
    settings: &StealthSettings,
    layout: Layout,
    dir: &Path,
    mut stream: R,
    journal: Option<&Journal>,
) -> Result<NamedTempFile> {
    let Layer::Lattice(grid) = settings.layer else {
        anyhow::bail!("this stealth layer cannot be written as VP9");
    };
    let (width, height) = (grid.width, grid.height);
    let transport_header = stealth_transport(
        Grid {
            width,
            height,
            block: lattice::BLOCK,
        },
        settings.parity,
        layout.protected,
        grid.symbol_bits() as u8,
        grid.intensity as u8,
    );
    let total = settings.layer.frames(layout.protected);
    let tmp = tempfile::Builder::new()
        .prefix(".file2video-")
        .tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))?;
    crate::details::writes(tmp.path());
    let size = grid.frame_bytes();
    let economy = Economy {
        fps: settings.fps,
        hold: 1,
        crf: overlay::QUALITY,
        limit: (size * 8) as u64 * u64::from(settings.fps) * 8 / 100,
        level: grid.level(),
        interval: 250,
        pictures: total,
    };
    let (clean, muxer) = overlay::start(
        tools,
        background,
        (width, height),
        &economy,
        settings.audio.then_some("192k"),
        tmp.path(),
        dir,
    )?;
    crate::details::runs_on_cpu();
    crate::details::show("Encoder", overlay::NAME);
    let shape = grid.shape();
    let mut progress = Progress::new("Encode", total);
    let written = overlay::lay(
        clean,
        muxer,
        1,
        journal,
        |payload: &Vec<u8>, picture| grid.overlay(&shape, &picture.luma, payload),
        |frames| Ok(progress.update(frames, frames * size as u64)?),
        |send| {
            let mut waiting = [&MARKER[..], &transport_header].concat();
            let codec = ecc::Codec::new(settings.parity);
            let header = layout.ecc_header(settings.parity);
            codec.encode(
                header.as_slice().chain(stream.by_ref()),
                ECC_SIZE as u64 + layout.encrypted,
                |data| {
                    waiting.extend_from_slice(data);
                    let whole = waiting.len() / size * size;
                    for payload in waiting[..whole].chunks(size) {
                        send(payload.to_vec())?;
                    }
                    waiting.drain(..whole);
                    Ok(())
                },
            )?;
            if waiting.is_empty() {
                return Ok(());
            }
            send(waiting)
        },
    )?;
    ensure!(
        written == total,
        "the video has {written} instead of {total} frames"
    );
    Ok(tmp)
}

/// The frames of a video that starts again whenever it ends.
pub(crate) struct Background {
    frames: BgFrames,
    process: Process,
}

impl Background {
    pub(crate) fn start(
        tools: &Tools,
        path: &Path,
        (width, height): (usize, usize),
        fps: &str,
        level: u8,
    ) -> Result<Self> {
        let mut command = tools.command();
        command
            .args(["-stream_loop", "-1", "-i"])
            .arg(local_path(path))
            .arg("-vf")
            .arg(overlay::filters((width, height), level))
            .args(["-r", fps])
            .args(tools.frame_sync_cfr_args()?)
            .args(["-f", "rawvideo", "-pix_fmt", "yuv420p", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        let mut process = tools.spawn(command)?;
        let pipe = process
            .child
            .stdout
            .take()
            .context("missing FFmpeg stdout")?;
        Ok(Self {
            frames: BgFrames::start(pipe, frame_len((width, height))),
            process,
        })
    }

    /// Puts the next frame in `frame`, whose memory is used again.
    pub(crate) fn next(&mut self, frame: &mut Vec<u8>) -> Result<()> {
        let next = self.frames.next()?;
        self.frames.recycle(std::mem::replace(frame, next));
        Ok(())
    }
}

/// Prefetches background frames on a dedicated worker thread so the raw
/// FFmpeg pipe keeps being drained while the current frame is modulated and
/// encoded. The worker owns the child's stdout; dropping the receiver (and
/// then the pipe with it) makes FFmpeg exit with a broken pipe.
struct BgFrames {
    frames: Option<std::sync::mpsc::Receiver<Vec<u8>>>,
    /// Spent buffers on their way back to the reader thread.
    spares: std::sync::mpsc::Sender<Vec<u8>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl BgFrames {
    fn start(pipe: ChildStdout, frame_len: usize) -> Self {
        let (sender, receiver) = std::sync::mpsc::sync_channel(2);
        let (spares, spares_rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let worker = std::thread::spawn(move || {
            let mut pipe = pipe;
            loop {
                let mut frame = spares_rx.try_recv().unwrap_or_default();
                frame.resize(frame_len, 0);
                if pipe.read_exact(&mut frame).is_err() || sender.send(frame).is_err() {
                    break;
                }
            }
        });
        Self {
            frames: Some(receiver),
            spares,
            worker: Some(worker),
        }
    }

    /// The next background frame, or an error once the background reader
    /// stopped (end of stream or FFmpeg failure).
    fn next(&mut self) -> Result<Vec<u8>> {
        self.frames
            .as_ref()
            .and_then(|frames| frames.recv().ok())
            .ok_or_else(|| anyhow::anyhow!("the stealth background video ended"))
    }

    /// Returns a spent frame buffer for the next background frame.
    fn recycle(&self, frame: Vec<u8>) {
        let _ = self.spares.send(frame);
    }
}

impl Drop for BgFrames {
    fn drop(&mut self) {
        // Dropping the receiver first unblocks a worker waiting on `send`;
        // joining afterwards can only wait for a pending pipes read at worst.
        if let Some(worker) = self.worker.take() {
            drop(self.frames.take());
            let _ = worker.join();
        }
    }
}

/// A modulated frame waiting for the encoder pipe. `bits` counts the
/// payload bytes the frame carries (the final frame may carry fewer).
struct Frame {
    image: Vec<u8>,
    bits: usize,
}

/// Pipelined encoder feeder: a producer worker overlaps the modulation of
/// the next frame with the FFmpeg encoder consuming the current one, while
/// the writer thread only ships ready frames down the pipe. The producer's
/// image buffers recycle through the `spares` channel, so steady state
/// allocates nothing.
struct Writer {
    pipe: ChildStdin,
    /// Payload chunks for the producer; dropping it ends the stream.
    inbox: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    /// Ready frames back from the producer, bounded to keep at most a
    /// couple of frames in flight.
    frames: Option<std::sync::mpsc::Receiver<Frame>>,
    /// Spent image buffers returned to the producer for reuse.
    spares: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    failure: std::sync::Arc<std::sync::Mutex<Option<anyhow::Error>>>,
    worker: Option<std::thread::JoinHandle<()>>,
    sent: u64,
    /// Payload bytes in the frames sent so far, and given to the worker.
    bytes: u64,
    pushed: u64,
    /// The most payload that may wait in memory.
    ahead: u64,
}

impl Writer {
    fn start(pipe: ChildStdin, bg_frames: BgFrames, layer: Layer, progress: Progress) -> Self {
        let (inbox, inbox_rx) = std::sync::mpsc::channel();
        let (frame_tx, frames) = std::sync::mpsc::sync_channel(2);
        let (spares_tx, spares) = std::sync::mpsc::channel();
        let failure = std::sync::Arc::new(std::sync::Mutex::new(None));
        let worker_failure = std::sync::Arc::clone(&failure);
        let worker = std::thread::spawn(move || {
            if let Err(error) = write_frames(bg_frames, layer, progress, inbox_rx, frame_tx, spares)
            {
                *worker_failure.lock().unwrap() = Some(error);
            }
        });
        Self {
            pipe,
            inbox: Some(inbox),
            frames: Some(frames),
            spares: Some(spares_tx),
            failure,
            worker: Some(worker),
            sent: 0,
            bytes: 0,
            pushed: 0,
            ahead: 8 * layer.frame_bytes() as u64,
        }
    }

    fn check_failure(&self) -> Result<()> {
        match self.failure.lock().unwrap().take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn push(&mut self, data: &[u8]) -> Result<()> {
        self.check_failure()?;
        if !data.is_empty() {
            let inbox = self
                .inbox
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("the stealth frame worker already stopped"))?;
            if inbox.send(data.to_vec()).is_err() {
                self.check_failure()?;
                anyhow::bail!("the stealth frame worker stopped unexpectedly");
            }
            self.pushed += data.len() as u64;
        }
        // The error correction is much faster than the video encoder: wait
        // for frames instead of keeping the whole file in memory. The worker
        // holds a few frames at most, so more must be on their way.
        while self.pushed - self.bytes > self.ahead {
            match self.frames.as_ref().expect("writer dropping").recv() {
                Ok(frame) => self.write_frame(frame)?,
                Err(_) => {
                    self.check_failure()?;
                    anyhow::bail!("the stealth frame worker stopped unexpectedly");
                }
            }
        }
        // Ship every frame that is already ready so the producer never runs
        // further ahead than its bounded frame queue.
        loop {
            match self.frames.as_ref().expect("writer dropping").try_recv() {
                Ok(frame) => self.write_frame(frame)?,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.check_failure()?;
                    anyhow::bail!("the stealth frame worker stopped unexpectedly");
                }
            }
        }
        Ok(())
    }

    fn write_frame(&mut self, frame: Frame) -> Result<()> {
        self.pipe
            .write_all(&frame.image)
            .context("could not send a modulated frame to FFmpeg")?;
        self.bytes += frame.bits as u64;
        self.sent += 1;
        if let Some(spares) = self.spares.as_ref() {
            let _ = spares.send(frame.image);
        }
        Ok(())
    }

    /// Consumes the writer: closes the payload inbox (which ends the
    /// producer's stream, final partial frame included), writes every
    /// remaining ready frame, closes the encoder's stdin so FFmpeg finalises
    /// the file, and returns the number of frames written.
    fn finish(mut self) -> Result<u64> {
        drop(self.inbox.take());
        drop(self.spares.take());
        let frames = self.frames.take();
        if let Some(frames) = frames.as_ref() {
            while let Ok(frame) = frames.recv() {
                self.write_frame(frame)?;
            }
        }
        drop(frames);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.check_failure()?;
        ensure!(self.sent >= 1, "no stealth frames were written");
        Ok(self.sent)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Unblock the worker from both sides so a failed encode cannot
        // leave a thread waiting on a channel nobody reads anymore.
        drop(self.inbox.take());
        drop(self.frames.take());
        drop(self.spares.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// The producer side of the writer pipeline: modulates payload bytes onto
/// background frames and hands the results to the writer thread.
fn write_frames(
    mut bg_frames: BgFrames,
    layer: Layer,
    mut progress: Progress,
    inbox: std::sync::mpsc::Receiver<Vec<u8>>,
    frames: std::sync::mpsc::SyncSender<Frame>,
    spares: std::sync::mpsc::Receiver<Vec<u8>>,
) -> Result<()> {
    let frame_bytes = layer.frame_bytes();
    let mut pending: Vec<u8> = Vec::new();
    let mut sent = 0u64;
    let mut bytes = 0u64;
    let mut render = |pending: &[u8], used: usize| -> Result<Frame> {
        while let Ok(spent) = spares.try_recv() {
            bg_frames.recycle(spent);
        }
        let mut image = bg_frames.next()?;
        if used > 0 {
            layer.modulate(&mut image, &pending[..used]);
        }
        Ok(Frame { image, bits: used })
    };
    let mut done = false;
    while !done {
        loop {
            match inbox.recv() {
                Ok(chunk) => {
                    pending.extend_from_slice(&chunk);
                    if pending.len() >= frame_bytes {
                        break;
                    }
                }
                Err(_) => {
                    done = true;
                }
            }
            if done {
                break;
            }
        }
        // Frame bit counts are multiples of eight, so frame boundaries sit
        // on byte boundaries and no bit-level bookkeeping is needed while
        // the payload arrives in byte chunks.
        let whole = pending.len() / frame_bytes * frame_bytes;
        for payload in pending[..whole].chunks_exact(frame_bytes) {
            while layer.is_plain(sent) {
                if frames.send(render(&[], 0)?).is_err() {
                    anyhow::bail!("the stealth writer stopped accepting frames");
                }
                sent += 1;
            }
            let frame = render(payload, frame_bytes)?;
            if frames.send(frame).is_err() {
                anyhow::bail!("the stealth writer stopped accepting frames");
            }
            sent += 1;
            bytes += frame_bytes as u64;
            progress.update(sent, bytes)?;
        }
        pending.drain(..whole);
    }
    // The very last frame may carry fewer bits: missing bits keep the
    // clamped background, and rogue decoder output is caught by the strict
    // stream length plus Reed-Solomon parity.
    if !pending.is_empty() {
        while layer.is_plain(sent) {
            let _ = frames.send(render(&[], 0)?);
            sent += 1;
        }
        let used = pending.len();
        let frame = render(&pending, used)?;
        let _ = frames.send(frame);
        sent += 1;
        bytes += used as u64;
        progress.update(sent, bytes)?;
    }
    if matches!(layer, Layer::Lattice(grid) if grid.gaps) {
        // The encoder uses the last frame as a reference.
        let _ = frames.send(render(&[], 0)?);
        sent += 1;
        progress.update(sent, bytes)?;
    }
    Ok(())
}

/// Blind stealth decoder: reads raw yuv420p frames from FFmpeg, finds the
/// anchor alignment on the first frame, verifies the stealth marker and
/// transport header, and exposes the remaining Reed-Solomon stream bytes
/// through `Read`.
pub(crate) struct Reader<R> {
    pipe: R,
    image: Vec<u8>,
    geometry: Geometry,
    offset: (usize, usize),
    gain: f32,
    /// Recent frames' gains and differences, oldest first, for second readings.
    history: VecDeque<(f32, Vec<i32>)>,
    /// Marker, transport header and codewords; the rest of the final frame
    /// is plain background.
    stream_len: u64,
    buffer: Vec<u8>,
    pos: usize,
    parity: usize,
    protected: u64,
    /// Refuse second readings, to measure with a margin.
    pub(crate) strict: bool,
    read: u64,
    bytes: u64,
    progress: Progress,
}

/// A stealth video of either layer.
pub(crate) enum AnyReader<R> {
    Pairs(Box<Reader<std::io::Chain<std::io::Cursor<Vec<u8>>, R>>>),
    Lattice(Box<lattice::Reader<R>>),
}

impl<R: Read> AnyReader<R> {
    pub(crate) fn open(mut pipe: R, width: usize, height: usize) -> Result<Self> {
        // The lattice starts in the first frame, or in the second when it has
        // gaps.
        let frame = frame_len((width, height));
        let mut start = Vec::with_capacity(2 * frame);
        for gaps in [false, true] {
            let before = start.len();
            Read::by_ref(&mut pipe)
                .take(frame as u64)
                .read_to_end(&mut start)?;
            if start.len() < before + frame {
                break;
            }
            match lattice::Reader::open(pipe, &start[before..], width, height, gaps) {
                Ok(reader) => return Ok(Self::Lattice(Box::new(reader))),
                Err(back) => pipe = back,
            }
        }
        let pipe = std::io::Cursor::new(start).chain(pipe);
        Ok(Self::Pairs(Box::new(Reader::open(pipe, width, height)?)))
    }

    pub(crate) fn set_strict(&mut self, strict: bool) {
        match self {
            Self::Pairs(reader) => reader.strict = strict,
            Self::Lattice(reader) => reader.strict = strict,
        }
    }

    pub(crate) fn parity(&self) -> usize {
        match self {
            Self::Pairs(reader) => reader.parity(),
            Self::Lattice(reader) => reader.parity(),
        }
    }

    /// The kind of layer, to make another one like it.
    pub(crate) fn found(&self) -> crate::Found {
        let (dense, intensity) = match self {
            Self::Pairs(reader) => (reader.geometry.symbol_bits == 4, None),
            Self::Lattice(reader) => reader.look(),
        };
        crate::Found::Stealth { dense, intensity }
    }

    /// Whether any other compression destroys it.
    pub(crate) fn is_fragile(&self) -> bool {
        match self {
            Self::Pairs(reader) => {
                // Blocks of four pixels are the smallest that survive some.
                reader.geometry.symbol_bits == 4 || reader.geometry.block < 4
            }
            Self::Lattice(reader) => reader.look().0,
        }
    }

    pub(crate) fn protected(&self) -> u64 {
        match self {
            Self::Pairs(reader) => reader.protected(),
            Self::Lattice(reader) => reader.protected(),
        }
    }

    pub(crate) fn finish(self) -> Result<()> {
        match self {
            Self::Pairs(reader) => reader.finish(),
            Self::Lattice(reader) => reader.finish(),
        }
    }
}

impl<R: Read> Read for AnyReader<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Pairs(reader) => reader.read(out),
            Self::Lattice(reader) => reader.read(out),
        }
    }
}

impl<R: Read> ecc::Reread for AnyReader<R> {
    fn reread(&self, behind: usize, attempt: usize, out: &mut [u8]) -> bool {
        match self {
            Self::Pairs(reader) => reader.reread(behind, attempt, out),
            Self::Lattice(reader) => reader.reread(behind, attempt, out),
        }
    }
}

/// The marker has no error correction, so accept some damage; a match by
/// chance is still rejected by the first codeword or the transport header.
pub fn resembles_marker(data: &[u8]) -> bool {
    let wrong: u32 = data
        .iter()
        .zip(MARKER)
        .map(|(a, b)| (a ^ b).count_ones())
        .sum();
    data.len() >= MARKER.len() && wrong <= 20
}

/// A probed layout with its grid shift, gain and the bytes read so far.
type Candidate = (Geometry, (usize, usize), f32, Vec<u8>);

/// Even block sizes that could fit `width` x `height`, in probe order.
fn candidate_blocks(width: usize, height: usize) -> impl Iterator<Item = usize> {
    CANDIDATE_BLOCKS
        .into_iter()
        .filter(move |&block| width.is_multiple_of(block) && height.is_multiple_of(block))
}

impl<R: Read> Reader<R> {
    /// Opens a stealth stream without knowing the encoder's block size,
    /// modulation depth or intensity: every even candidate block that fits
    /// the resolution is demodulated with the quaternary (two bits per
    /// pair), dense (four bits per pair) and legacy (one bit per pair)
    /// layers from the incoming frames until the sync marker, transport
    /// header and the header's own block size all agree on one candidate.
    /// The layer intensity is measured from the anchor checkerboard, so the
    /// probe matches the written layer without trying every setting. The
    /// default block is probed first, then the faster smaller ones, then
    /// the sturdier larger ones. Only the frames needed for detection are
    /// consumed.
    pub(crate) fn open(mut pipe: R, width: usize, height: usize) -> Result<Self> {
        let luma = width * height;
        let mut image = vec![0; luma * 3 / 2];
        pipe.read_exact(&mut image)
            .map_err(|error| anyhow::anyhow!("no complete frame from FFmpeg: {error}"))?;
        let mut raster = Raster::default();
        raster.scan(&image[..luma], width, height);
        // Candidates that passed the sync-marker check, in probe order.
        let mut alive: Vec<Candidate> = Vec::new();
        for block in candidate_blocks(width, height) {
            let Ok(probe) = Geometry::new(width, height, block) else {
                continue;
            };
            // The anchor checkerboard pins the alignment for every layer.
            let Some(at) = find_alignment(&image[..luma], probe, &mut raster) else {
                continue;
            };
            let intensity = measured_intensity(&raster, probe, at);
            for symbol_bits in [2usize, 4, 1] {
                let Ok(geometry) = Geometry::build(width, height, block, symbol_bits, intensity)
                else {
                    continue;
                };
                // Only the header is certain to be data in a short video.
                let differences = raster_differences(geometry, at, &raster);
                let header = (OPENING_BYTES * 8 / symbol_bits).min(differences.len());
                let mut gains = vec![1.0];
                if let Some(fitted) = fit_gain(geometry, &differences[..header]) {
                    gains.extend([0.0, -0.04, 0.04, -0.08, 0.08].map(|shift| fitted + shift));
                }
                for gain in gains {
                    let mut buffer = vec![0; geometry.frame_bytes()];
                    decide(geometry, &differences, gain, &mut buffer);
                    if resembles_marker(&buffer) {
                        alive.push((geometry, at, gain, buffer));
                    }
                }
            }
        }
        // Feed the surviving candidates until one has a complete first
        // codeword. That is error-corrected and repeats every length, so it
        // settles the match; an undamaged transport header is second best.
        let mut read = 1u64;
        let (index, parity, protected, intensity) = loop {
            let mut fallback = None;
            let mut winner = None;
            for (index, (geometry, _, _, buffer)) in alive.iter().enumerate() {
                if buffer.len() < OPENING_BYTES {
                    continue;
                }
                let header = &buffer[MARKER.len()..HEADER_BYTES];
                // The recorded intensity is exact; the anchors only estimate
                // it. Older videos leave it and the depth at zero.
                let recorded = i16::from(transport_vote(header)[11]);
                let close = (recorded - geometry.intensity).abs() <= 2;
                let intensity = if close { recorded } else { geometry.intensity };
                let parsed = parse_transport(header).ok().filter(|parsed| {
                    parsed.width == width
                        && parsed.height == height
                        && parsed.block == geometry.block
                        && [0, geometry.symbol_bits].contains(&usize::from(parsed.symbol_bits))
                        && (close || recorded == 0)
                });
                let word = &buffer[HEADER_BYTES..OPENING_BYTES];
                let expected = parsed.map(|parsed| parsed.parity);
                if let Some((parity, layout)) = ecc::first_layout(word, expected) {
                    winner = Some((index, parity, layout.protected, intensity));
                    break;
                }
                if let Some(parsed) = parsed
                    && buffer.starts_with(&MARKER)
                {
                    fallback.get_or_insert((index, parsed.parity, parsed.protected, intensity));
                }
            }
            if let Some(found) = winner.or(fallback) {
                break found;
            }
            // Complete openings that do not match eliminate their candidate.
            alive.retain(|(_, _, _, buffer)| buffer.len() < OPENING_BYTES);
            ensure!(!alive.is_empty(), NOT_STEALTH);
            pipe.read_exact(&mut image)
                .map_err(|error| anyhow::anyhow!("no complete frame from FFmpeg: {error}"))?;
            raster.scan(&image[..luma], width, height);
            for (geometry, at, gain, buffer) in &mut alive {
                demodulate(
                    *geometry,
                    *at,
                    &raster,
                    *gain,
                    push_frame(buffer, geometry.frame_bytes()),
                );
            }
            read += 1;
        };
        let (mut geometry, offset, gain, buffer) = alive.swap_remove(index);
        geometry.intensity = intensity;
        let stream_len = HEADER_BYTES as u64 + protected - ECC_SIZE as u64;
        let mut reader = Self {
            pipe,
            image,
            geometry,
            offset,
            gain,
            history: VecDeque::new(),
            stream_len,
            buffer,
            pos: HEADER_BYTES,
            parity,
            protected,
            strict: false,
            read,
            bytes: 0,
            progress: Progress::new("Decode", stream_len.div_ceil(geometry.frame_bytes() as u64)),
        };
        // The payload behind the header was read with the probe's estimate;
        // read this frame again now that the geometry is known.
        reader.demodulate_frame();
        Ok(reader)
    }

    /// Demodulates the current image into the last frame of the buffer.
    fn demodulate_frame(&mut self) {
        let geometry = self.geometry;
        let frame_bytes = geometry.frame_bytes();
        let luma = &self.image[..geometry.width * geometry.height];
        let differences = plane_differences(geometry, self.offset, luma);
        let before = (self.read - 1) * frame_bytes as u64;
        let used = self
            .stream_len
            .saturating_sub(before)
            .min(frame_bytes as u64) as usize;
        let data = &differences[..used * 8 / geometry.symbol_bits];
        // A nearly empty final frame keeps its predecessor's gain.
        self.gain = fit_gain(geometry, data).unwrap_or(self.gain);
        let start = self.buffer.len() - frame_bytes;
        decide(geometry, &differences, self.gain, &mut self.buffer[start..]);
        self.history.push_back((self.gain, differences));
        if self.history.len() > ecc::BATCH_BYTES.div_ceil(frame_bytes) + 1 {
            self.history.pop_front();
        }
    }

    pub(crate) fn parity(&self) -> usize {
        self.parity
    }

    pub(crate) fn protected(&self) -> u64 {
        self.protected
    }

    fn next_frame(&mut self) -> std::io::Result<()> {
        let frame_bytes = self.geometry.frame_bytes();
        self.buffer.resize(frame_bytes, 0);
        self.pipe.read_exact(&mut self.image)?;
        self.pos = 0;
        self.read += 1;
        self.demodulate_frame();
        self.bytes += frame_bytes as u64;
        self.progress.update(self.read, self.bytes)?;
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        let mut extra = [0; 1];
        ensure!(
            self.pipe.read(&mut extra)? == 0,
            "unexpected extra video frames"
        );
        Ok(())
    }
}

/// Grows `buffer` by one frame and returns the fresh tail for demodulation.
fn push_frame(buffer: &mut Vec<u8>, frame_bytes: usize) -> &mut [u8] {
    let start = buffer.len();
    buffer.resize(start + frame_bytes, 0);
    &mut buffer[start..]
}

/// Estimates the layer intensity from the anchor checkerboard: the even
/// anchor blocks sit at `ANCHOR_MID + intensity` luma, the odd ones at
/// `ANCHOR_MID - intensity`, and averaging hundreds of pixels swamps the
/// compression noise. `raster` must have scanned the same plane.
fn measured_intensity(raster: &Raster, geometry: Geometry, (dx, dy): (usize, usize)) -> i16 {
    let block = geometry.block;
    let area = block * block;
    let mut even = 0i64;
    let mut odd = 0i64;
    for row in 0..geometry.rows {
        for col in 0..geometry.columns {
            if !geometry.carries_anchor(col, row) {
                continue;
            }
            let sum =
                i64::try_from(raster.sum(col * block + dx, row * block + dy, block)).unwrap_or(0);
            if (col + row).is_multiple_of(2) {
                even += sum;
            } else {
                odd += sum;
            }
        }
    }
    let pixels = (geometry.anchor_count() * area) as i64;
    // Even and odd anchor blocks are equally numerous; their pixel sum
    // difference is `pixels * intensity`.
    let estimate = ((even - odd + pixels / 2) / pixels)
        .clamp(i64::from(MIN_INTENSITY), i64::from(MAX_INTENSITY));
    estimate as i16
}

/// Second readings of a codeword that try another gain; the ones after them
/// try other values for uncertain bytes.
const GAIN_ATTEMPTS: usize = 40;
const CHASE_ATTEMPTS: usize = 2000;
/// How many of a codeword's least certain bytes those later readings vary.
const CHASE_BYTES: usize = 24;

/// Outwards from the typical 2.5% loss: 0.975, 0.97, 0.98, 0.965, 0.985, ...
/// but never above 1.05, which no encoder produces.
fn attempt_gain(attempt: usize) -> f32 {
    let distance = attempt.div_ceil(2) as f32 * 0.005;
    if attempt.is_multiple_of(2) {
        (0.975 + distance).min(1.05)
    } else {
        0.975 - distance
    }
}

/// The most likely value of one byte, the runner-up, and how close the two
/// are (0 = a coin toss, 0.5 = certain).
fn decide_with_runner_up(geometry: Geometry, pairs: &[i32], gain: f32) -> (u8, u8, f32) {
    let bits = geometry.symbol_bits;
    let top = (1i32 << bits) - 1;
    let scale = 0.5 / (decision_step(geometry) * gain);
    let middle = (top + 1) as f32 / 2.0;
    let mut best = 0;
    decide(geometry, pairs, gain, std::slice::from_mut(&mut best));
    let (mut second, mut margin) = (best, 0.5);
    for (index, &difference) in pairs.iter().enumerate() {
        let position = difference as f32 * scale + middle;
        let boundary = position.round();
        let other = if position < boundary {
            boundary as i32
        } else {
            boundary as i32 - 1
        };
        let distance = (position - boundary).abs();
        // Nothing lies beyond the outermost levels.
        if (0..=top).contains(&other)
            && boundary > 0.0
            && boundary <= top as f32
            && distance < margin
        {
            let shift = 8 - bits * (index + 1);
            second = best & !((top as u8) << shift) | (other as u8) << shift;
            margin = distance;
        }
    }
    (best, second, margin)
}

impl<R: Read> ecc::Reread for Reader<R> {
    fn reread(&self, behind: usize, attempt: usize, out: &mut [u8]) -> bool {
        let geometry = self.geometry;
        if self.strict || geometry.symbol_bits == 1 || attempt >= GAIN_ATTEMPTS + CHASE_ATTEMPTS {
            return false;
        }
        let frame_bytes = geometry.frame_bytes();
        let pairs_per_byte = 8 / geometry.symbol_bits;
        // Unread bytes of the newest frame also lie before the history's end.
        let end = self.history.len() * frame_bytes;
        let Some(start) = end.checked_sub(behind + self.buffer.len() - self.pos) else {
            return false;
        };
        let source = |at: usize| {
            let first = at % frame_bytes * pairs_per_byte;
            let (gain, differences) = &self.history[at / frame_bytes];
            (*gain, &differences[first..first + pairs_per_byte])
        };
        if attempt < GAIN_ATTEMPTS {
            let gain = attempt_gain(attempt);
            for (at, byte) in (start..).zip(out) {
                decide(geometry, source(at).1, gain, std::slice::from_mut(byte));
            }
            return true;
        }
        // Chase decoding: most errors sit right next to a decision boundary,
        // so vary the least certain bytes until enough of them are right.
        let mut uncertain = Vec::with_capacity(out.len());
        for (index, byte) in out.iter_mut().enumerate() {
            let (gain, pairs) = source(start + index);
            let (best, second, margin) = decide_with_runner_up(geometry, pairs, gain);
            *byte = best;
            uncertain.push((margin, index, second));
        }
        uncertain.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        // A multiplicative hash turns the attempt number into a choice.
        let choice = (attempt as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32;
        for (bit, &(_, index, second)) in uncertain.iter().take(CHASE_BYTES).enumerate() {
            if choice >> bit & 1 == 1 {
                out[index] = second;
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
    use super::{
        Geometry, Raster, decide, decide_with_runner_up, demodulate, find_alignment, fit_gain,
        modulate, modulate_at, modulate_parallel, plane_differences, raster_differences, safe_crf,
    };

    const WIDTH: usize = 240;
    const HEIGHT: usize = 144;

    fn background_for(width: usize, height: usize) -> Vec<u8> {
        (0..width * height * 3 / 2)
            .map(|i| (30 + (i * 37 + i / width * 11) % 221) as u8)
            .collect()
    }

    fn background() -> Vec<u8> {
        background_for(WIDTH, HEIGHT)
    }

    #[test]
    fn geometry_matches_the_documented_capacities() {
        let full = Geometry::new(1920, 1080, super::BLOCK).unwrap();
        assert_eq!(full.frame_bytes(), 15893);
        let small = Geometry::new(WIDTH, HEIGHT, super::BLOCK).unwrap();
        assert_eq!(small.frame_bytes(), 232);
        // Block 6 keeps the older sturdier cell size (0.44x the payload).
        assert_eq!(Geometry::new(WIDTH, HEIGHT, 6).unwrap().frame_bytes(), 95);
        // Block 2 packs (4/2)^2 = 4x as many bit pairs into the same frame;
        // integer rounding gives 2.4x at this resolution.
        let dense = Geometry::new(WIDTH, HEIGHT, 2).unwrap();
        assert_eq!(dense.frame_bytes(), 1003);
        assert!(
            dense.frame_bytes() * 4 > small.frame_bytes() * 9,
            "block 2 must carry at least the documented 4x density"
        );
        // The legacy layer carries exactly half the bits per frame.
        assert_eq!(
            Geometry::legacy(WIDTH, HEIGHT, super::BLOCK)
                .unwrap()
                .frame_bytes(),
            small.frame_bytes() / 2
        );
        // Dense doubles the bits per frame (four per pair) over the same
        // block grid; truncation to whole bytes cannot lose more than one.
        let dense = Geometry::dense(WIDTH, HEIGHT, super::BLOCK).unwrap();
        assert_eq!(dense.frame_bytes(), 464);
        assert!(
            dense.frame_bytes() >= small.frame_bytes() * 2 - 1,
            "dense must double the payload per frame"
        );
        // The intensity only spreads the same levels wider or narrower.
        assert_eq!(
            Geometry::build(WIDTH, HEIGHT, super::BLOCK, 2, 50)
                .unwrap()
                .frame_bytes(),
            small.frame_bytes()
        );
        assert!(
            Geometry::build(WIDTH, HEIGHT, super::BLOCK, 2, 4).is_err(),
            "the intensity range must be bounded"
        );
        assert!(Geometry::new(24, 12, super::BLOCK).is_err());
    }

    #[test]
    fn modulation_round_trips_through_clamping() {
        // The default and sturdier blocks, the dense sixteen-level layer and
        // both intensity extremes must all round trip.
        for block in [super::BLOCK, 6] {
            round_trip(block);
            round_trip_with(Geometry::build(WIDTH, HEIGHT, block, 4, super::INTENSITY).unwrap());
            round_trip_with(Geometry::build(WIDTH, HEIGHT, block, 2, 50).unwrap());
            round_trip_with(Geometry::build(WIDTH, HEIGHT, block, 2, 5).unwrap());
        }
    }

    fn round_trip(block: usize) {
        let geometry = Geometry::new(WIDTH, HEIGHT, block).unwrap();
        round_trip_with(geometry);
    }

    #[test]
    fn legacy_layer_still_round_trips_one_bit_per_pair() {
        // Videos encoded before the density increase still restore: the
        // decoder probes the one-bit-per-pair layer beside the current one.
        for block in [super::BLOCK, 6] {
            round_trip_with(Geometry::legacy(WIDTH, HEIGHT, block).unwrap());
        }
    }

    fn round_trip_with(geometry: Geometry) {
        let bits: Vec<u8> = (0..geometry.frame_bytes())
            .map(|byte| (byte % 7) as u8)
            .collect();
        let mut image = background();
        modulate(&mut image, geometry, &bits);
        let mut raster = Raster::default();
        let alignment = find_alignment(&image[..WIDTH * HEIGHT], geometry, &mut raster);
        assert_eq!(alignment, Some((0, 0)));
        raster.scan(&image[..WIDTH * HEIGHT], WIDTH, HEIGHT);
        let mut out = vec![0; geometry.frame_bytes()];
        demodulate(geometry, alignment.unwrap(), &raster, 1.0, &mut out);
        for index in 0..geometry.frame_bytes() * 8 {
            let bit = bits[index / 8] >> (7 - index % 8) & 1 == 1;
            assert_eq!(
                out[index / 8] >> (7 - index % 8) & 1 == 1,
                bit,
                "bit {index} (pair {}, digit {}) of block {}",
                index / geometry.symbol_bits,
                index % geometry.symbol_bits,
                geometry.block
            );
        }
        for &value in &image[..WIDTH * HEIGHT] {
            assert!(
                (30..=225).contains(&value),
                "luma {value} escaped the safe range"
            );
        }
    }

    #[test]
    fn alignment_rejects_a_plain_background() {
        let geometry = Geometry::new(WIDTH, HEIGHT, super::BLOCK).unwrap();
        let mut raster = Raster::default();
        assert_eq!(
            find_alignment(&background()[..WIDTH * HEIGHT], geometry, &mut raster),
            None
        );
    }

    #[test]
    fn direct_demodulation_matches_the_integral_image() {
        // Arbitrary pixels, every depth and grid shift: also blocks that a
        // shift pushes past the right and bottom frame borders.
        let (width, height) = (WIDTH * 2, HEIGHT * 2);
        let luma: Vec<u8> = (0..width * height)
            .map(|i| (i * 7919 + i / 13 * 31) as u8)
            .collect();
        let mut raster = Raster::default();
        raster.scan(&luma, width, height);
        for block in [2, 4, 6, 8, 12] {
            for symbol_bits in [1, 2, 4] {
                let geometry = Geometry::build(width, height, block, symbol_bits, 25).unwrap();
                for offset in [(0, 0), (1, 0), (0, 1), (block - 1, block - 1)] {
                    assert_eq!(
                        plane_differences(geometry, offset, &luma),
                        raster_differences(geometry, offset, &raster),
                        "block {block}, {symbol_bits} bits"
                    );
                }
            }
        }
    }

    #[test]
    fn shrunken_layers_restore_with_the_fitted_gain() {
        // Emulates the video encoder's quantisation: a dense layer that lost
        // amplitude, plus noise well inside half a level spacing.
        let geometry = Geometry::build(WIDTH * 2, HEIGHT * 2, 4, 4, 40).unwrap();
        let step = super::level_step(16, 4, 40) as f32;
        let mut seed = 0x9e37_79b9u32;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let data: Vec<u8> = (0..geometry.frame_bytes())
            .map(|_| random() as u8)
            .collect();
        for shrink in [0.8, 0.9, 0.95, 1.0] {
            let differences: Vec<i32> = data
                .iter()
                .flat_map(|byte| [byte >> 4, byte & 15])
                .map(|symbol| {
                    let noise = (random() % 101) as f32 / 100.0 - 0.5;
                    ((f32::from(symbol) * 2.0 - 15.0 + noise) * step * shrink) as i32
                })
                .collect();
            let gain = fit_gain(geometry, &differences).unwrap();
            assert!((gain - shrink).abs() < 0.021, "{gain} for {shrink}");
            let mut out = vec![0; data.len()];
            decide(geometry, &differences, gain, &mut out);
            assert_eq!(out, data, "shrink {shrink}");
        }
        assert_eq!(fit_gain(geometry, &[0; 10]), None);
    }

    #[test]
    fn the_safe_crf_follows_the_measured_boundaries() {
        let safe_crf = |bits, intensity, parity, intra| {
            let geometry = Geometry::build(WIDTH, HEIGHT, 4, bits, intensity).unwrap();
            safe_crf(&geometry, parity, intra)
        };
        assert_eq!(safe_crf(4, 25, 64, false), 12);
        assert_eq!(safe_crf(4, 40, 64, false), 15);
        assert_eq!(safe_crf(4, 50, 64, false), 16);
        assert!(
            safe_crf(2, 25, 64, false) >= 18,
            "the default layer keeps CRF 18"
        );
        assert_eq!(safe_crf(2, 5, 64, false), 10);
        assert!(safe_crf(4, 40, 32, false) < safe_crf(4, 40, 64, false));
        assert_eq!(safe_crf(4, 40, 64, true), 12);
        assert_eq!(safe_crf(4, 40, 96, false), safe_crf(4, 40, 64, false));
        let small = Geometry::build(WIDTH, HEIGHT, 2, 4, 25).unwrap();
        assert_eq!(super::safe_crf(&small, 64, false), 7);
    }

    #[test]
    fn uncertain_bytes_offer_the_neighbouring_level() {
        let geometry = Geometry::build(WIDTH, HEIGHT, 4, 4, 40).unwrap();
        let step = super::level_step(16, 4, 40) as i32;
        // Level 9 is certain; the second pair sits just below the 4|5 edge.
        let pairs = [(2 * 9 - 15) * step, (2 * 5 - 16) * step - 4];
        let (best, second, margin) = decide_with_runner_up(geometry, &pairs, 1.0);
        assert_eq!((best, second), (0x94, 0x95));
        assert!(margin < 0.05);
        // The outermost levels have no neighbour on the far side.
        let (best, second, _) = decide_with_runner_up(geometry, &[-20 * step, 20 * step], 1.0);
        assert_eq!((best, second), (0x0f, 0x0f));
    }

    #[test]
    fn parallel_modulation_matches_the_serial_loop() {
        // Forced on machines with few cores: the CI runners never reach the
        // available_parallelism() >= 6 gate, so exercise the pool split
        // directly and require bitwise-identical output.
        let geometry = Geometry::new(WIDTH * 8, HEIGHT * 8, 4).unwrap();
        let bits: Vec<u8> = (0..geometry.frame_bytes())
            .map(|byte| (byte % 13) as u8)
            .collect();
        let mut serial = background_for(geometry.width, geometry.height);
        modulate_at(&mut serial, geometry, 0, 0, &bits);
        let mut parallel = background_for(geometry.width, geometry.height);
        modulate_parallel(&mut parallel, geometry, &bits);
        assert_eq!(serial, parallel);
    }
}
