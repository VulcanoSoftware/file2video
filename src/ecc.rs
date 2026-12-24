//! Systematic RS(255,k), GF(256) polynomial 0x11d, roots alpha^0..alpha^(parity-1).
use crate::format::{ECC_SIZE, Layout, filler};
use anyhow::{Context, Result, bail, ensure};
use rayon::prelude::*;
use std::io::Read;
use std::sync::mpsc;

pub const WORD: usize = 255;
const STATE: usize = 128;
const BATCH: usize = 4096;
/// The most coded bytes one read of [`Reader`] covers.
pub const BATCH_BYTES: usize = WORD * BATCH;
/// Data bytes folded into the remainder per step.
const SLICE: usize = 8;
type Row = [u8; STATE];
type Kernel = fn(&[u8], &[Row], &mut Row);

fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut out = 0;
    while b != 0 {
        if b & 1 != 0 {
            out ^= a;
        }
        a = (a << 1) ^ if a & 128 != 0 { 0x1d } else { 0 };
        b >>= 1;
    }
    out
}

/// Computes the remainder of `data` (highest coefficient first) eight bytes
/// at a time. `table[256 * j + b]` holds the remainder contribution of byte
/// `b` followed by `j` more data bytes, so all eight lookups of a step are
/// independent instead of each waiting for the previous byte's result.
#[inline(always)]
fn remainder<const N: usize>(data: &[u8], table: &[Row], result: &mut Row) {
    let table: &[Row; 256 * SLICE] = table.try_into().expect("table size");
    let mut state = [0u8; STATE + SLICE];
    let (head, body) = data.split_at(data.len() % SLICE);
    for &byte in head {
        let row = &table[usize::from(byte ^ state[0])];
        for i in 0..N {
            state[i] = state[i + 1] ^ row[i];
        }
    }
    for chunk in body.as_chunks::<SLICE>().0 {
        let mut next = [0u8; N];
        next.copy_from_slice(&state[SLICE..SLICE + N]);
        for (j, &byte) in chunk.iter().enumerate() {
            let row = &table[256 * (SLICE - 1 - j) + usize::from(byte ^ state[j])];
            for i in 0..N {
                next[i] ^= row[i];
            }
        }
        state[..N].copy_from_slice(&next);
    }
    result[..N].copy_from_slice(&state[..N]);
}

fn portable<const N: usize>(data: &[u8], table: &[Row], result: &mut Row) {
    remainder::<N>(data, table, result);
}

#[cfg(target_arch = "x86_64")]
mod simd {
    use super::*;

    pub fn avx2<const N: usize>(data: &[u8], table: &[Row], result: &mut Row) {
        // SAFETY: only selected after the runtime feature check in Codec::new.
        unsafe { avx2_impl::<N>(data, table, result) };
    }

    // The same safe loop, compiled with 32-byte vectors.
    #[target_feature(enable = "avx2")]
    fn avx2_impl<const N: usize>(data: &[u8], table: &[Row], result: &mut Row) {
        remainder::<N>(data, table, result);
    }
}

/// Logarithm tables of GF(256) for the error-correction path.
struct Field {
    exp: [u8; 510],
    log: [u8; 256],
}

impl Field {
    fn new() -> Self {
        let mut field = Self {
            exp: [0; 510],
            log: [0; 256],
        };
        let mut value = 1;
        for power in 0..255 {
            field.exp[power] = value;
            field.exp[power + 255] = value;
            field.log[usize::from(value)] = power as u8;
            value = mul(value, 2);
        }
        field
    }

    fn mul(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            return 0;
        }
        self.exp[usize::from(self.log[usize::from(a)]) + usize::from(self.log[usize::from(b)])]
    }

    fn div(&self, a: u8, b: u8) -> u8 {
        if a == 0 {
            return 0;
        }
        self.exp
            [usize::from(self.log[usize::from(a)]) + 255 - usize::from(self.log[usize::from(b)])]
    }

    /// Evaluates a polynomial (lowest coefficient first) at alpha^`power`.
    fn eval(&self, poly: &[u8], power: usize) -> u8 {
        let x = self.exp[power % 255];
        poly.iter()
            .rev()
            .fold(0, |sum, &coefficient| self.mul(sum, x) ^ coefficient)
    }
}

