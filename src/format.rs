use anyhow::{Result, ensure};
use std::path::Path;

pub const TRANSPORT_SIZE: usize = 64 * 7;
pub const ECC_SIZE: usize = 30;
pub const CRYPTO_SIZE: usize = 128;
pub const META_SIZE: usize = 22;
pub const MAX_NAME: usize = 4096;
pub const MAX_GCM: u64 = (1 << 36) - 32;
pub const MAX_KDF: u32 = 10_000_000;
pub const BLOCK_SIZES: [usize; 5] = [8, 10, 12, 16, 20];

#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub width: usize,
    pub height: usize,
    pub block: usize,
}

impl Grid {
    pub fn validate(self) -> Result<Self> {
        self.validate_layout()?;
        ensure!(
            self.bits() >= TRANSPORT_SIZE * 8,
            "frame too small for the video header; increase the resolution or reduce the block size"
        );
        Ok(self)
    }

    pub fn validate_layout(self) -> Result<Self> {
        validate_resolution(self.width, self.height)?;
        ensure!(BLOCK_SIZES.contains(&self.block), "unsupported block size");
        ensure!(
            self.width.is_multiple_of(self.block) && self.height.is_multiple_of(self.block),
            "width and height must be divisible by the block size"
        );
        Ok(self)
    }

    pub fn bits(self) -> usize {
        (self.width / self.block) * (self.height / self.block)
    }
}

pub fn validate_resolution(width: usize, height: usize) -> Result<()> {
    ensure!(
        (2..=8192).contains(&width)
            && (2..=8192).contains(&height)
            && width.is_multiple_of(2)
            && height.is_multiple_of(2)
            && width * height <= 8192 * 4320,
        "unsupported video dimensions: {width}x{height} (even dimensions, at most 8192 per side and 35.4 MP)"
    );
    Ok(())
}

pub fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(data[at..at + 2].try_into().unwrap())
}

pub fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

pub fn u64_at(data: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(data[at..at + 8].try_into().unwrap())
}

/// The video stores one cell per pixel at cell resolution instead of a full
/// resolution frame with block-scaled cells; the decoder upscales geometry.
pub const VIDEO_MIN_DIMENSION: usize = 256;

/// H.264 with yuv420p needs even video dimensions, and every hardware
/// encoder supports at least 256x256.
pub fn video_dimension(cells: usize) -> usize {
    cells.max(VIDEO_MIN_DIMENSION).next_multiple_of(2)
}

/// Parsed and majority-voted first bytes of the transport header.
#[derive(Clone, Copy, Debug)]
pub struct Transport {
    pub width: usize,
    pub height: usize,
    pub block: usize,
    pub parity: usize,
    pub protected: u64,
    pub cell_bits: u8,
    pub compact: bool,
    pub chroma: bool,
    /// Stealth only: modulation bits per block pair (0 = not recorded).
    pub symbol_bits: u8,
    /// How strong a stealth layer is; zero in other videos.
    pub intensity: u8,
}

pub fn transport(
    grid: Grid,
    parity: usize,
    protected: u64,
    cell_bits: u8,
    compact: bool,
    chroma: bool,
) -> [u8; TRANSPORT_SIZE] {
    let mut header = [0u8; 64];
    header[..8].copy_from_slice(b"CFVID001");
    header[8] = cell_bits;
    header[9] = match (compact, chroma) {
        (true, true) => 2,
        (true, false) => 1,
        (false, _) => 0,
    };
    for (i, n) in [grid.width, grid.height, grid.block, parity]
        .into_iter()
        .enumerate()
    {
        header[12 + i * 2..14 + i * 2].copy_from_slice(&(n as u16).to_be_bytes());
    }
    header[20..28].copy_from_slice(&protected.to_be_bytes());
    let mut out = [0u8; TRANSPORT_SIZE];
    out.as_chunks_mut::<64>()
        .0
        .iter_mut()
        .for_each(|copy| copy.copy_from_slice(&header));
    out
}

