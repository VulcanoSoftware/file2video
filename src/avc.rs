//! Writes H.264 video streams without a video encoder.
//!
//! Only what this program needs: the headers, pictures whose blocks contain a
//! few waves of one strength over grey, and pictures that repeat the previous
//! one. An ordinary encoder does not know that every picture consists of the
//! same waves over grey, and needs about four times as many bits.

use anyhow::{Context, Result, ensure};
use memchr::memmem;
use std::io::Write;

/// Pixels along the side of a macroblock.
pub const SIDE: usize = 16;

/// Writes numbers of a few bits, as H.264 headers have them.
#[derive(Default)]
pub struct Bits {
    pub bytes: Vec<u8>,
    used: usize,
}

impl Bits {
    pub fn put(mut self, value: u32, count: u32) -> Self {
        for shift in (0..count).rev() {
            self.push(value >> shift & 1 == 1);
        }
        self
    }

    pub fn push(&mut self, bit: bool) {
        if self.used.is_multiple_of(8) {
            self.bytes.push(0);
        }
        if let Some(last) = self.bytes.last_mut() {
            *last |= u8::from(bit) << (7 - self.used % 8);
        }
        self.used += 1;
    }

    /// An Exp-Golomb code: small numbers take few bits.
    pub fn golomb(self, value: u32) -> Self {
        let length = (value + 1).ilog2();
        self.put(0, length).put(value + 1, length + 1)
    }

    /// The end of a header.
    pub fn finish(self) -> Vec<u8> {
        self.put(1, 1).bytes
    }
}

/// The lowest H.264 level that allows this video, times ten.
fn level(width: usize, height: usize, fps: u8, kilobits: usize) -> u32 {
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
    let blocks = width.div_ceil(SIDE) * height.div_ceil(SIDE);
    let rate = blocks * usize::from(fps);
    LEVELS
        .into_iter()
        .find(|level| rate <= level.1 && blocks <= level.2 && kilobits <= level.3)
        .map_or(62, |level| level.0)
}

