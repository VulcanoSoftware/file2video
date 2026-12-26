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
    // Some computers do not let people start programs from the cache folder,
    // or somebody else can change that one.
    #[cfg(unix)]
    // SAFETY: this only asks for a number.
    let name = format!("file2video-{}", unsafe { libc::geteuid() });
    #[cfg(not(unix))]
    let name = "file2video";
    let chosen = std::env::var_os("FILE2VIDEO_CACHE").is_some();
    let beside = std::env::current_exe().ok();
    let beside = beside.and_then(|path| Some(path.parent()?.to_owned()));
    let folders = [
        Some((
            cache_dir(),
            if chosen { Above::Chosen } else { Above::Ours },
        )),
        Some((std::env::temp_dir().join(name), Above::Ours)),
        beside.map(|folder| (folder, Above::Program)),
    ];
    for (folder, above) in folders.into_iter().flatten() {
        match install(data, &folder, above) {
            Ok(programs) if programs.iter().all(|program| works(program)) => {
                let [ffmpeg, _] = programs;
                return Some(ffmpeg);
            }
            Ok(_) => eprintln!(
                "Warning: this computer does not start the built-in FFmpeg from {}.",
                folder.display()
            ),
            Err(error) => eprintln!("Warning: could not unpack the built-in FFmpeg: {error:#}"),
        }
    }
    None
}

/// A program that was just written can be busy for a moment: a virus scanner
/// reads it, or another thread was starting a program.
fn works(program: &Path) -> bool {
    (0..20).any(|turn| {
        if turn > 0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        ffmpeg_works(program)
    })
}

/// The folder in which the one with the programs is made.
#[derive(Clone, Copy)]
enum Above {
    Ours,
    /// By the user, so its rights stay as they are.
    Chosen,
    /// Has this program in it. Who can change that needs no FFmpeg.
    Program,
}

/// What a file must be before it is started.
struct Program {
    path: PathBuf,
    size: u64,
    hash: [u8; 32],
}

impl Program {
    /// Looks at everything in the file. The size alone would also be right for
    /// a file that somebody else put there, or that a disk has damaged.
    fn is_there(&self) -> bool {
        let same = || -> std::io::Result<bool> {
            let mut file = fs::File::open(&self.path)?;
            let about = file.metadata()?;
            #[cfg(unix)]
            if std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o100 == 0 {
                return Ok(false);
            }
            if !about.is_file() || about.len() != self.size {
                return Ok(false);
            }
            let mut hash = Sha256::new();
            let mut part = vec![0; 1 << 18];
            loop {
                match file.read(&mut part)? {
                    0 => return Ok(hash.finalize()[..] == self.hash),
                    size => hash.update(&part[..size]),
                }
            }
        };
        // A pipe would keep this waiting.
        fs::symlink_metadata(&self.path).is_ok_and(|file| file.is_file()) && same().unwrap_or(false)
    }
}