/// Finds the parity count and layout of a compact stream in its first
/// codeword. Unlike the transport header that word is error-corrected and
/// repeats every length, so a match is certain. `expected` is tried first.
pub fn first_layout(word: &[u8], expected: Option<usize>) -> Option<(usize, Layout)> {
    expected.into_iter().chain(1..=127).find_map(|parity| {
        let codec = Codec::new(parity);
        let mut plain = vec![0; codec.k()];
        codec.decode_word(word, &mut plain).ok()?;
        let header = plain.first_chunk::<ECC_SIZE>()?;
        let layout = Layout::from_header(header, parity, true).ok()?;
        Some((parity, layout))
    })
}

/// A coded stream that can read recent bytes again with other decision
/// thresholds. Reed-Solomon recognises the reading that is right.
pub trait Reread: Read {
    /// Fills `out` with reading number `attempt` of the bytes that start
    /// `behind` bytes before the current position; false when out of ideas.
    fn reread(&self, _behind: usize, _attempt: usize, _out: &mut [u8]) -> bool {
        false
    }
}

impl<T: Reread> Reread for &mut T {
    fn reread(&self, behind: usize, attempt: usize, out: &mut [u8]) -> bool {
        (**self).reread(behind, attempt, out)
    }
}

pub struct Codec {
    parity: usize,
    table: Vec<Row>,
    kernel: Kernel,
    field: Field,
}

impl Codec {
    pub fn new(parity: usize) -> Self {
        let mut generator = [0u8; STATE];
        generator[0] = 1;
        let mut root = 1;
        for degree in 1..=parity {
            for j in (1..=degree).rev() {
                generator[j] ^= mul(generator[j - 1], root);
            }
            root = mul(root, 2);
        }
        let mut table = vec![[0u8; STATE]; 256 * SLICE];
        for (factor, row) in table[..256].iter_mut().enumerate() {
            for (cell, &coefficient) in row.iter_mut().zip(&generator[1..=parity]) {
                *cell = mul(factor as u8, coefficient);
            }
        }
        // Appending one more data byte shifts the remainder by one position.
        for index in 256..table.len() {
            let previous = table[index - 256];
            let carry = table[usize::from(previous[0])];
            let row = &mut table[index];
            for i in 0..STATE {
                row[i] = carry[i] ^ previous.get(i + 1).copied().unwrap_or(0);
            }
        }
        let kernel: Kernel = match parity {
            1..=16 => portable::<16>,
            17..=32 => portable::<32>,
            33..=64 => portable::<64>,
            _ => portable::<128>,
        };
        #[cfg(target_arch = "x86_64")]
        let kernel = if std::arch::is_x86_feature_detected!("avx2") {
            match parity {
                1..=32 => simd::avx2::<32>,
                33..=64 => simd::avx2::<64>,
                _ => simd::avx2::<128>,
            }
        } else {
            kernel
        };
        Self {
            parity,
            table,
            kernel,
            field: Field::new(),
        }
    }

    fn k(&self) -> usize {
        WORD - self.parity
    }

    fn parity(&self, data: &[u8]) -> Row {
        let mut r = [0u8; STATE];
        (self.kernel)(data, &self.table, &mut r);
        r
    }

    /// Makes a word whole again after its data changed.
    pub fn protect(&self, word: &mut [u8]) {
        let (data, parity) = word.split_at_mut(self.k());
        parity.copy_from_slice(&self.parity(data)[..self.parity]);
    }

    fn encode_batch(&self, plain: &[u8], out: &mut [u8]) {
        out.par_chunks_mut(WORD)
            .zip(plain.par_chunks(self.k()))
            .with_min_len(128)
            .for_each(|(word, data)| {
                let (stored, parity) = word.split_at_mut(self.k());
                stored[..data.len()].copy_from_slice(data);
                for (cell, noise) in stored[data.len()..].iter_mut().zip(filler()) {
                    *cell = noise;
                }
                parity.copy_from_slice(&self.parity(stored)[..self.parity]);
            });
    }