/// Whether damaged data still looks like the start of a transport header.
pub fn resembles_transport(data: &[u8]) -> bool {
    const MAGIC: &[u8; 8] = b"CFVID001";
    let wrong: u32 = data
        .as_chunks::<64>()
        .0
        .iter()
        .flat_map(|copy| copy.iter().zip(MAGIC))
        .map(|(a, b)| (a ^ b).count_ones())
        .sum();
    // Random data gets about half of the 448 bits wrong.
    data.len() >= TRANSPORT_SIZE && wrong < 100
}

/// A stealth transport header: records the modulation depth (bits per block
/// pair) and intensity (the data layer's outer luma level) next to the
/// shared layout fields so a blind decoder can rebuild the exact geometry.
pub fn stealth_transport(
    grid: Grid,
    parity: usize,
    protected: u64,
    symbol_bits: u8,
    intensity: u8,
) -> [u8; TRANSPORT_SIZE] {
    let mut out = transport(grid, parity, protected, 4, true, false);
    for copy in out.as_chunks_mut::<64>().0.iter_mut() {
        copy[10] = symbol_bits;
        copy[11] = intensity;
    }
    out
}

/// The majority of the seven header copies, bit by bit.
pub fn transport_vote(data: &[u8]) -> [u8; 28] {
    let mut vote = [0u8; 28];
    for (i, cell) in vote.iter_mut().enumerate() {
        for bit in 0..8 {
            let mask = 1 << bit;
            if data
                .as_chunks::<64>()
                .0
                .iter()
                .filter(|copy| copy[i] & mask != 0)
                .count()
                >= 4
            {
                *cell |= mask;
            }
        }
    }
    vote
}

/// Noise for the unused part of the last codeword and frame. Decoders skip
/// it, but a flat area makes x264 damage the data cells around it.
pub fn filler() -> impl Iterator<Item = u8> {
    let mut state = 0u64;
    std::iter::repeat_with(move || {
        // SplitMix64
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z >> 56) as u8
    })
}

