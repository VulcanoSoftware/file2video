//! The FFmpeg inside this program, so that everything works on a computer
//! without FFmpeg and without internet. Released programs have it; see
//! `build.rs`.
//!
//! An operating system can only start a program from a file, so the first job
//! that needs FFmpeg unpacks it into the cache folder, and later jobs find it
//! there.

use crate::download::{cache_dir, executable, ffmpeg_works, make_folder};
use anyhow::{Context, Result, ensure};
use liblzma::read::XzDecoder;
use liblzma::stream::Stream;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[cfg(bundled)]
const DATA: Option<&[u8]> = Some(include_bytes!(env!("FILE2VIDEO_BUNDLE")));
#[cfg(not(bundled))]
const DATA: Option<&[u8]> = None;

/// Where the FFmpeg of this program is, after unpacking it when that is
/// needed. `None` when this program has none, or when this computer refuses it.
pub fn ffmpeg() -> Option<PathBuf> {
    static PLACE: OnceLock<Option<PathBuf>> = OnceLock::new();
    PLACE.get_or_init(|| find(DATA?)).clone()
}

fn find(data: &[u8]) -> Option<PathBuf> {
    // Some computers do not let people start programs from the cache folder.
    let beside = std::env::current_exe().ok();
    let folders = [
        Some(cache_dir()),
        beside.and_then(|path| Some(path.parent()?.to_owned())),
    ];
    for folder in folders.into_iter().flatten() {
        match install(data, &folder) {
            Ok(ffmpeg) if works(&ffmpeg) => return Some(ffmpeg),
            Ok(ffmpeg) => eprintln!(
                "Warning: this computer does not start the built-in FFmpeg from {}.",
                ffmpeg.display()
            ),
            Err(error) => eprintln!("Warning: could not unpack the built-in FFmpeg: {error:#}"),
        }
    }
    None
}

/// A program that was just written can be busy for a moment: a virus scanner
/// reads it, or another thread was starting a program.
fn works(ffmpeg: &Path) -> bool {
    (0..20).any(|turn| {
        if turn > 0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        ffmpeg_works(ffmpeg)
    })
}

/// Puts the programs in a folder of their own, unless they are there. Every
/// version of FFmpeg has another folder, because an older file2video can be
/// using its own.
fn install(data: &[u8], folder: &Path) -> Result<PathBuf> {
    let (hash, rest) = data.split_first_chunk::<32>().context("it is damaged")?;
    let (sizes, packed) = rest.split_first_chunk::<16>().context("it is damaged")?;
    let (first, second) = sizes.split_at(8);
    let sizes = [first, second].map(|size| size.try_into().map_or(0, u64::from_le_bytes));
    let id: String = hash[..8].iter().map(|byte| format!("{byte:02x}")).collect();
    let folder = folder.join(format!("ffmpeg-{id}"));
    let paths = ["ffmpeg", "ffprobe"].map(|name| folder.join(executable(name)));
    // Files get their name when they are complete, so the size says enough.
    let is_there = |index: usize| {
        fs::metadata(&paths[index]).is_ok_and(|file| file.is_file() && file.len() == sizes[index])
    };
    let [ffmpeg, _] = &paths;
    if is_there(0) && is_there(1) {
        return Ok(ffmpeg.clone());
    }
    eprintln!("Preparing the built-in FFmpeg; this is only needed once.");
    let whole = sizes[0].checked_add(sizes[1]).context("it is damaged")?;
    let mut programs = Vec::new();
    XzDecoder::new_stream(packed, Stream::new_stream_decoder(1 << 28, 0)?)
        .take(whole + 1)
        .read_to_end(&mut programs)?;
    ensure!(
        programs.len() as u64 == whole && Sha256::digest(&programs)[..] == hash[..],
        "it is damaged"
    );
    make_folder(&folder).with_context(|| format!("could not make {}", folder.display()))?;
    let (first, second) = programs.split_at(sizes[0] as usize);
    for (index, program) in [first, second].into_iter().enumerate() {
        if is_there(index) {
            continue;
        }
        let written = write(program, &folder, &paths[index]);
        // Another job may have done the same, and be using it already.
        if !is_there(index) {
            written.with_context(|| format!("could not write {}", paths[index].display()))?;
        }
    }
    Ok(ffmpeg.clone())
}

fn write(program: &[u8], folder: &Path, path: &Path) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(program)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    // Without this, a crash of the computer can leave a file with the right
    // size and nothing in it.
    file.as_file().sync_all()?;
    // Closed first: a program that is open for writing cannot start.
    file.into_temp_path().persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use liblzma::write::XzEncoder;

    fn packed(ffmpeg: &[u8], ffprobe: &[u8]) -> Vec<u8> {
        let both = [ffmpeg, ffprobe].concat();
        let mut data = Sha256::digest(&both).to_vec();
        for program in [ffmpeg, ffprobe] {
            data.extend((program.len() as u64).to_le_bytes());
        }
        let mut xz = XzEncoder::new(data, 1);
        xz.write_all(&both).unwrap();
        xz.finish().unwrap()
    }

    #[test]
    fn programs_are_unpacked_once_and_repaired() {
        let temp = tempfile::tempdir().unwrap();
        let data = packed(b"first program", b"second");
        let ffmpeg = install(&data, temp.path()).unwrap();
        let ffprobe = ffmpeg.with_file_name(executable("ffprobe"));
        let read = || [&ffmpeg, &ffprobe].map(|path| fs::read(path).unwrap());
        assert_eq!(read(), [b"first program".to_vec(), b"second".to_vec()]);
        let made = fs::metadata(&ffmpeg).unwrap().modified().unwrap();
        // One that disappeared or is not complete comes back; the other stays.
        fs::write(&ffprobe, "sec").unwrap();
        assert_eq!(install(&data, temp.path()).unwrap(), ffmpeg);
        fs::remove_file(&ffprobe).unwrap();
        assert_eq!(install(&data, temp.path()).unwrap(), ffmpeg);
        assert_eq!(read(), [b"first program".to_vec(), b"second".to_vec()]);
        assert_eq!(fs::metadata(&ffmpeg).unwrap().modified().unwrap(), made);
        // Another version does not touch this one.
        let newer = install(&packed(b"newer", b"second"), temp.path()).unwrap();
        assert_ne!(newer, ffmpeg);
        assert_eq!(read()[0], b"first program");
        let folder = fs::read_dir(ffmpeg.parent().unwrap()).unwrap();
        assert_eq!(folder.count(), 2);
    }

    #[test]
    fn damaged_programs_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let mut data = packed(b"first program", b"second");
        assert!(install(&data[..20], temp.path()).is_err());
        assert!(install(&data[..data.len() - 20], temp.path()).is_err());
        data[0] ^= 1;
        assert!(install(&data, temp.path()).is_err());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn jobs_can_unpack_at_the_same_time() {
        let temp = tempfile::tempdir().unwrap();
        let data = packed(b"#!/bin/sh\necho version\n", b"second");
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| assert!(works(&install(&data, temp.path()).unwrap())));
            }
        });
    }
}
