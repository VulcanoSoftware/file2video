//! A rate 1/2 low-density parity-check code for videos that other sites
//! compress again. It uses how certain every received bit is, so it repairs
//! about three times as many wrong bits as Reed-Solomon with as much
//! redundancy.
//!
//! The code is of the repeat-accumulate kind: every parity bit is the previous
//! one plus a few data bits, which makes encoding trivial. The connections come
//! from a fixed pseudo-random sequence and are part of the file format.

/// Data bits per block; there are as many parity bits.
pub const DATA_BITS: usize = 4096;
pub const DATA_BYTES: usize = DATA_BITS / 8;
pub const BLOCK_BITS: usize = 2 * DATA_BITS;
/// Blocks that are decoded together, so that they share instructions.
pub const LANES: usize = 8;

/// Data bits with eight connections instead of three. They settle first and
/// then help the others.
const STRONG: usize = 1640;
const ITERATIONS: usize = 40;
/// Makes up for min-sum being too sure of itself.
const DAMPING: f32 = 0.8;

pub type Lanes = [f32; LANES];

/// The xorshift generator behind every pseudo-random choice in the format.
pub struct Random(u32);

impl Random {
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// A number below `limit`.
    pub fn below(&mut self, limit: usize) -> usize {
        ((u64::from(self.next()) * limit as u64) >> 32) as usize
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in (1..items.len()).rev() {
            items.swap(index, self.below(index + 1));
        }
    }
}

pub struct Code {
    /// The bits of every check, one check after the other: data bits first,
    /// then its parity bit and the previous one.
    edges: Vec<u16>,
    /// Where each check starts in `edges`.
    starts: Vec<u32>,
}

impl Code {
    pub fn new() -> Self {
        let mut random = Random::new(0x2f6e_2b1d);
        let degree = |bit: usize| if bit < STRONG { 8 } else { 3 };
        let total: usize = (0..DATA_BITS).map(degree).sum();
        let mut sockets: Vec<u16> = (0..total).map(|i| (i % DATA_BITS) as u16).collect();
        random.shuffle(&mut sockets);
        let mut checks: Vec<Vec<u16>> = vec![Vec::new(); DATA_BITS];
        for bit in 0..DATA_BITS {
            let mut chosen: Vec<u16> = Vec::with_capacity(8);
            for _ in 0..degree(bit) {
                // Short loops in the graph make the decoder believe itself.
                let last = sockets.len() - 1;
                for attempt in 0..200 {
                    let at = random.below(last + 1);
                    let check = sockets[at];
                    let close = chosen.iter().any(|&other| other.abs_diff(check) <= 1);
                    let looped = || {
                        chosen.iter().any(|&other| {
                            let known = &checks[usize::from(other)];
                            checks[usize::from(check)].iter().any(|b| known.contains(b))
                        })
                    };
                    if attempt == 199 || (!close && !looped()) {
                        sockets.swap(at, last);
                        break;
                    }
                }
                let check = sockets.pop().expect("one socket per connection");
                // The same bit twice would cancel itself out.
                if !chosen.contains(&check) {
                    chosen.push(check);
                }
            }
            for check in chosen {
                checks[usize::from(check)].push(bit as u16);
            }
        }
        let mut edges = Vec::with_capacity(total + 2 * DATA_BITS);
        let mut starts = vec![0];
        for (index, check) in checks.iter().enumerate() {
            edges.extend_from_slice(check);
            edges.push((DATA_BITS + index) as u16);
            if index > 0 {
                edges.push((DATA_BITS + index - 1) as u16);
            }
            starts.push(edges.len() as u32);
        }
        Self { edges, starts }
    }

