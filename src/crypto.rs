//! AES-256-GCM for a whole file at once (one message, no AAD), without having
//! the file in memory. Crypto primitives are RustCrypto.
use aes::Aes256;
use aes::cipher::{BlockEncrypt, InnerIvInit, KeyInit, StreamCipher};
use anyhow::{Context, Result, bail, ensure};
use ghash::GHash;
use ghash::universal_hash::UniversalHash;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::sync::LazyLock;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::format::{CRYPTO_SIZE, MAX_GCM, MAX_KDF, u16_at, u32_at, u64_at};

const BLOCK: usize = 16;

/// How a password becomes a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kdf {
    /// With the number of rounds. Older versions only know this one.
    Pbkdf2(u32),
    /// Needs much memory for every guess, which makes guessing with graphics
    /// cards expensive.
    Argon2 {
        mebibytes: u16,
        passes: u8,
        lanes: u8,
    },
}

impl Kdf {
    pub const ARGON2: Self = Self::Argon2 {
        mebibytes: 256,
        passes: 3,
        lanes: 4,
    };

    /// Refuses numbers that would keep a computer busy for hours.
    fn check(self) -> Result<Self> {
        match self {
            Self::Pbkdf2(rounds) => {
                ensure!((1..=MAX_KDF).contains(&rounds), "invalid PBKDF2 iterations")
            }
            Self::Argon2 {
                mebibytes,
                passes,
                lanes,
            } => ensure!(
                (1..=2048).contains(&mebibytes)
                    && (1..=32).contains(&passes)
                    && (1..=16).contains(&lanes),
                "invalid Argon2 settings"
            ),
        }
        Ok(self)
    }

    fn bytes(self) -> [u8; 4] {
        match self {
            Self::Pbkdf2(rounds) => rounds.to_be_bytes(),
            Self::Argon2 {
                mebibytes,
                passes,
                lanes,
            } => {
                let [high, low] = mebibytes.to_be_bytes();
                [high, low, passes, lanes]
            }
        }
    }

    /// Makes the key.
    pub fn derive(self, password: &[u8], salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>> {
        let mut key = Zeroizing::new([0u8; 32]);
        match self {
            Self::Pbkdf2(rounds) => {
                pbkdf2::pbkdf2_hmac::<Sha256>(password, salt, rounds, &mut *key);
            }
            Self::Argon2 {
                mebibytes,
                passes,
                lanes,
            } => {
                let failed = |error| anyhow::anyhow!("Argon2: {error}");
                let memory = u32::from(mebibytes) * 1024;
                let settings = argon2::Params::new(memory, passes.into(), lanes.into(), Some(32))
                    .map_err(failed)?;
                argon2::Argon2::new(
                    argon2::Algorithm::Argon2id,
                    argon2::Version::V0x13,
                    settings,
                )
                .hash_password_into(password, salt, &mut *key)
                .map_err(failed)?;
            }
        }
        Ok(key)
    }
}

impl std::fmt::Display for Kdf {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Pbkdf2(rounds) => write!(
                f,
                "{} rounds of PBKDF2",
                crate::details::count(u64::from(*rounds))
            ),
            Self::Argon2 {
                mebibytes, passes, ..
            } => write!(
                f,
                "{mebibytes} MB of memory and {passes} rounds of Argon2id"
            ),
        }
    }
}

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|error| anyhow::anyhow!("random numbers: {error}"))?;
    Ok(out)
}

/// What turns the password into the encryption of one video.
pub struct Lock {
    pub kdf: Kdf,
    salt: [u8; 16],
    nonce: [u8; 12],
}

pub struct Header {
    /// Absent for `--no-password` videos, which only have a checksum.
    pub lock: Option<Lock>,
    pub size: u64,
    pub tag: [u8; 16],
    pub hash: [u8; 32],
    /// True when an unencrypted payload was turned into noise with a public
    /// key; false for the older videos that store it as is.
    pub scrambled: bool,
}

impl Header {
    pub fn new(kdf: Kdf, size: u64) -> Result<Self> {
        ensure!(size <= MAX_GCM, "file exceeds the AES-GCM size limit");
        Ok(Self {
            lock: Some(Lock {
                kdf: kdf.check()?,
                salt: random()?,
                nonce: random()?,
            }),
            size,
            tag: [0; 16],
            hash: [0; 32],
            scrambled: false,
        })
    }