/// Puts the programs in a folder of their own, unless they are there. Every
/// version of FFmpeg has another folder, because an older file2video can be
/// using its own.
fn install(data: &[u8], cache: &Path, above: Above) -> Result<[PathBuf; 2]> {
    let (head, packed) = data.split_first_chunk::<80>().context("it is damaged")?;
    let id: String = Sha256::digest(head)[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let folder = cache.join(format!("ffmpeg-{id}"));
    make_folder(&folder).with_context(|| format!("could not make {}", folder.display()))?;
    ensure_own(&folder, above)?;
    let program = |name, about: &[u8]| {
        let (size, hash) = about.split_at(8);
        Ok::<_, anyhow::Error>(Program {
            path: folder.join(executable(name)),
            size: u64::from_le_bytes(size.try_into()?),
            hash: hash.try_into()?,
        })
    };
    let programs = [
        program("ffmpeg", &head[..40])?,
        program("ffprobe", &head[40..])?,
    ];
    let paths = programs.each_ref().map(|program| program.path.clone());
    let there = std::thread::scope(|scope| {
        let second = scope.spawn(|| programs[1].is_there());
        [programs[0].is_there(), second.join().unwrap_or(false)]
    });
    if there == [true; 2] {
        return Ok(paths);
    }
    eprintln!("Preparing the built-in FFmpeg; this is only needed once.");
    let whole = programs[0].size.checked_add(programs[1].size);
    let whole = whole.context("it is damaged")?;
    let mut both = Vec::new();
    XzDecoder::new_stream(packed, Stream::new_stream_decoder(1 << 28, 0)?)
        .take(whole.saturating_add(1))
        .read_to_end(&mut both)?;
    ensure!(both.len() as u64 == whole, "it is damaged");
    let (first, second) = both.split_at(programs[0].size as usize);
    let contents = [first, second];
    for (program, content) in programs.iter().zip(contents) {
        ensure!(Sha256::digest(content)[..] == program.hash, "it is damaged");
    }
    for ((program, content), there) in programs.iter().zip(contents).zip(there) {
        if there {
            continue;
        }
        let written = write(content, &folder, &program.path);
        // Another job may have done the same, and be using it already.
        if !program.is_there() {
            written.with_context(|| format!("could not write {}", program.path.display()))?;
            anyhow::bail!(
                "{} changed right after it was written",
                program.path.display()
            );
        }
    }
    Ok(paths)
}

/// Nobody else may replace a program between looking at it and starting it.
#[cfg(unix)]
fn ensure_own(folder: &Path, above: Above) -> Result<()> {
    use crate::disk::{ensure_no_link, ensure_only_we_change};
    match above {
        Above::Ours => ensure_only_we_change(crate::parent(folder), true)?,
        Above::Chosen => ensure_only_we_change(crate::parent(folder), false)?,
        Above::Program => {}
    }
    ensure_no_link(folder)?;
    ensure_only_we_change(folder, true)
}

/// Windows keeps the cache in the folder of the user.
#[cfg(not(unix))]
fn ensure_own(folder: &Path, _: Above) -> Result<()> {
    crate::disk::ensure_no_link(folder)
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
        let mut data = Vec::new();
        for program in [ffmpeg, ffprobe] {
            data.extend((program.len() as u64).to_le_bytes());
            data.extend(Sha256::digest(program));
        }
        let mut xz = XzEncoder::new(data, 1);
        xz.write_all(&[ffmpeg, ffprobe].concat()).unwrap();
        xz.finish().unwrap()
    }

    fn unpack(data: &[u8], folder: &Path) -> Result<[PathBuf; 2]> {
        install(data, folder, Above::Ours)
    }

    #[test]
    fn programs_are_unpacked_once_and_repaired() {
        let temp = tempfile::tempdir().unwrap();
        let data = packed(b"first program", b"second");
        let paths = unpack(&data, temp.path()).unwrap();
        let [ffmpeg, ffprobe] = &paths;
        let read = || [ffmpeg, ffprobe].map(|path| fs::read(path).unwrap());
        assert_eq!(read(), [b"first program".to_vec(), b"second".to_vec()]);
        let made = fs::metadata(ffmpeg).unwrap().modified().unwrap();
        // One that is not complete, another program of the same size, and one
        // that disappeared: all come back, and the other one stays.
        for wrong in [Some("sec"), Some("secret"), None] {
            match wrong {
                Some(text) => fs::write(ffprobe, text).unwrap(),
                None => fs::remove_file(ffprobe).unwrap(),
            }
            assert_eq!(unpack(&data, temp.path()).unwrap(), paths);
            assert_eq!(read(), [b"first program".to_vec(), b"second".to_vec()]);
        }
        assert_eq!(fs::metadata(ffmpeg).unwrap().modified().unwrap(), made);
        // Another version does not touch this one.
        let [newer, _] = unpack(&packed(b"newer", b"second"), temp.path()).unwrap();
        assert_ne!(&newer, ffmpeg);
        assert_eq!(read()[0], b"first program");
        let folder = fs::read_dir(ffmpeg.parent().unwrap()).unwrap();
        assert_eq!(folder.count(), 2);
    }

    #[test]
    fn damaged_programs_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let mut data = packed(b"first program", b"second");
        assert!(unpack(&data[..20], temp.path()).is_err());
        assert!(unpack(&data[..data.len() - 20], temp.path()).is_err());
        data[10] ^= 1;
        assert!(unpack(&data, temp.path()).is_err());
        for folder in fs::read_dir(temp.path()).unwrap() {
            let folder = folder.unwrap().path();
            assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_others_can_change_is_not_used() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let data = packed(b"first program", b"second");
        let rights = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let open = |path: &Path| {
            fs::set_permissions(path, fs::Permissions::from_mode(0o777)).unwrap();
        };
        // The user chose this one, so it stays as it is.
        open(temp.path());
        assert!(install(&data, temp.path(), Above::Chosen).is_err());
        assert_eq!(rights(temp.path()), 0o777);
        // These are ours, so they are closed.
        let [ffmpeg, _] = unpack(&data, temp.path()).unwrap();
        assert_eq!(rights(temp.path()), 0o755);
        let folder = ffmpeg.parent().unwrap();
        open(folder);
        unpack(&data, temp.path()).unwrap();
        assert_eq!(rights(folder), 0o755);
        // A program that lost its right to start gets it back.
        fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o644)).unwrap();
        unpack(&data, temp.path()).unwrap();
        assert_eq!(rights(&ffmpeg), 0o755);
        // A link leads to a place that nobody looked at.
        let other = temp.path().join("other");
        fs::rename(folder, &other).unwrap();
        symlink(&other, folder).unwrap();
        assert!(unpack(&data, temp.path()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn jobs_can_unpack_at_the_same_time() {
        let temp = tempfile::tempdir().unwrap();
        let program = b"#!/bin/sh\necho version\n";
        let data = packed(program, program);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let programs = unpack(&data, temp.path()).unwrap();
                    assert!(programs.iter().all(|program| works(program)));
                });
            }
        });
    }
}