    fn checks(&self) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        self.starts
            .windows(2)
            .map(|pair| pair[0] as usize..pair[1] as usize)
    }

    /// Writes the bits of one block, one per byte, into `out`.
    pub fn encode(&self, data: &[u8], out: &mut [u8]) {
        for (index, bit) in out[..DATA_BITS].iter_mut().enumerate() {
            *bit = data[index / 8] >> (7 - index % 8) & 1;
        }
        let mut parity = 0;
        for (index, range) in self.checks().enumerate() {
            for &edge in &self.edges[range] {
                if usize::from(edge) < DATA_BITS {
                    parity ^= out[usize::from(edge)];
                }
            }
            out[DATA_BITS + index] = parity;
        }
    }

    /// Decodes a group of blocks. `bits` holds the certainty of every bit:
    /// positive for a zero, negative for a one, and zero for a lost bit.
    /// Returns which of the blocks came out right.
    pub fn decode(&self, bits: &mut [Lanes], out: &mut [[u8; DATA_BYTES]; LANES]) -> [bool; LANES] {
        // Nothing is wrong in a video that was not compressed again.
        let mut right = self.satisfied(bits);
        let mut messages = Vec::new();
        for _ in 0..ITERATIONS {
            if right == [true; LANES] {
                break;
            }
            messages.resize(self.edges.len(), [0.0; LANES]);
            for range in self.checks() {
                self.update(bits, &mut messages[range.clone()], &self.edges[range]);
            }
            right = self.satisfied(bits);
        }
        for (lane, bytes) in out.iter_mut().enumerate() {
            for (byte, bits) in bytes.iter_mut().zip(bits.as_chunks::<8>().0) {
                *byte = bits
                    .iter()
                    .fold(0, |byte, bit| byte << 1 | u8::from(bit[lane] < 0.0));
            }
        }
        right
    }

    /// Lets one check correct its bits.
    #[inline(always)]
    fn update(&self, bits: &mut [Lanes], messages: &mut [Lanes], edges: &[u16]) {
        const SIGN: u32 = 1 << 31;
        let mut least = [f32::INFINITY; LANES];
        let mut second = [f32::INFINITY; LANES];
        let mut signs = [0u32; LANES];
        for (message, &edge) in messages.iter_mut().zip(edges) {
            let bit = &bits[usize::from(edge)];
            for lane in 0..LANES {
                // From here on the message holds what the other checks say.
                let value = bit[lane] - message[lane];
                message[lane] = value;
                let size = value.abs();
                signs[lane] ^= value.to_bits() & SIGN;
                let larger = if size > least[lane] {
                    size
                } else {
                    least[lane]
                };
                second[lane] = if larger < second[lane] {
                    larger
                } else {
                    second[lane]
                };
                least[lane] = if size < least[lane] {
                    size
                } else {
                    least[lane]
                };
            }
        }
        for (message, &edge) in messages.iter_mut().zip(edges) {
            let bit = &mut bits[usize::from(edge)];
            for lane in 0..LANES {
                let value = message[lane];
                let size = if value.abs() == least[lane] {
                    second[lane]
                } else {
                    least[lane]
                };
                let sign = signs[lane] ^ (value.to_bits() & SIGN);
                let answer = f32::from_bits((DAMPING * size).to_bits() ^ sign);
                message[lane] = answer;
                bit[lane] = value + answer;
            }
        }
    }

    fn satisfied(&self, bits: &[Lanes]) -> [bool; LANES] {
        let mut wrong = [0u32; LANES];
        for range in self.checks() {
            let mut sum = [0u32; LANES];
            for &edge in &self.edges[range] {
                let bits = &bits[usize::from(edge)];
                for ((sum, wrong), bit) in sum.iter_mut().zip(&mut wrong).zip(bits) {
                    *sum ^= u32::from(*bit < 0.0);
                    // A lost bit fits any answer, so it proves nothing.
                    *wrong |= u32::from(*bit == 0.0);
                }
            }
            for (wrong, sum) in wrong.iter_mut().zip(sum) {
                *wrong |= sum;
            }
        }
        wrong.map(|wrong| wrong == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Roughly normal noise.
    fn noise(random: &mut Random) -> f32 {
        let sum: f32 = (0..12)
            .map(|_| random.next() as f32 / 4_294_967_296.0)
            .sum();
        sum - 6.0
    }

    #[test]
    fn repairs_heavy_noise_and_lost_bits() {
        let code = Code::new();
        let mut random = Random::new(77);
        let data: Vec<[u8; DATA_BYTES]> = (0..LANES)
            .map(|_| std::array::from_fn(|_| random.next() as u8))
            .collect();
        // Eight percent of the bits wrong, or a quarter lost and three wrong.
        for (deviation, lost) in [(0.72, 0), (0.54, 4)] {
            let mut bits = vec![[0.0; LANES]; BLOCK_BITS];
            let mut wrong = 0;
            for (lane, data) in data.iter().enumerate() {
                let mut block = [0; BLOCK_BITS];
                code.encode(data, &mut block);
                for (index, &bit) in block.iter().enumerate() {
                    let value = 1.0 - 2.0 * f32::from(bit) + deviation * noise(&mut random);
                    wrong += usize::from((value < 0.0) != (bit == 1));
                    bits[index][lane] = if lost > 0 && index % lost == 0 {
                        0.0
                    } else {
                        value
                    };
                }
            }
            assert!(wrong > BLOCK_BITS * LANES / 40, "{wrong}");
            let mut out = [[0; DATA_BYTES]; LANES];
            assert_eq!(code.decode(&mut bits, &mut out), [true; LANES]);
            assert_eq!(out[..], data[..]);
        }
    }

    #[test]
    fn a_single_lost_bit_is_repaired() {
        let code = Code::new();
        let mut data = [0; DATA_BYTES];
        data[0] = 0x80;
        let mut block = [0; BLOCK_BITS];
        code.encode(&data, &mut block);
        let mut bits: Vec<Lanes> = block
            .iter()
            .map(|&bit| [1.0 - 2.0 * f32::from(bit); LANES])
            .collect();
        bits[0] = [0.0; LANES];
        let mut out = [[0; DATA_BYTES]; LANES];
        assert_eq!(code.decode(&mut bits, &mut out), [true; LANES]);
        assert_eq!(out, [data; LANES]);
    }

    #[test]
    fn the_connections_never_change() {
        let code = Code::new();
        let sum = code.edges.iter().fold(0u32, |sum, &edge| {
            sum.wrapping_mul(16_777_619) ^ u32::from(edge)
        });
        assert_eq!((code.edges.len(), sum), (28_679, 1_749_373_053));
    }
}