    /// Builds the unencrypted header: same shape and size as the encrypted
    /// one, so both formats use identical video layouts at any given size.
    /// The hash is filled in once the whole plaintext has been staged.
    pub fn plain(size: u64) -> Result<Self> {
        ensure!(size <= MAX_GCM, "file exceeds the AES-GCM size limit");
        Ok(Self {
            lock: None,
            size,
            tag: [0; 16],
            hash: [0; 32],
            scrambled: true,
        })
    }

    /// Whether the video has a password.
    pub fn sealed(&self) -> bool {
        self.lock.is_some()
    }

    pub fn bytes(&self) -> [u8; CRYPTO_SIZE] {
        let mut out = [0u8; CRYPTO_SIZE];
        out[..9].copy_from_slice(
            match (self.lock.as_ref().map(|lock| lock.kdf), self.scrambled) {
                (Some(Kdf::Pbkdf2(_)), _) => b"CFVLT001\x01",
                (Some(Kdf::Argon2 { .. }), _) => b"CFVLT001\x03",
                (None, true) => b"CFVLT001\x02",
                (None, false) => b"CFVLT001\x00",
            },
        );
        // These stay zero without a password.
        if let Some(lock) = &self.lock {
            out[12..16].copy_from_slice(&lock.kdf.bytes());
            out[16..32].copy_from_slice(&lock.salt);
            out[32..44].copy_from_slice(&lock.nonce);
        }
        out[44..60].copy_from_slice(&self.tag);
        out[60..68].copy_from_slice(&self.size.to_be_bytes());
        out[68..100].copy_from_slice(&self.hash);
        out
    }

    pub fn parse(bytes: &[u8; CRYPTO_SIZE], size: u64) -> Result<Self> {
        let (sealed, scrambled) = match &bytes[..9] {
            b"CFVLT001\x01" | b"CFVLT001\x03" => (true, false),
            b"CFVLT001\x02" => (false, true),
            b"CFVLT001\x00" => (false, false),
            _ => bail!("invalid encryption header"),
        };
        let kdf = || match bytes[8] {
            3 => Kdf::Argon2 {
                mebibytes: u16_at(bytes, 12),
                passes: bytes[14],
                lanes: bytes[15],
            },
            _ => Kdf::Pbkdf2(u32_at(bytes, 12)),
        };
        let lock = match sealed {
            true => Some(Lock {
                kdf: kdf().check()?,
                salt: bytes[16..32].try_into().unwrap(),
                nonce: bytes[32..44].try_into().unwrap(),
            }),
            false => None,
        };
        ensure!(
            size <= MAX_GCM && u64_at(bytes, 60) == size,
            "invalid ciphertext length"
        );
        Ok(Self {
            lock,
            size,
            tag: bytes[44..60].try_into().unwrap(),
            hash: bytes[68..100].try_into().unwrap(),
            scrambled,
        })
    }
}

pub fn password_bytes(password: &str) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(!password.is_empty(), "password cannot be empty");
    let mut bytes = Zeroizing::new(Vec::with_capacity(password.len()));
    for ch in password.chars() {
        // Passwords are encoded as Latin-1 bytes, not UTF-8.
        match u8::try_from(u32::from(ch)) {
            Ok(byte) => bytes.push(byte),
            Err(_) => bail!("passwords must use only Latin-1 characters"),
        }
    }
    Ok(bytes)
}

/// Not a secret: the seed of the noise over `--no-password` payloads. Video
/// encoders damage flat areas between noise beyond repair, so runs of
/// equal bytes (programs, disk images) must look like noise as well.
static NOISE_SEED: LazyLock<[u8; 32]> = LazyLock::new(|| {
    let text = include_str!("noise.hex").as_bytes();
    let digit = |place: usize| {
        let shown = char::from(text[place]);
        let value = (0..16).position(|value| char::from_digit(value, 16) == Some(shown));
        value.expect("noise.hex has 64 digits") as u8
    };
    std::array::from_fn(|index| digit(2 * index) << 4 | digit(2 * index + 1))
});
/// Bytes that one thread encrypts at once.
const PART: usize = 128 * 1024;
/// Bytes that are processed at once. A multiple of the cipher's blocks.
pub const CHUNK: usize = 4 << 20;

/// AES in counter mode, which can start anywhere in the file.
struct Cipher {
    aes: Aes256,
    start: [u8; BLOCK],
}