    /// Reads and protects `remaining` bytes on a worker thread while `emit`
    /// consumes the finished batches, so a slow consumer (the video encoder)
    /// never leaves the producer idle. Two recycled buffers bound the memory.
    pub fn encode(
        &self,
        mut input: impl Read + Send,
        mut remaining: u64,
        mut emit: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let (ready_tx, ready) = mpsc::sync_channel::<Result<(Vec<u8>, usize)>>(1);
        let (spare, spare_rx) = mpsc::channel::<Vec<u8>>();
        let largest = remaining.div_ceil(self.k() as u64).min(BATCH as u64) as usize;
        for _ in 0..2 {
            let _ = spare.send(vec![0; WORD * largest]);
        }
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let mut plain = vec![0; self.k() * largest];
                while remaining > 0 {
                    // Both ends close when the consumer stops early.
                    let Ok(mut coded) = spare_rx.recv() else {
                        return;
                    };
                    let n = remaining.min(plain.len() as u64) as usize;
                    if let Err(error) = input.read_exact(&mut plain[..n]) {
                        let _ = ready_tx.send(Err(error.into()));
                        return;
                    }
                    let len = n.div_ceil(self.k()) * WORD;
                    self.encode_batch(&plain[..n], &mut coded[..len]);
                    if ready_tx.send(Ok((coded, len))).is_err() {
                        return;
                    }
                    remaining -= n as u64;
                }
            });
            // Owned here so an early return hangs up before the scope joins.
            let (ready, spare) = (ready, spare);
            while let Ok(batch) = ready.recv() {
                let (coded, len) = batch?;
                emit(&coded[..len])?;
                let _ = spare.send(coded);
            }
            Ok(())
        })
    }

    /// Gives the number of wrong bytes.
    fn decode_word(&self, word: &[u8], plain: &mut [u8]) -> Result<usize> {
        let (data, parity) = word.split_at(self.k());
        plain.copy_from_slice(data);
        let mut remainder = self.parity(data);
        if remainder[..self.parity] == *parity {
            return Ok(0);
        }
        for (cell, &stored) in remainder.iter_mut().zip(parity) {
            *cell ^= stored;
        }
        self.correct(&remainder[..self.parity], parity, plain)
            .context("Reed-Solomon recovery failed: too many damaged symbols")
    }

    /// Repairs up to parity/2 damaged symbols in place, given the difference
    /// between the computed and the stored parity: Berlekamp-Massey, a root
    /// search and Forney's algorithm. Returns how many there were, or nothing
    /// when the damage exceeds the correction capacity.
    fn correct(&self, remainder: &[u8], stored: &[u8], plain: &mut [u8]) -> Option<usize> {
        let field = &self.field;
        let n = self.parity;
        // The received word and its remainder agree at every generator root.
        let mut syndromes = [0u8; STATE];
        for (power, syndrome) in syndromes[..n].iter_mut().enumerate() {
            *syndrome = remainder.iter().fold(0, |sum, &coefficient| {
                field.mul(sum, field.exp[power]) ^ coefficient
            });
        }

        let mut locator = [0u8; STATE + 1];
        let mut previous = [0u8; STATE + 1];
        locator[0] = 1;
        previous[0] = 1;
        let mut errors = 0;
        let mut gap = 1;
        let mut last = 1;
        for step in 0..n {
            let discrepancy = (1..=errors).fold(syndromes[step], |sum, i| {
                sum ^ field.mul(locator[i], syndromes[step - i])
            });
            if discrepancy == 0 {
                gap += 1;
                continue;
            }
            let before = locator;
            let scale = field.div(discrepancy, last);
            for i in gap..=n {
                locator[i] ^= field.mul(scale, previous[i - gap]);
            }
            if 2 * errors <= step {
                errors = step + 1 - errors;
                previous = before;
                last = discrepancy;
                gap = 1;
            } else {
                gap += 1;
            }
        }
        if 2 * errors > n {
            return None;
        }
        let locator = &locator[..=errors];

        let mut evaluator = [0u8; STATE];
        for (i, cell) in evaluator[..errors].iter_mut().enumerate() {
            *cell = (0..=i).fold(0, |sum, j| sum ^ field.mul(locator[j], syndromes[i - j]));
        }

        let mut found = 0;
        let mut parity: Row = [0; STATE];
        parity[..n].copy_from_slice(stored);
        for position in 0..WORD {
            let power = WORD - 1 - position;
            let inverse = 255 - power;
            if field.eval(locator, inverse) != 0 {
                continue;
            }
            // x * locator'(x) keeps exactly the odd-degree terms, which also
            // absorbs the extra factor for a first root of alpha^0.
            let slope = (1..=errors).step_by(2).fold(0, |sum, i| {
                sum ^ field.mul(locator[i], field.exp[i * inverse % 255])
            });
            if slope == 0 {
                return None;
            }
            let magnitude = field.div(field.eval(&evaluator[..errors], inverse), slope);
            match plain.get_mut(position) {
                Some(symbol) => *symbol ^= magnitude,
                None => parity[position - plain.len()] ^= magnitude,
            }
            found += 1;
        }
        // Accept only a genuine codeword.
        (found == errors && self.parity(plain)[..n] == parity[..n]).then_some(errors)
    }

    // Grow the read and recovery buffers once; the caller can consume aligned
    // AES chunks regardless of the RS word size.
    pub fn reader<R: Reread>(&self, input: R, size: u64) -> Reader<'_, R> {
        Reader {
            codec: self,
            input,
            remaining: size,
            coded: vec![0; WORD * BATCH],
            plain: vec![0; self.k() * BATCH],
            pos: 0,
            end: 0,
        }
    }
}