/// Reads the seven copies by majority vote. The copies are 128 cells apart, so
/// they sit in the same place of the video encoder's 8x8 blocks and one
/// rounding error can hit most of them alike: do not trust the lengths before
/// `ecc::first_layout` confirmed them.
pub fn parse_transport(data: &[u8]) -> Result<Transport> {
    let vote = transport_vote(data);
    ensure!(&vote[..8] == b"CFVID001", "not a file2video header");
    let cell_bits = vote[8];
    ensure!(
        cell_bits == 4,
        "unsupported cell width in the transport header"
    );
    ensure!(vote[9] <= 2, "unsupported transport mode");
    let compact = vote[9] >= 1;
    let chroma = vote[9] == 2;
    let width = usize::from(u16_at(&vote, 12));
    let height = usize::from(u16_at(&vote, 14));
    let block = usize::from(u16_at(&vote, 16));
    let parity = usize::from(u16_at(&vote, 18));
    ensure!(
        (1..=127).contains(&parity),
        "invalid Reed-Solomon parity count"
    );
    let protected = u64_at(&vote, 20);
    ensure!(
        protected > ECC_SIZE as u64 && (protected - ECC_SIZE as u64).is_multiple_of(255),
        "invalid protected payload length"
    );
    Ok(Transport {
        width,
        height,
        block,
        parity,
        protected,
        cell_bits,
        compact,
        chroma,
        symbol_bits: vote[10],
        intensity: vote[11],
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub encrypted: u64,
    pub words: u32,
    pub protected: u64,
}

impl Layout {
    pub fn new(encrypted: u64, parity: usize) -> Result<Self> {
        Self::build(encrypted, parity, false)
    }

    /// Compact layout: the 30-byte ECC header is the start of the first
    /// codeword's data area so Reed-Solomon corrects it; word sizing
    /// includes it. The transport header keeps the same protected length
    /// shape (30 + words * 255) in both modes.
    pub fn compact(encrypted: u64, parity: usize) -> Result<Self> {
        Self::build(encrypted, parity, true)
    }

    fn build(encrypted: u64, parity: usize, compact: bool) -> Result<Self> {
        ensure!((1..=127).contains(&parity), "parity must be in 1..=127");
        ensure!(
            (CRYPTO_SIZE as u64..=CRYPTO_SIZE as u64 + MAX_GCM).contains(&encrypted),
            "payload exceeds the AES-GCM size limit"
        );
        let data = if compact {
            encrypted + ECC_SIZE as u64
        } else {
            encrypted
        };
        let words = u32::try_from(data.div_ceil((255 - parity) as u64))?;
        Ok(Self {
            encrypted,
            words,
            protected: ECC_SIZE as u64 + u64::from(words) * 255,
        })
    }

    pub fn frames(&self, grid: Grid, cell_bits: u8, chroma: bool) -> u64 {
        let cells = if chroma {
            grid.bits() + grid.bits() / 2
        } else {
            grid.bits()
        };
        ((TRANSPORT_SIZE as u64 + self.protected) * 8).div_ceil(cells as u64 * u64::from(cell_bits))
    }

    pub fn ecc_header(&self, parity: usize) -> [u8; ECC_SIZE] {
        let mut out = [0u8; ECC_SIZE];
        out[..9].copy_from_slice(b"CFECC001\x01");
        out[12..14].copy_from_slice(&(parity as u16).to_be_bytes());
        out[14..18].copy_from_slice(&((255 - parity) as u32).to_be_bytes());
        out[18..22].copy_from_slice(&self.words.to_be_bytes());
        out[22..30].copy_from_slice(&self.encrypted.to_be_bytes());
        out
    }

    pub fn parse(
        header: &[u8; ECC_SIZE],
        parity: usize,
        protected: u64,
        compact: bool,
    ) -> Result<Self> {
        let layout = Self::from_header(header, parity, compact)?;
        ensure!(
            layout.protected == protected,
            "invalid or corrupted Reed-Solomon header"
        );
        Ok(layout)
    }

    /// The layout an ECC header describes, whatever the transport header says.
    pub fn from_header(header: &[u8; ECC_SIZE], parity: usize, compact: bool) -> Result<Self> {
        let layout = Self::build(u64_at(header, 22), parity, compact)?;
        ensure!(
            *header == layout.ecc_header(parity),
            "invalid or corrupted Reed-Solomon header"
        );
        Ok(layout)
    }
}

/// Which piece of a file that was split over several videos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    /// The same random number in all videos of the file.
    pub set: [u8; 16],
    /// Counts from zero.
    pub index: u32,
    pub count: u32,
    /// Where this piece starts in the file.
    pub offset: u64,
    /// The size of the whole file.
    pub total: u64,
}

/// Marks a payload that is only a part. Older versions refuse it, so that they
/// never present a part as the whole file.
const PARTIAL: u8 = 0x10;
/// Marks a payload with several files (see `package.rs`).
const PACKAGE: u8 = 0x20;
/// Marks contents with smaller photos (see `photos.rs`).
const PHOTOS: u8 = 0x40;
const FLAGS: u8 = PARTIAL | PACKAGE | PHOTOS;
const PART_SIZE: usize = 40;
pub const MAX_PARTS: u32 = 9999;

impl Part {
    fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.set);
        out.extend_from_slice(&self.index.to_be_bytes());
        out.extend_from_slice(&self.count.to_be_bytes());
        out.extend_from_slice(&self.offset.to_be_bytes());
        out.extend_from_slice(&self.total.to_be_bytes());
    }

    fn parse(data: &[u8], size: u64) -> Result<Self> {
        ensure!(data.len() >= PART_SIZE, "invalid file metadata lengths");
        let part = Self {
            set: data[..16].try_into().unwrap(),
            index: u32_at(data, 16),
            count: u32_at(data, 20),
            offset: u64_at(data, 24),
            total: u64_at(data, 32),
        };
        ensure!(
            part.index < part.count
                && part.count <= MAX_PARTS
                && part
                    .offset
                    .checked_add(size)
                    .is_some_and(|end| end <= part.total),
            "invalid numbers of a part"
        );
        Ok(part)
    }
}