impl Cipher {
    /// Encrypts or decrypts `data`, which starts at byte `offset`.
    fn apply(&self, offset: u64, data: &mut [u8]) {
        let first = u32::from_be_bytes(self.start[12..].try_into().expect("four bytes"));
        data.par_chunks_mut(PART)
            .enumerate()
            .for_each(|(index, data)| {
                let block = (offset + (index * PART) as u64) / BLOCK as u64;
                let mut counter = self.start;
                counter[12..].copy_from_slice(&first.wrapping_add(block as u32).to_be_bytes());
                let core = ctr::CtrCore::inner_iv_init(self.aes.clone(), (&counter).into());
                ctr::Ctr32BE::from_core(core).apply_keystream(data);
            });
    }
}

/// Calculates the GCM tag from the ciphertext.
struct Tag {
    ghash: GHash,
    mask: [u8; BLOCK],
    size: u64,
}

impl Tag {
    fn finish(mut self) -> [u8; BLOCK] {
        let mut lengths = [0u8; BLOCK];
        lengths[8..].copy_from_slice(&(self.size * 8).to_be_bytes());
        self.ghash.update_padded(&lengths);
        for (mask, g) in self.mask.iter_mut().zip(self.ghash.finalize()) {
            *mask ^= g;
        }
        self.mask
    }
}

/// Everything that happens to the bytes of a file, in parts that can work at
/// the same time.
struct Work {
    /// Absent for the oldest videos without a password, which are stored as is.
    cipher: Option<Cipher>,
    /// Only with a password.
    tag: Option<Tag>,
    /// Of the original bytes.
    digest: Sha256,
}

impl Work {
    /// `password` is only used when the header says that there is one.
    fn new(header: &Header, password: Option<&[u8]>) -> Result<Self> {
        if let Some(lock) = &header.lock {
            let password = password.context("this video needs a password")?;
            let key = lock.kdf.derive(password, &lock.salt)?;
            return Ok(Self::with_key(lock.nonce, header.size, &key));
        }
        Ok(Self {
            cipher: header.scrambled.then(|| Cipher {
                aes: Aes256::new((&*NOISE_SEED).into()),
                start: [0; BLOCK],
            }),
            tag: None,
            digest: Sha256::new(),
        })
    }

    fn with_key(nonce: [u8; 12], size: u64, key: &[u8; 32]) -> Self {
        let aes = Aes256::new(key.into());
        // The key of the tag is an encrypted block of zeros.
        let mut hash_key = ghash::Key::default();
        aes.encrypt_block(&mut hash_key);
        let mut start = [0u8; BLOCK];
        start[..12].copy_from_slice(&nonce);
        start[15] = 1; // J0 for the 96-bit nonce.
        let mut mask = start;
        aes.encrypt_block((&mut mask).into());
        start[15] = 2; // First message block uses inc32(J0).
        Self {
            cipher: Some(Cipher { aes, start }),
            tag: Some(Tag {
                ghash: GHash::new(&hash_key),
                mask,
                size,
            }),
            digest: Sha256::new(),
        }
    }

    fn finish(self) -> ([u8; BLOCK], [u8; 32]) {
        (
            self.tag.map_or([0; BLOCK], Tag::finish),
            self.digest.finalize().into(),
        )
    }
}

/// Runs three things at the same time.
///
/// `a` may wait for other threads, so it stays on this one. As a task for the
/// shared threads it could be picked up by one that is halfway through the work
/// that `a` waits for, and then nothing would ever move again.
fn together<A: Send, B: Send, C: Send>(
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
    c: impl FnOnce() -> C + Send,
) -> (A, B, C) {
    let (mut second, mut third) = (None, None);
    let first = rayon::in_place_scope(|scope| {
        scope.spawn(|_| second = Some(b()));
        scope.spawn(|_| third = Some(c()));
        a()
    });
    let done = "a task of the scope did not run";
    (first, second.expect(done), third.expect(done))
}

/// Reads a file as what is stored in the video: room for the header, and then
/// the encrypted or scrambled bytes. The header is only known at the end.
pub struct Sealer<R> {
    source: R,
    header: Header,
    work: Work,
    /// Bytes that must still be read.
    left: u64,
    /// The place in the file of `current`.
    offset: u64,
    next: Zeroizing<Vec<u8>>,
    current: Zeroizing<Vec<u8>>,
    sealed: Vec<u8>,
    /// Sealed bytes that the tag does not contain yet.
    previous: Vec<u8>,
    pos: usize,
    /// Bytes of the header that were given.
    head: usize,
}