pub struct Reader<'a, R> {
    codec: &'a Codec,
    input: R,
    remaining: u64,
    coded: Vec<u8>,
    plain: Vec<u8>,
    pos: usize,
    end: usize,
}

impl<'a, R> Reader<'a, R> {
    // Lets the caller adjust the underlying source (frame progress display)
    // after the reader already borrows it for the payload reads.
    pub fn input_mut(&mut self) -> &mut R {
        &mut self.input
    }
}

impl<R: Reread> Reader<'_, R> {
    pub fn read_exact(&mut self, mut out: &mut [u8]) -> Result<()> {
        while !out.is_empty() {
            if self.pos == self.end {
                ensure!(self.remaining != 0, "truncated ECC payload");
                let k = self.codec.k();
                let n = self.remaining.min(self.plain.len() as u64) as usize;
                let words = n.div_ceil(k);
                let coded = &mut self.coded[..words * WORD];
                self.input.read_exact(coded)?;
                // Which words had wrong bytes, and how many.
                let damaged: Vec<(usize, Option<usize>)> = self.plain[..words * k]
                    .par_chunks_mut(k)
                    .zip(coded.par_chunks(WORD))
                    .enumerate()
                    .with_min_len(128)
                    .filter_map(|(index, (plain, word))| {
                        match self.codec.decode_word(word, plain) {
                            Ok(0) => None,
                            Ok(wrong) => Some((index, Some(wrong))),
                            Err(_) => Some((index, None)),
                        }
                    })
                    .collect();
                let wrong: Vec<usize> = damaged.iter().filter_map(|(_, wrong)| *wrong).collect();
                let most = self.codec.parity / 2;
                let mut again = 0;
                for (index, _) in damaged.into_iter().filter(|(_, wrong)| wrong.is_none()) {
                    let behind = (words - index) * WORD;
                    let plain = &mut self.plain[index * k..][..k];
                    let mut word = [0; WORD];
                    let mut attempt = 0;
                    loop {
                        if !self.input.reread(behind, attempt, &mut word) {
                            crate::details::checked(words, &wrong, again, most);
                            crate::details::lost();
                            bail!("Reed-Solomon recovery failed: too many damaged symbols");
                        }
                        if self.codec.decode_word(&word, plain).is_ok() {
                            break;
                        }
                        attempt += 1;
                    }
                    again += 1;
                }
                crate::details::checked(words, &wrong, again, most);
                self.remaining -= n as u64;
                self.pos = 0;
                self.end = n;
            }
            let n = out.len().min(self.end - self.pos);
            out[..n].copy_from_slice(&self.plain[self.pos..self.pos + n]);
            self.pos += n;
            out = &mut out[n..];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parity_matches_reference_for_every_setting() {
        for p in 1..=127 {
            let codec = Codec::new(p);
            let input: Vec<u8> = (0..codec.k() - 3)
                .map(|i| (i * i + 131 * p) as u8)
                .collect();
            let padded: Vec<u8> = input
                .iter()
                .copied()
                .chain(filler())
                .take(codec.k())
                .collect();
            let mut actual = [0u8; WORD];
            codec.encode_batch(&input, &mut actual);
            let reference = reed_solomon::Encoder::new(p).encode(&padded);
            assert_eq!(&actual, &reference[..], "parity {p}");
            let mut scalar = [0; STATE];
            portable::<128>(&padded, &codec.table, &mut scalar);
            assert_eq!(&scalar[..p], reference.ecc());
        }
    }

    #[test]
    fn repairs_32_bad_symbols_per_codeword() -> Result<()> {
        let codec = Codec::new(64);
        for offset in 0..8 {
            let data: Vec<u8> = (0..codec.k()).map(|i| (89 * i + offset) as u8).collect();
            let mut word = [0u8; WORD];
            codec.encode_batch(&data, &mut word);
            for i in 0..32 {
                word[(i * 13 + offset) % WORD] ^= (i + 1) as u8;
            }
            let mut recovered = vec![0; codec.k()];
            codec.decode_word(&word, &mut recovered)?;
            assert_eq!(data, recovered);
        }
        Ok(())
    }

    #[test]
    fn corrects_up_to_half_the_parity_and_rejects_more() {
        let mut seed = 0x2545_f491u32;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize
        };
        for p in [1, 2, 3, 15, 16, 31, 32, 64, 127] {
            let codec = Codec::new(p);
            let reference = reed_solomon::Decoder::new(p);
            for errors in 0..=(p / 2 + 3).min(p) {
                for _ in 0..8 {
                    let data: Vec<u8> = (0..codec.k()).map(|_| random() as u8).collect();
                    let mut word = [0u8; WORD];
                    codec.encode_batch(&data, &mut word);
                    let mut positions: Vec<usize> = (0..WORD).collect();
                    for i in 0..errors {
                        positions.swap(i, i + random() % (WORD - i));
                        word[positions[i]] ^= (random() % 255 + 1) as u8;
                    }
                    let mut recovered = vec![0; codec.k()];
                    let outcome = codec.decode_word(&word, &mut recovered);
                    if errors <= p / 2 {
                        outcome.unwrap();
                        assert_eq!(recovered, data, "parity {p}, {errors} errors");
                        let expected = reference.correct(&word, None).unwrap();
                        assert_eq!(recovered, expected.data());
                    } else if outcome.is_ok() {
                        // Beyond the capacity a word may land near another
                        // codeword, but it must never come back uncorrected.
                        let mut again = [0u8; WORD];
                        codec.encode_batch(&recovered, &mut again);
                        let distance = again.iter().zip(&word).filter(|(a, b)| a != b).count();
                        assert!(distance <= p / 2, "parity {p}, {errors} errors");
                    }
                }
            }
        }
    }

    #[test]
    fn encode_stops_on_input_and_consumer_errors() {
        let codec = Codec::new(32);
        let data = vec![7u8; codec.k() * BATCH * 4];
        let short = codec.encode(&data[..], data.len() as u64 + 1, |_| Ok(()));
        assert!(short.is_err());
        let refused = codec.encode(&data[..], data.len() as u64, |_| anyhow::bail!("closed"));
        assert_eq!(refused.unwrap_err().to_string(), "closed");
    }

    #[test]
    fn hopeless_codewords_are_read_again() {
        struct Rereads {
            stream: std::io::Cursor<Vec<u8>>,
            good: Vec<u8>,
        }
        impl Read for Rereads {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                self.stream.read(out)
            }
        }
        impl Reread for Rereads {
            fn reread(&self, behind: usize, attempt: usize, out: &mut [u8]) -> bool {
                let start = self.stream.position() as usize - behind;
                if attempt == 2 {
                    out.copy_from_slice(&self.good[start..start + out.len()]);
                } else {
                    // Not zeros: an all-zero word is a valid codeword.
                    out.iter_mut().zip(1..=255).for_each(|(byte, i)| *byte = i);
                }
                attempt <= 2
            }
        }
        let codec = Codec::new(32);
        let data: Vec<u8> = (0..codec.k() * 9)
            .map(|i| (i * 7 + i / 300) as u8)
            .collect();
        let mut good = vec![0; WORD * 9];
        codec.encode_batch(&data, &mut good);
        let mut bad = good.clone();
        bad[WORD * 4..WORD * 5].fill(0x5a);
        let mut out = vec![0; data.len()];
        let source = Rereads {
            stream: std::io::Cursor::new(bad),
            good,
        };
        codec
            .reader(source, data.len() as u64)
            .read_exact(&mut out)
            .unwrap();
        assert_eq!(out, data);
    }

    #[test]
    #[ignore = "manual throughput measurement: cargo test --release ecc_throughput -- --ignored --nocapture"]
    fn ecc_throughput() -> Result<()> {
        let codec = Codec::new(64);
        let size = 128 * 1024 * 1024;
        let input = (0..size)
            .scan(123456789u32, |s, _| {
                *s ^= *s << 13;
                *s ^= *s >> 17;
                *s ^= *s << 5;
                Some(*s as u8)
            })
            .collect::<Vec<_>>();
        let start = std::time::Instant::now();
        codec.encode(input.as_slice(), size, |chunk| {
            std::hint::black_box(chunk);
            Ok(())
        })?;
        let seconds = start.elapsed().as_secs_f64();
        eprintln!(
            "128 MiB in {seconds:.3}s ({:.1} MiB/s; {} words/s)",
            128.0 / seconds,
            (size.div_ceil(191) as f64 / seconds) as u64
        );
        Ok(())
    }
}