pub fn metadata(path: &Path, size: u64, part: Option<&Part>) -> Result<Vec<u8>> {
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or_else(|| anyhow::anyhow!("the input filename must be valid UTF-8"))?;
    ensure!(
        !name.is_empty() && name.len() <= MAX_NAME,
        "invalid filename length"
    );
    ensure!(
        !name.contains(['/', '\\']),
        "filename cannot contain slashes"
    );
    let mut out = vec![0u8; META_SIZE];
    out[..9].copy_from_slice(b"CFMETA01\x01");
    out[12..14].copy_from_slice(&(name.len() as u16).to_be_bytes());
    out[14..22].copy_from_slice(&size.to_be_bytes());
    out.extend_from_slice(name.as_bytes());
    if let Some(part) = part {
        out[8] |= PARTIAL;
        part.write(&mut out);
    }
    Ok(out)
}

/// Says that the contents are a package.
pub fn mark_package(metadata: &mut [u8]) {
    metadata[8] |= PACKAGE;
}

/// Says that there are smaller photos in the contents, which are `size` bytes
/// before they are compressed further.
pub fn mark_photos(metadata: &mut Vec<u8>, size: u64) {
    metadata[8] |= PHOTOS;
    metadata.extend_from_slice(&size.to_be_bytes());
}

/// How the contents of a file are compressed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Method {
    /// Not at all.
    Stored = 1,
    Zstandard = 2,
    /// These are for files of at most `SMALL` bytes.
    Xz = 3,
    Ppmd = 4,
}

impl Method {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stored => "nothing",
            Self::Zstandard => "Zstandard",
            Self::Xz => "XZ",
            Self::Ppmd => "PPMd",
        }
    }
}

/// The largest file that the slow methods are for.
pub const SMALL: u64 = 32 << 20;

/// Says how the contents of the file are compressed.
pub fn mark_compressed(metadata: &mut [u8], method: Method) {
    metadata[8] = metadata[8] & FLAGS | method as u8;
}

/// What is in front of the contents of a file.
#[derive(Debug, PartialEq)]
pub struct Metadata<'a> {
    /// Absent in the oldest videos.
    pub name: Option<&'a str>,
    /// Where the contents start.
    pub offset: usize,
    pub method: Method,
    /// The size of the file, or of this part of it.
    pub original: u64,
    pub part: Option<Part>,
    /// Whether there are several files in it.
    pub package: bool,
    /// The size with smaller photos, which is what `method` compressed.
    pub photos: Option<u64>,
}

impl Metadata<'_> {
    /// The size of the contents after `method` is undone.
    pub fn unpacked(&self) -> u64 {
        self.photos.unwrap_or(self.original)
    }
}