impl<R: Read + Send> Sealer<R> {
    /// `password` comes with the way to make a key of it.
    pub fn new(source: R, size: u64, password: Option<(&[u8], Kdf)>) -> Result<Self> {
        let header = match password {
            Some((_, kdf)) => Header::new(kdf, size)?,
            None => Header::plain(size)?,
        };
        Self::with(source, header, password.map(|(password, _)| password))
    }

    /// Gives exactly the same bytes as an earlier job. This is only safe for
    /// the same file, so the caller must compare the headers afterwards.
    pub fn again(
        source: R,
        size: u64,
        password: Option<&[u8]>,
        bytes: &[u8; CRYPTO_SIZE],
    ) -> Result<Self> {
        let header = Header::parse(bytes, size)?;
        ensure!(
            header.sealed() == password.is_some(),
            "an earlier job for this video {} a password",
            if header.sealed() {
                "had"
            } else {
                "did not have"
            }
        );
        Self::with(source, header, password)
    }

    fn with(source: R, header: Header, password: Option<&[u8]>) -> Result<Self> {
        let size = header.size;
        let work = Work::new(&header, password)?;
        let mut sealer = Self {
            source,
            header,
            work,
            left: size,
            offset: 0,
            next: Zeroizing::default(),
            current: Zeroizing::default(),
            sealed: Vec::new(),
            previous: Vec::new(),
            pos: 0,
            head: 0,
        };
        fill(&mut sealer.source, &mut sealer.left, &mut sealer.next)?;
        Ok(sealer)
    }

    fn advance(&mut self) -> io::Result<()> {
        crate::worker::check()?;
        self.offset += self.current.len() as u64;
        std::mem::swap(&mut self.current, &mut self.next);
        std::mem::swap(&mut self.sealed, &mut self.previous);
        self.pos = 0;
        let Self {
            source,
            left,
            next,
            current,
            sealed,
            previous,
            work:
                Work {
                    cipher,
                    tag,
                    digest,
                },
            offset,
            ..
        } = self;
        let (read, (), ()) = together(
            || fill(source, left, next),
            || {
                rayon::join(
                    || digest.update(current.as_slice()),
                    || {
                        sealed.clear();
                        sealed.extend_from_slice(current);
                        if let Some(cipher) = cipher {
                            cipher.apply(*offset, sealed);
                        }
                    },
                );
            },
            || {
                if let Some(tag) = tag {
                    tag.ghash.update_padded(previous);
                }
            },
        );
        read
    }

    /// The header, after everything was read.
    pub fn finish(mut self) -> Result<Header> {
        ensure!(
            self.left == 0 && self.next.is_empty() && self.pos == self.sealed.len(),
            "internal error: the file was not read completely"
        );
        ensure!(
            self.source.read(&mut [0])? == 0,
            "input file grew while encoding"
        );
        if let Some(tag) = &mut self.work.tag {
            tag.ghash.update_padded(&self.sealed);
        }
        (self.header.tag, self.header.hash) = self.work.finish();
        Ok(self.header)
    }
}

/// Reads the next chunk, which is empty at the end.
fn fill(source: &mut impl Read, left: &mut u64, chunk: &mut Vec<u8>) -> io::Result<()> {
    let count = (*left).min(CHUNK as u64);
    chunk.resize(count as usize, 0);
    source.read_exact(chunk).map_err(|error| {
        let text = format!("could not read input file (it may have shrunk): {error}");
        io::Error::new(error.kind(), text)
    })?;
    *left -= count;
    Ok(())
}

impl<R: Read + Send> Read for Sealer<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.head < CRYPTO_SIZE {
            let count = out.len().min(CRYPTO_SIZE - self.head);
            out[..count].fill(0);
            self.head += count;
            return Ok(count);
        }
        if self.pos == self.sealed.len() {
            if self.next.is_empty() || out.is_empty() {
                return Ok(0);
            }
            self.advance()?;
        }
        let count = out.len().min(self.sealed.len() - self.pos);
        out[..count].copy_from_slice(&self.sealed[self.pos..][..count]);
        self.pos += count;
        Ok(count)
    }
}