/// Copies `data`, and breaks up what looks like the start of a new unit.
/// `zeros` counts the zeros at the end of what was written before.
pub fn escape(data: &[u8], zeros: &mut usize, out: &mut Vec<u8>) {
    let mut from = 0;
    let mut at = 0;
    while at < data.len() {
        if *zeros == 0 {
            // Two zeros are rare, so look for the next ones first.
            match memmem::find(&data[at..], &[0, 0]) {
                Some(next) => at += next + 2,
                None => {
                    *zeros = usize::from(data.ends_with(&[0]));
                    break;
                }
            }
            *zeros = 2;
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

/// Undoes `escape`.
pub fn unescape(data: &[u8], out: &mut Vec<u8>) {
    let mut from = 0;
    // The search goes on behind a match, so the byte after it never counts.
    for at in memmem::find_iter(data, &[0, 0, 3]) {
        out.extend_from_slice(&data[from..at + 2]);
        from = at + 3;
    }
    out.extend_from_slice(&data[from..]);
}

/// The headers that a player reads before the first frame.
pub struct Headers {
    pub sequence: Vec<u8>,
    pub picture: Vec<u8>,
}

/// The kinds of stream that this module makes.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Every frame stands on its own and contains its pixels as they are.
    Raw,
    /// Waves over grey, and repeated pictures.
    Waves,
}

impl Headers {
    pub fn new(kind: Kind, width: usize, height: usize, fps: u8, kilobits: usize) -> Self {
        let waves = kind == Kind::Waves;
        let (columns, rows) = (width.div_ceil(SIDE), height.div_ceil(SIDE));
        let mut bits = Bits::default();
        // Constrained Baseline, which every player has, or High.
        bits = if waves {
            bits.put(100, 8).put(0, 8)
        } else {
            bits.put(66, 8).put(0xc0, 8)
        };
        bits = bits.put(level(width, height, fps, kilobits), 8).golomb(0);
        if waves {
            // 4:2:0 with 8 bits per pixel and no quality tables.
            bits = bits.golomb(1).golomb(0).golomb(0).put(0, 2);
        }
        bits = bits
            .golomb(if waves { NUMBER_BITS - 4 } else { 0 })
            .golomb(2) // frames are shown in the order of the file
            .golomb(if waves { 2 } else { 1 }) // frames to remember
            .put(0, 1)
            .golomb(columns as u32 - 1)
            .golomb(rows as u32 - 1)
            .put(0b11, 2);
        let (right, below) = (columns * SIDE - width, rows * SIDE - height);
        bits = if right + below > 0 {
            bits.put(1, 1)
                .golomb(0)
                .golomb(right as u32 / 2)
                .golomb(0)
                .golomb(below as u32 / 2)
        } else {
            bits.put(0, 1)
        };
        let sequence = bits
            // The frame rate, which is counted in half frames.
            .put(0b10_0001, 6)
            .put(1, 32)
            .put(2 * u32::from(fps), 32)
            .put(0b1000, 4)
            // Frames can be shown as soon as they are read.
            .put(0b11, 2)
            .golomb(0)
            .golomb(0)
            .golomb(if waves { 16 } else { 0 })
            .golomb(if waves { 16 } else { 0 })
            .golomb(0)
            .golomb(if waves { 2 } else { 1 })
            .finish();
        let mut picture = Bits::default()
            .golomb(0)
            .golomb(0)
            .put(if waves { 0b10 } else { 0 }, 2) // arithmetic coding
            .golomb(0)
            .golomb(0)
            .golomb(0)
            .put(0, 3)
            .golomb(0)
            .golomb(0)
            .golomb(0)
            .put(0b100, 3); // frames say whether to smooth the edges of blocks
        if waves {
            // 8x8 transform
            picture = picture.put(0b10, 2).golomb(0);
        }
        Self {
            sequence: unit(0x67, &sequence),
            picture: unit(0x68, &picture.finish()),
        }
    }
}

/// A piece of the stream with its type in front.
fn unit(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    escape(data, &mut 0, &mut out);
    out
}

/// The width of the unlikely part, for every state and range.
const UNLIKELY: [[u16; 4]; 64] = [
    [128, 176, 208, 240],
    [128, 167, 197, 227],
    [128, 158, 187, 216],
    [123, 150, 178, 205],
    [116, 142, 169, 195],
    [111, 135, 160, 185],
    [105, 128, 152, 175],
    [100, 122, 144, 166],
    [95, 116, 137, 158],
    [90, 110, 130, 150],
    [85, 104, 123, 142],
    [81, 99, 117, 135],
    [77, 94, 111, 128],
    [73, 89, 105, 122],
    [69, 85, 100, 116],
    [66, 80, 95, 110],
    [62, 76, 90, 104],
    [59, 72, 86, 99],
    [56, 69, 81, 94],
    [53, 65, 77, 89],
    [51, 62, 73, 85],
    [48, 59, 69, 80],
    [46, 56, 66, 76],
    [43, 53, 63, 72],
    [41, 50, 59, 69],
    [39, 48, 56, 65],
    [37, 45, 54, 62],
    [35, 43, 51, 59],
    [33, 41, 48, 56],
    [32, 39, 46, 53],
    [30, 37, 43, 50],
    [29, 35, 41, 48],
    [27, 33, 39, 45],
    [26, 31, 37, 43],
    [24, 30, 35, 41],
    [23, 28, 33, 39],
    [22, 27, 32, 37],
    [21, 26, 30, 35],
    [20, 24, 29, 33],
    [19, 23, 27, 31],
    [18, 22, 26, 30],
    [17, 21, 25, 28],
    [16, 20, 23, 27],
    [15, 19, 22, 25],
    [14, 18, 21, 24],
    [14, 17, 20, 23],
    [13, 16, 19, 22],
    [12, 15, 18, 21],
    [12, 14, 17, 20],
    [11, 14, 16, 19],
    [11, 13, 15, 18],
    [10, 12, 15, 17],
    [10, 12, 14, 16],
    [9, 11, 13, 15],
    [9, 11, 12, 14],
    [8, 10, 12, 14],
    [8, 9, 11, 13],
    [7, 9, 11, 12],
    [7, 9, 10, 12],
    [7, 8, 10, 11],
    [6, 8, 9, 11],
    [6, 7, 9, 10],
    [6, 7, 8, 9],
    [2, 2, 2, 2],
];

/// The state after the unlikely value.
const AFTER_UNLIKELY: [u8; 64] = [
    0, 0, 1, 2, 2, 4, 4, 5, 6, 7, 8, 9, 9, 11, 11, 12, 13, 13, 15, 15, 16, 16, 18, 18, 19, 19, 21,
    21, 22, 22, 23, 24, 24, 25, 26, 26, 27, 27, 28, 29, 29, 30, 30, 30, 31, 32, 32, 33, 33, 33, 34,
    34, 35, 35, 35, 36, 36, 36, 37, 37, 37, 38, 38, 63,
];

/// Bits of the frame numbers.
pub const NUMBER_BITS: u32 = 8;

/// The estimate of one yes-or-no question in the stream.
#[derive(Clone, Copy, Default)]
struct Model {
    state: u8,
    likely: bool,
}

/// The arithmetic coder of H.264.
struct Coder {
    low: u32,
    range: u32,
    outstanding: u32,
    first: bool,
    bits: Bits,
    models: [Model; MODELS],
}

/// How the start of a model follows from the quality: a slope and an offset.
type Start = (i8, i8);

/// The models that are used, as (number in the standard, start values for
/// pictures on their own, start values for other pictures).
const STARTS: [(usize, &[Start], &[Start]); 11] = [
    (
        3,
        &[
            (20, -15),
            (2, 54),
            (3, 74),
            (-28, 127),
            (-23, 104),
            (-6, 53),
            (-1, 54),
            (7, 51),
        ],
        &[],
    ),
    (
        11,
        &[],
        &[(23, 33), (23, 2), (21, 0), (1, 9), (0, 49), (-37, 118)],
    ),
    (40, &[], &[(-3, 69)]),
    (47, &[], &[(0, 58)]),
    (60, &[(0, 41)], &[(0, 41)]),
    (64, &[(-9, 83)], &[]),
    (
        73,
        &[],
        &[(-27, 126), (-28, 98), (-25, 101), (-23, 67), (-28, 82)],
    ),
    (85, &[(-17, 123), (-12, 115), (-16, 122), (-11, 115)], &[]),
    (399, &[], &[(12, 40), (11, 51), (14, 59)]),
    (
        402,
        &[],
        &[(-4, 79), (-7, 71), (-5, 69), (-9, 70), (-8, 66), (-10, 68)],
    ),
    (417, &[], &[(9, -2), (26, -9)]),
];
/// Models for the strength of a wave, which follow the others.
const STRENGTHS: (usize, [Start; 5]) = (426, [(-6, 66), (-7, 35), (-7, 42), (-8, 45), (-5, 48)]);
const MODELS: usize = 431;

impl Coder {
    fn new(bits: Bits, alone: bool, quality: u8) -> Self {
        let mut models = [Model::default(); MODELS];
        let mut start = |from: usize, values: &[Start]| {
            for (model, &(slope, offset)) in models[from..].iter_mut().zip(values) {
                let value = ((i32::from(slope) * i32::from(quality)) >> 4) + i32::from(offset);
                let value = value.clamp(1, 126) as u8;
                *model = Model {
                    state: if value < 64 { 63 - value } else { value - 64 },
                    likely: value >= 64,
                };
            }
        };
        for (from, own, other) in STARTS {
            start(from, if alone { own } else { other });
        }
        start(STRENGTHS.0, &STRENGTHS.1);
        // The coder starts at a whole byte.
        let padding = bits.used.next_multiple_of(8) - bits.used;
        Self {
            low: 0,
            range: 510,
            outstanding: 0,
            first: true,
            bits: bits.put((1 << padding) - 1, padding as u32),
            models,
        }
    }

    fn put(&mut self, bit: bool) {
        if self.first {
            self.first = false;
        } else {
            self.bits.push(bit);
        }
        for _ in 0..std::mem::take(&mut self.outstanding) {
            self.bits.push(!bit);
        }
    }

    fn settle(&mut self) {
        while self.range < 256 {
            if self.low < 256 {
                self.put(false);
            } else if self.low >= 512 {
                self.low -= 512;
                self.put(true);
            } else {
                self.low -= 256;
                self.outstanding += 1;
            }
            self.range <<= 1;
            self.low <<= 1;
        }
    }

    fn code(&mut self, model: usize, bit: bool) {
        let model = &mut self.models[model];
        let unlikely =
            u32::from(UNLIKELY[usize::from(model.state)][(self.range >> 6 & 3) as usize]);
        self.range -= unlikely;
        if bit == model.likely {
            model.state = (model.state + 1).min(62);
        } else {
            self.low += self.range;
            self.range = unlikely;
            if model.state == 0 {
                model.likely = !model.likely;
            }
            model.state = AFTER_UNLIKELY[usize::from(model.state)];
        }
        self.settle();
    }

    /// A bit without any expectation.
    fn code_even(&mut self, bit: bool) {
        self.low <<= 1;
        if bit {
            self.low += self.range;
        }
        if self.low >= 1024 {
            self.low -= 1024;
            self.put(true);
        } else if self.low < 512 {
            self.put(false);
        } else {
            self.low -= 512;
            self.outstanding += 1;
        }
    }

    /// Says after every macroblock whether it was the last one.
    fn code_end(&mut self, last: bool) {
        self.range -= 2;
        if last {
            self.low += self.range;
            self.range = 2;
        }
        self.settle();
    }

    fn finish(mut self) -> Vec<u8> {
        self.put(self.low >> 9 & 1 == 1);
        self.bits.put(self.low >> 7 & 3 | 1, 2).bytes
    }
}

/// Reads numbers of a few bits.
struct Fields {
    data: Vec<u8>,
    at: usize,
}

impl Fields {
    fn new(unit: &[u8]) -> Self {
        let mut data = Vec::new();
        unescape(&unit[1..], &mut data);
        Self { data, at: 0 }
    }

    fn bit(&mut self) -> Option<bool> {
        let byte = self.data.get(self.at / 8)?;
        let bit = byte >> (7 - self.at % 8) & 1 == 1;
        self.at += 1;
        Some(bit)
    }

    fn golomb(&mut self) -> Option<u32> {
        let mut length = 0;
        while !self.bit()? {
            length += 1;
        }
        (0..length)
            .try_fold(1u32, |value, _| {
                Some(value.checked_mul(2)? | u32::from(self.bit()?))
            })
            .map(|value| value - 1)
    }
}

/// Repeats every frame of an x264 stream, which x264 itself would need far
/// more time for. The stream must have one slice per frame, no B-frames and one
/// reference frame.
pub struct Repeater<W> {
    out: W,
    width: usize,
    height: usize,
    /// How often every frame is shown.
    times: u32,
    number_bits: u32,
    /// The number of the next frame.
    number: u32,
    /// Repeated frames by their number, which is all that differs.
    known: Vec<Option<Vec<u8>>>,
    /// Bytes of a unit that is not complete yet.
    waiting: Vec<u8>,
    /// What comes before the next frame.
    before: Vec<u8>,
    /// How many frames were written.
    written: u64,
}

impl<W: Write> Repeater<W> {
    pub fn new(out: W, width: usize, height: usize, times: u32) -> Self {
        Self {
            out,
            width,
            height,
            times,
            number_bits: 0,
            number: 0,
            known: Vec::new(),
            waiting: Vec::new(),
            before: Vec::new(),
            written: 0,
        }
    }

    fn keep(&mut self, unit: &[u8]) {
        self.before.extend_from_slice(&[0, 0, 0, 1]);
        self.before.extend_from_slice(unit);
    }

    /// Writes a frame as IVF: its size, its time and what it is.
    fn emit(&mut self, unit: &[u8]) -> Result<()> {
        self.keep(unit);
        let size = u32::try_from(self.before.len())?;
        self.out.write_all(&size.to_le_bytes())?;
        self.out.write_all(&self.written.to_le_bytes())?;
        self.out.write_all(&self.before)?;
        self.before.clear();
        self.written += 1;
        Ok(())
    }

    /// Takes the next part of the stream.
    pub fn push(&mut self, data: &[u8]) -> Result<()> {
        // The start of a unit may be split over two parts.
        let mut from = self.waiting.len().saturating_sub(3);
        self.waiting.extend_from_slice(data);
        while let Some(at) = memmem::find(&self.waiting[from..], &[0, 0, 1]) {
            let rest = self.waiting.split_off(from + at + 3);
            self.waiting.truncate(from + at);
            let unit = std::mem::replace(&mut self.waiting, rest);
            self.unit(unit)?;
            from = 0;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        let unit = std::mem::take(&mut self.waiting);
        self.unit(unit)?;
        self.out.flush()?;
        Ok(())
    }

    fn unit(&mut self, mut unit: Vec<u8>) -> Result<()> {
        // Zeros at the end belong to the start of the next unit.
        while unit.last() == Some(&0) {
            unit.pop();
        }
        let Some(&kind) = unit.first() else {
            return Ok(());
        };
        match kind & 31 {
            1 | 5 => {}
            7 => {
                self.number_bits = number_bits(&unit).context("unknown kind of x264 stream")?;
                self.known = vec![None; 1 << self.number_bits];
                self.keep(&unit);
                return Ok(());
            }
            _ => {
                self.keep(&unit);
                return Ok(());
            }
        }
        ensure!(kind >> 5 != 0, "x264 made a frame that cannot be repeated");
        if kind & 31 == 5 {
            self.number = 0;
        }
        let unit = self
            .renumber(&unit)
            .context("x264 made a frame that cannot be repeated")?;
        self.emit(&unit)?;
        self.number += 1;
        for _ in 1..self.times {
            let number = self.number % (1 << self.number_bits);
            let (width, height, bits) = (self.width, self.height, self.number_bits);
            let frame = self.known[number as usize]
                .take()
                .unwrap_or_else(|| repeat(width, height, number, bits));
            self.emit(&frame)?;
            self.known[number as usize] = Some(frame);
            self.number += 1;
        }
        Ok(())
    }

    /// Changes the number of a frame.
    fn renumber(&self, unit: &[u8]) -> Option<Vec<u8>> {
        let mut fields = Fields::new(unit);
        (fields.golomb()? == 0).then_some(())?;
        fields.golomb()?;
        fields.golomb()?;
        for shift in (0..self.number_bits).rev() {
            let mask = 0x80 >> (fields.at % 8);
            let byte = fields.data.get_mut(fields.at / 8)?;
            let bit = self.number >> shift & 1 == 1;
            *byte = *byte & !mask | if bit { mask } else { 0 };
            fields.at += 1;
        }
        let mut out = Vec::with_capacity(unit.len() + 8);
        out.push(unit[0]);
        escape(&fields.data, &mut 0, &mut out);
        Some(out)
    }
}

/// How many bits the frame numbers have, for a stream that shows frames in the
/// order of the file.
fn number_bits(sequence: &[u8]) -> Option<u32> {
    let mut fields = Fields::new(sequence);
    let profile = *fields.data.first()?;
    fields.at = 24;
    fields.golomb()?;
    if profile >= 100 {
        // Only 4:2:0 with 8 bits per pixel and without quality tables.
        let plain = fields.golomb()? == 1 && fields.golomb()? == 0 && fields.golomb()? == 0;
        (plain && !fields.bit()? && !fields.bit()?).then_some(())?;
    }
    let bits = fields.golomb()? + 4;
    (bits <= 16 && fields.golomb()? == 2).then_some(bits)
}

/// The start of a frame that builds on another one. Its number counts from the
/// last key frame.
fn follow(number: u32, number_bits: u32, grey: bool, quality_change: i32) -> Bits {
    let mut bits = Bits::default()
        .golomb(0)
        .golomb(5)
        .golomb(0)
        .put(number % (1 << number_bits), number_bits)
        // One frame to build on.
        .put(1, 1)
        .golomb(0);
    bits = if grey {
        // The grey frame first, which is remembered for a long time.
        bits.put(1, 1).golomb(2).golomb(0).golomb(3)
    } else {
        bits.put(0, 1)
    };
    let change = 2 * quality_change.unsigned_abs() - u32::from(quality_change > 0);
    bits.put(0, 1).golomb(0).golomb(change).golomb(1)
}

/// A grey key frame. Neighbouring key frames need another `id`.
pub fn grey(width: usize, height: usize, id: u32) -> Vec<u8> {
    let bits = Bits::default()
        .golomb(0)
        .golomb(7)
        .golomb(0)
        .put(0, NUMBER_BITS)
        .golomb(id & 1)
        .put(0b01, 2) // remember it for a long time
        .golomb(0)
        .golomb(1);
    let mut coder = Coder::new(bits, true, BASE_QUALITY);
    let (columns, rows) = (width.div_ceil(SIDE), height.div_ceil(SIDE));
    for row in 0..rows {
        for column in 0..columns {
            let (left, above) = (column > 0, row > 0);
            // Predicted from the neighbours, or grey without them.
            coder.code(3 + usize::from(left) + usize::from(above), true);
            coder.code_end(false);
            for (model, bit) in [(6, false), (7, false), (9, true), (10, false)] {
                coder.code(model, bit);
            }
            coder.code(64, false);
            coder.code(60, false);
            coder.code(85 + usize::from(!left) + 2 * usize::from(!above), false);
            coder.code_end((row, column) == (rows - 1, columns - 1));
        }
    }
    unit(0x65, &coder.finish())
}

const BASE_QUALITY: u8 = 26;

/// Waves in a block of 8x8 pixels.
pub const WAVES: usize = 5;

/// A picture of waves over grey. `signs` has `WAVES` values for every block of
/// 8x8 pixels, in the order of the standard, where true is negative; blocks
/// that do not fit in the video stay grey.
pub fn waves(width: usize, height: usize, number: u32, quality: u8, signs: &[bool]) -> Vec<u8> {
    let bits = follow(
        number,
        NUMBER_BITS,
        true,
        i32::from(quality) - i32::from(BASE_QUALITY),
    );
    let mut coder = Coder::new(bits, false, quality);
    let (columns, rows) = (width.div_ceil(SIDE), height.div_ceil(SIDE));
    let (across, down) = (width / 8, height / 8);
    let filled = |x: usize, y: usize| x < across && y < down;
    for row in 0..rows {
        for column in 0..columns {
            let neighbours = usize::from(column > 0) + usize::from(row > 0);
            coder.code(11 + neighbours, false);
            // The whole macroblock comes from the same place in the grey frame.
            for model in [14, 15, 16, 40, 47] {
                coder.code(model, false);
            }
            let blocks =
                [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| (2 * column + x, 2 * row + y));
            for (x, y) in blocks {
                let left = x > 0 && !filled(x - 1, y);
                let above = y > 0 && !filled(x, y - 1);
                coder.code(
                    73 + usize::from(left) + 2 * usize::from(above),
                    filled(x, y),
                );
            }
            coder.code(77, false);
            // The first block is only empty when all are.
            if filled(blocks[0].0, blocks[0].1) {
                coder.code(399 + neighbours, true);
                coder.code(60, false);
                for (x, y) in blocks.into_iter().filter(|&(x, y)| filled(x, y)) {
                    coder.code(402, false);
                    for wave in 1..=WAVES {
                        coder.code(402 + wave, true);
                        coder.code(418, wave == WAVES);
                    }
                    let at = (y * across + x) * WAVES;
                    // From the last wave to the first one.
                    for (index, &sign) in signs[at..at + WAVES].iter().rev().enumerate() {
                        coder.code(426 + (index + 1).min(4), false);
                        coder.code_even(sign);
                    }
                }
            }
            coder.code_end((row, column) == (rows - 1, columns - 1));
        }
    }
    unit(0x61, &coder.finish())
}

/// A frame that is equal to the previous one, with `number_bits` bits for its
/// number.
pub fn repeat(width: usize, height: usize, number: u32, number_bits: u32) -> Vec<u8> {
    let mut coder = Coder::new(follow(number, number_bits, false, 0), false, BASE_QUALITY);
    let count = width.div_ceil(SIDE) * height.div_ceil(SIDE);
    for index in 1..=count {
        coder.code(11, true);
        coder.code_end(index == count);
    }
    unit(0x61, &coder.finish())
}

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
            let mut zeros = 0;
            for &byte in &out {
                assert!(zeros < 2 || byte > 2);
                zeros = if byte == 0 { zeros + 1 } else { 0 };
            }
            let mut plain = Vec::new();
            unescape(&out, &mut plain);
            assert_eq!(plain, data);
        }
    }

    #[test]
    fn levels_grow_with_the_video() {
        assert_eq!(level(256, 256, 30, 23_716), 41);
        assert_eq!(level(256, 256, 5, 3_952), 21);
        assert_eq!(level(1920, 1080, 30, 5_000), 40);
        assert_eq!(level(1920, 1088, 30, 755_000), 62);
    }
}