/// Reads the start of a payload of `size` bytes. Called only on the first
/// plaintext chunk; it holds the entire filename.
pub fn parse_metadata(first: &[u8], size: u64) -> Result<Metadata<'_>> {
    if first.len() < META_SIZE || &first[..8] != b"CFMETA01" {
        return Ok(Metadata {
            name: None,
            offset: 0,
            method: Method::Stored,
            original: size,
            part: None,
            package: false,
            photos: None,
        });
    }
    let method = match first[8] & !FLAGS {
        1 => Method::Stored,
        2 => Method::Zstandard,
        3 => Method::Xz,
        4 => Method::Ppmd,
        _ => anyhow::bail!("this video was made with a newer version of file2video"),
    };
    let n = usize::from(u16_at(first, 12));
    let named = META_SIZE + n;
    let partial = first[8] & PARTIAL != 0;
    let known = named + if partial { PART_SIZE } else { 0 };
    let smaller = first[8] & PHOTOS != 0;
    let offset = known + if smaller { 8 } else { 0 };
    let original = u64_at(first, 14);
    ensure!(
        (1..=MAX_NAME).contains(&n) && offset <= first.len(),
        "invalid file metadata lengths"
    );
    let photos = smaller.then(|| u64_at(first, known));
    let unpacked = photos.unwrap_or(original);
    ensure!(
        unpacked <= original
            && (method != Method::Stored || size - offset as u64 == unpacked)
            && (!matches!(method, Method::Xz | Method::Ppmd) || unpacked <= SMALL),
        "invalid file metadata lengths"
    );
    let name = std::str::from_utf8(&first[META_SIZE..named])?;
    ensure!(
        !name.contains(['/', '\\']),
        "invalid path in stored filename"
    );
    let part = partial
        .then(|| Part::parse(&first[named..known], original))
        .transpose()?;
    Ok(Metadata {
        name: Some(name),
        offset,
        method,
        original,
        part,
        package: first[8] & PACKAGE != 0,
        photos,
    })
}

#[cfg(test)]
mod tests {
    use super::{ECC_SIZE, Grid, Layout, parse_transport, transport};

    #[test]
    fn transport_modes_round_trip() {
        let grid = Grid {
            width: 256,
            height: 256,
            block: 1,
        };
        for compact in [false, true] {
            for chroma in [false, true] {
                let parsed =
                    parse_transport(&transport(grid, 64, 285, 4, compact, chroma)).unwrap();
                assert_eq!(parsed.compact, compact);
                assert_eq!(parsed.chroma, chroma && compact);
            }
        }
        assert!(parse_transport(&[0u8; 448]).is_err());
        let header = super::stealth_transport(grid, 64, 285, 4, 40);
        let stealth = parse_transport(&header).unwrap();
        assert_eq!(stealth.symbol_bits, 4);
        assert_eq!(super::transport_vote(&header)[11], 40);
        assert!(stealth.compact);
        let plain = parse_transport(&transport(grid, 64, 285, 4, false, false)).unwrap();
        assert_eq!(plain.symbol_bits, 0);
    }

    #[test]
    fn parts_are_described_and_wrong_numbers_are_refused() {
        let part = super::Part {
            set: [7; 16],
            index: 1,
            count: 3,
            offset: 100,
            total: 250,
        };
        let read = |part: &super::Part| {
            let mut data =
                super::metadata(std::path::Path::new("a/name.bin"), 100, Some(part)).unwrap();
            super::mark_compressed(&mut data, super::Method::Zstandard);
            super::parse_metadata(&data, 5000).map(|read| {
                assert_eq!((read.name, read.offset), (Some("name.bin"), data.len()));
                assert_eq!(read.method, super::Method::Zstandard);
                read.part.unwrap()
            })
        };
        assert_eq!(read(&part).unwrap(), part);
        for wrong in [
            super::Part { index: 3, ..part },
            super::Part {
                offset: 151,
                ..part
            },
            super::Part {
                offset: u64::MAX,
                ..part
            },
        ] {
            assert!(read(&wrong).is_err());
        }
    }

    #[test]
    fn compact_layout_protects_the_ecc_header_in_word_zero() {
        let compact = Layout::compact(1910, 64).unwrap();
        let plain = Layout::new(1910, 64).unwrap();
        assert_eq!(compact.words, plain.words + 1);
        assert_eq!(
            compact.protected,
            ECC_SIZE as u64 + compact.words as u64 * 255
        );
        let header = compact.ecc_header(64);
        assert_eq!(
            Layout::parse(&header, 64, compact.protected, true).unwrap(),
            compact
        );
        assert!(Layout::parse(&header, 64, compact.protected, false).is_err());
        let plain_header = plain.ecc_header(64);
        assert_eq!(
            Layout::parse(&plain_header, 64, plain.protected, false).unwrap(),
            plain
        );
        assert!(Layout::parse(&plain_header, 64, plain.protected, true).is_err());
    }
}