/// Gives the original bytes of a file before anything checked them.
pub struct Peek(Work);

impl Peek {
    pub fn new(header: &Header, password: Option<&[u8]>) -> Result<Self> {
        Ok(Self(Work::new(header, password)?))
    }

    /// `data` is how the bytes at `offset` are in the video.
    pub fn at(&self, offset: u64, data: &mut [u8]) {
        if let Some(cipher) = &self.0.cipher {
            cipher.apply(offset, data);
        }
    }
}

/// Gives the original bytes of a video to `write` and checks them. Only when
/// this succeeds, the bytes can be trusted.
pub fn unseal(
    header: &Header,
    password: Option<&[u8]>,
    mut read: impl FnMut(&mut [u8]) -> Result<()> + Send,
    mut write: impl FnMut(&[u8]) -> Result<()> + Send,
) -> Result<()> {
    let mut work = Work::new(header, password)?;
    let mut left = header.size;
    let mut offset = 0;
    let mut chunks: [Zeroizing<Vec<u8>>; 3] = Default::default();
    // The three newest chunks are read, decrypted and written together.
    let mut busy = true;
    while busy {
        crate::worker::check()?;
        let [next, current, last] = &mut chunks;
        let Work {
            cipher,
            tag,
            digest,
        } = &mut work;
        let count = left.min(CHUNK as u64) as usize;
        let (got, (), (wrote, ())) = together(
            || {
                next.resize(count, 0);
                read(next)
            },
            || {
                if let Some(tag) = tag {
                    tag.ghash.update_padded(current);
                }
                if let Some(cipher) = cipher {
                    cipher.apply(offset, current);
                }
            },
            || rayon::join(|| write(last), || digest.update(last.as_slice())),
        );
        got?;
        wrote?;
        left -= count as u64;
        offset += chunks[1].len() as u64;
        chunks.rotate_right(1);
        busy = left > 0 || !chunks[1].is_empty() || !chunks[2].is_empty();
    }
    let (tag, hash) = work.finish();
    let genuine = bool::from(tag.ct_eq(&header.tag) & hash.ct_eq(&header.hash));
    if header.sealed() {
        ensure!(
            genuine,
            "authentication failed: wrong password or damaged video"
        );
    } else {
        ensure!(header.tag == [0; 16], "invalid unencrypted header");
        ensure!(genuine, "integrity check failed: damaged video");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes_gcm::{Aes256Gcm, aead::AeadInPlace};

    #[test]
    fn plain_headers_round_trip_and_keep_the_same_shape() -> Result<()> {
        let mut header = Header::plain(12321)?;
        header.hash = [7; 32];
        let bytes = header.bytes();
        assert_eq!(&bytes[..8], b"CFVLT001");
        assert_eq!(bytes[8], 2);
        let parsed = Header::parse(&bytes, 12321)?;
        assert!(!parsed.sealed() && parsed.scrambled);
        // Videos from before the scrambling stay readable.
        header.scrambled = false;
        let old = Header::parse(&header.bytes(), 12321)?;
        assert!(!old.sealed() && !old.scrambled);
        assert_eq!(parsed.size, 12321);
        assert_eq!(parsed.hash, [7; 32]);
        // The encrypted magic and any other lead-in stay valid only as-is.
        let sealed = Header::new(Kdf::Pbkdf2(MAX_KDF), 12321)?;
        assert_eq!(&sealed.bytes()[..8], b"CFVLT001");
        assert_eq!(sealed.bytes()[8], 1);
        let mut damaged = sealed.bytes();
        damaged[8] = 9;
        assert!(Header::parse(&damaged, 12321).is_err());
        Ok(())
    }

    /// A password, and another one.
    fn passwords() -> Result<[[u8; 16]; 2]> {
        Ok([random()?, random()?])
    }

    #[test]
    fn the_noise_never_changes() {
        // Older videos cannot be read with another seed.
        assert_eq!(&*NOISE_SEED, b"file2video: public scramble key.");
    }

    /// Seals and unseals, and gives the header with the stored bytes.
    fn round_trip(plain: &[u8], password: Option<(&[u8], Kdf)>) -> Result<(Header, Vec<u8>)> {
        let mut sealer = Sealer::new(plain, plain.len() as u64, password)?;
        let mut stored = Vec::new();
        sealer.read_to_end(&mut stored)?;
        let header = sealer.finish()?;
        let stored = stored.split_off(CRYPTO_SIZE);
        let restored = restore(&header, &stored, password.map(|(password, _)| password))?;
        assert!(restored == plain);
        Ok((header, stored))
    }

    fn restore(header: &Header, mut stored: &[u8], password: Option<&[u8]>) -> Result<Vec<u8>> {
        let mut restored = Vec::new();
        let read = |out: &mut [u8]| Ok(stored.read_exact(out)?);
        unseal(header, password, read, |data| {
            restored.extend_from_slice(data);
            Ok(())
        })?;
        Ok(restored)
    }

    #[test]
    fn files_without_a_password_are_scrambled_and_checked() -> Result<()> {
        let (mut header, mut stored) = round_trip(&vec![0; 640_000], None)?;
        // Zeros must become noise: about 1 in 256 bytes stays zero.
        assert!(stored.iter().filter(|&&byte| byte == 0).count() < 4000);
        // The same noise as one thread makes, which older videos contain.
        let mut expected = vec![0; 640_000];
        let aes = Aes256::new((&*NOISE_SEED).into());
        ctr::Ctr32BE::from_core(ctr::CtrCore::inner_iv_init(aes, (&[0; BLOCK]).into()))
            .apply_keystream(&mut expected);
        assert!(stored == expected);
        // One flipped byte must fail the integrity check.
        stored[123] ^= 1;
        assert!(restore(&header, &stored, None).is_err());
        // The oldest videos contain the bytes as they are.
        header.scrambled = false;
        assert!(restore(&header, &vec![0; 640_000], None)? == vec![0; 640_000]);
        Ok(())
    }

    #[test]
    fn matches_reference_for_every_kind_of_size() -> Result<()> {
        let whole = CHUNK as i32;
        for n in [
            0,
            1,
            15,
            16,
            17,
            1025,
            65537,
            whole - 1,
            whole,
            2 * whole + 7,
        ] {
            let plain: Vec<u8> = (0..n).map(|i| (i * 113) as u8).collect();
            let [password, wrong] = passwords()?;
            let (header, stored) = round_trip(&plain, Some((&password, Kdf::Pbkdf2(2))))?;
            let lock = header.lock.as_ref().unwrap();
            let key = pbkdf2::pbkdf2_hmac_array::<Sha256, 32>(&password, &lock.salt, 2);
            let mut expected = plain.clone();
            let tag = Aes256Gcm::new((&key).into())
                .encrypt_in_place_detached((&lock.nonce).into(), b"", &mut expected)
                .unwrap();
            assert!(stored == expected);
            assert_eq!(header.tag.as_slice(), tag.as_slice());
            assert_eq!(header.hash.as_slice(), Sha256::digest(&plain).as_slice());
            assert!(restore(&header, &stored, Some(&wrong)).is_err());
            assert!(restore(&header, &stored, None).is_err());
        }
        Ok(())
    }

    #[test]
    fn argon2_passwords_are_checked_and_the_costs_are_limited() -> Result<()> {
        let kdf = Kdf::Argon2 {
            mebibytes: 1,
            passes: 2,
            lanes: 2,
        };
        let [password, wrong] = passwords()?;
        let (header, stored) = round_trip(b"hello", Some((&password, kdf)))?;
        assert!(restore(&header, &stored, Some(&wrong)).is_err());
        let bytes = header.bytes();
        assert_eq!(bytes[8], 3);
        let parsed = Header::parse(&bytes, 5)?;
        assert_eq!(parsed.lock.as_ref().unwrap().kdf, kdf);
        assert_eq!(restore(&parsed, &stored, Some(&password))?, b"hello");
        for (at, value) in [(12, 255), (14, 0), (14, 99), (15, 0), (15, 99)] {
            let mut wrong = bytes;
            wrong[at] = value;
            assert!(Header::parse(&wrong, 5).is_err());
        }
        assert!(Kdf::ARGON2.check().is_ok());
        Ok(())
    }

    #[test]
    fn a_file_that_changes_while_it_is_read_is_noticed() -> Result<()> {
        assert!(Sealer::new(&[0; 9][..], 10, None).is_err());
        let mut sealer = Sealer::new(&[0; 11][..], 10, None)?;
        sealer.read_to_end(&mut Vec::new())?;
        assert!(sealer.finish().is_err());
        Ok(())
    }
}
