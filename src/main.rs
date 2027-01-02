// These replace the standard macros in the whole crate, so that every message
// also reaches the log (see `log.rs`). They must come before the modules.
macro_rules! eprintln {
    ($($text:tt)*) => { $crate::log::stderr(format_args!($($text)*)) };
}
macro_rules! println {
    ($($text:tt)*) => { $crate::log::stdout(format_args!($($text)*)) };
}

mod ask;
mod avc;
mod bundle;
mod calibrate;
#[cfg(all(test, unix))]
#[path = "../tests/common/mod.rs"]
mod common;
mod config;
mod crypto;
mod details;
mod diag;
mod direct;
mod disk;
mod download;
mod driver;
mod ecc;
mod extend;
mod fetch;
mod format;
mod gentle;
mod gui;
mod journal;
mod lattice;
mod ldpc;
#[cfg(target_os = "linux")]
mod linux;
mod log;
mod look;
mod mp4;
mod odysee;
mod online;
mod overlay;
mod package;
mod parts;
mod payload;
mod photos;
mod play;
mod preview;
mod processing;
mod report;
mod rights;
mod rumble;
mod scenery;
mod sections;
mod sites;
mod space;
mod stealth;
mod turn;
mod uploads;
mod video;
mod vk;
mod vp9;
mod web;
mod worker;
mod youtube;

use calibrate::{Calibration, Target};
use config::{Config, Profile};
use details::Group;
use journal::Journal;
use video::speed;

use anyhow::{Context, Result, bail, ensure};
use clap::{ArgGroup, Args, Parser, Subcommand};
use crypto::Kdf;
use format::{CRYPTO_SIZE, ECC_SIZE, Grid, Layout, MAX_KDF, TRANSPORT_SIZE, video_dimension};
use parts::Split;
use payload::{Effort, Original, Payload, Restorer, Source, Target as Destination, file_size};
use sha2::{Digest, Sha256};
use sites::{Site, Sites, To, Visible};
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use tempfile::NamedTempFile;
use turn::Turn;
use zeroize::Zeroizing;

/// The window recognises this message.
const PASSWORD_NEEDED: &str = "this video is protected with a password";
const CHUNK: usize = 256 * 1024;
const CALIBRATION_PAYLOAD_MIB: u64 = 8;
const MODES: [(&str, bool, bool); 4] = [
    ("base", false, false),
    ("intra", true, false),
    ("chroma", false, true),
    ("intra+chroma", true, true),
];

/// Slices of shared context every operation receives from `run`.
struct Ctx<'a> {
    config: &'a Config,
    calibration: &'a Path,
    quiet: bool,
}

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Operation,
    /// FFmpeg executable (default: PATH).
    #[arg(long, global = true, value_name = "PATH")]
    ffmpeg: Option<PathBuf>,
    /// ffprobe executable (default: next to FFmpeg or on PATH).
    #[arg(long, global = true, value_name = "PATH")]
    ffprobe: Option<PathBuf>,
    /// Thread limit for each of the Rust ECC pool and FFmpeg (default: 0 = automatic).
    #[arg(long, global = true, value_name = "N")]
    threads: Option<usize>,
    /// Hardware encoder for the video (auto/off/amf/nvenc/qsv/vaapi/video-toolbox).
    #[arg(long, global = true, value_enum, value_name = "NAME")]
    gpu: Option<video::Gpu>,
    /// Configuration file with extra defaults (default: file2video.conf in the working directory).
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Calibration database (default: file2video-calibration.conf in the working directory).
    #[arg(long, global = true, value_name = "PATH")]
    calibration: Option<PathBuf>,
    /// Do not download FFmpeg or look for drivers; the drivers command only
    /// tells what works. The released programs have
    /// FFmpeg inside, and only download another one for some GPUs on Linux.
    #[arg(long, global = true)]
    no_download: bool,
    /// Leave most of the computer to other programs: half of the processor
    /// threads (unless --threads is given), and the lowest priority.
    #[arg(long, global = true)]
    gentle: bool,
    /// Write the result as one JSON object to the standard output, for scripts.
    #[arg(long, global = true)]
    json: bool,
    /// Also write everything to a text file (default: file2video-log.txt in
    /// the working directory; choose another file with --log=PATH).
    #[arg(
        long,
        global = true,
        value_name = "PATH",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = log::FILE_NAME
    )]
    log: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Operation {
    /// Turn a file into an error-corrected H.264/MP4 video
    /// (password-encrypted by default; see --no-password).
    #[command(group(ArgGroup::new("several").args(["split", "youtube", "odysee", "vk", "rumble", "site"]).multiple(true)))]
    Encode {
        /// The file, or a folder, or several files and folders that go into
        /// one video together.
        #[arg(required = true, value_name = "INPUT")]
        inputs: Vec<PathBuf>,
        output: PathBuf,
        /// Store the file without a password: skip encryption and keep only
        /// a SHA-256 integrity check (anyone who downloads the video can
        /// read the file).
        #[arg(long, conflicts_with_all = ["password", "password_file"])]
        no_password: bool,
        #[command(flatten)]
        password: Password,
        #[command(flatten)]
        settings: Encoding,
        /// Make a video that survives websites which compress it again, such
        /// as YouTube. It is long and holds much less per second. Works with
        /// and without --stealth.
        #[arg(long, conflicts_with_all = ["stealth_block", "stealth_dense", "stealth_gaps", "chroma", "intra"])]
        online: bool,
        /// Hide the data as a faint differential-luma layer over this
        /// background video; decoding is blind and does not need it again
        /// (see the README, "Stealth mode"). "fire", "rain", "snow" and
        /// "aurora" are backgrounds that file2video makes itself.
        #[arg(long, value_name = "VIDEO_PATH")]
        stealth: Option<PathBuf>,
        /// Use the older stealth layer of block pairs, with this block size
        /// in pixels (even, 2-16). It is several times larger and slower
        /// than the default layer.
        #[arg(long, value_name = "PIXELS", value_parser = clap::value_parser!(u16).range(2..=16))]
        stealth_block: Option<u16>,
        /// Stealth data layer visibility (luma levels, 5-50, default 25).
        /// Higher values make the layer easier to see, but it survives a
        /// stronger second compression.
        #[arg(long, value_name = "LUMA", value_parser = clap::value_parser!(u16).range(5..=50))]
        stealth_intensity: Option<u16>,
        /// Store as much data as possible: a smaller and faster video, usually
        /// 10 to 20% larger than the file, but only for videos that are not
        /// compressed again. Together with --stealth-block, --intra or a GPU
        /// encoder it means sixteen levels per block pair instead.
        #[arg(long)]
        stealth_dense: bool,
        /// With --stealth-dense --h264: leave every eighth frame without data.
        /// That makes the video smaller over most calm backgrounds, but the
        /// noise visibly flickers.
        #[arg(long)]
        stealth_gaps: bool,
        /// Leave the looping background's audio out of the output instead of
        /// muxing it as AAC (default: keep it in sync with the video).
        #[arg(long)]
        stealth_no_audio: bool,
        /// Spread the file over several videos, each with at most this much of
        /// it: a size such as 500MB or 4GB, or a website such as "youtube" for
        /// the longest and largest video that it accepts (see --site). Give the
        /// same command again to continue after an interruption.
        #[arg(long, value_name = "SIZE")]
        split: Option<Split>,
        /// When a job with --split continues and videos that it made earlier
        /// are gone: "moved" when you put them somewhere else, or "again" to
        /// make them once more. Without this, the job does not end well. For
        /// some of the parts, give their numbers: moved:1,3-5.
        #[arg(long, value_name = "WHAT", requires = "several")]
        missing: Option<parts::Missing>,
        /// Read the finished video back and compare it with the file, so that
        /// the file can be deleted safely.
        #[arg(long)]
        verify: bool,
        /// OUTPUT is a video that exists: put these files in it too. A new
        /// video with everything is made and read back, and only then it takes
        /// the place of the old one.
        #[arg(long, conflicts_with_all = ["split", "preview"])]
        add: bool,
        /// Upload the video to YouTube while it is being made, and give the
        /// link. This turns on --online and --split youtube. Connect your
        /// account once with "file2video youtube connect". Without a choice,
        /// only people with the link can see the video.
        #[arg(
            long,
            value_enum,
            value_name = "WHO",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "unlisted",
            conflicts_with_all = ["add", "preview", "stealth_block", "stealth_dense", "stealth_gaps", "chroma", "intra"]
        )]
        youtube: Option<youtube::Privacy>,
        /// Upload the video to Odysee when it is ready, and give the link.
        /// Odysee does not compress it again, so any kind of video is good.
        /// Connect your account once with "file2video odysee connect". Without
        /// a choice, only people with the link can see the video.
        #[arg(
            long,
            value_enum,
            value_name = "WHO",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "unlisted",
            conflicts_with_all = ["add", "preview"]
        )]
        odysee: Option<Visible>,
        /// Upload the video to VK Video when it is ready, and give the link.
        /// This turns on --online and --split vk. Connect your account once
        /// with "file2video vk connect". Without a choice, only people with
        /// the link can see the video.
        #[arg(
            long,
            value_enum,
            value_name = "WHO",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "unlisted",
            conflicts_with_all = ["add", "preview"]
        )]
        vk: Option<Visible>,
        /// Upload the video to Rumble when it is ready, and give the link.
        /// Everybody can see it there, with the name of the file. This turns
        /// on --online and --split rumble. Give your key from Rumble once with
        /// "file2video rumble connect".
        #[arg(long, conflicts_with_all = ["add", "preview"])]
        rumble: bool,
        /// Make videos that this website accepts, which you upload yourself.
        /// This turns on --online (not for odysee, which does not compress
        /// videos) and spreads a large file over several videos. All options
        /// for websites work together, and this one also takes a list:
        /// --site rutube,bilibili.
        #[arg(long, value_enum, value_name = "WEBSITE", value_delimiter = ',', conflicts_with_all = ["add", "preview"])]
        site: Vec<Site>,
        /// Only write a picture with a piece of the background, without and
        /// with the data (used by the window).
        #[arg(long, hide = true, requires = "stealth", conflicts_with_all = ["split", "verify"])]
        preview: bool,
    },
    /// Recover and authenticate an original file from an MP4 video.
    Decode {
        /// The video, or a link to it on YouTube, Odysee, Rumble, VK Video,
        /// Rutube, Bilibili or Niconico. For a file in several
        /// videos: one of them when they are in the same folder and kept their
        /// names, or all of them in any order, or a folder with videos.
        #[arg(required = true, value_name = "INPUT")]
        inputs: Vec<PathBuf>,
        output: PathBuf,
        #[command(flatten)]
        password: Password,
        /// Of a video with several files, restore only this file or folder. Use
        /// it more than once for more of them; the info command shows the names.
        #[arg(long, value_name = "PATH")]
        only: Vec<String>,
        /// Restore the original filename in the specified directory (or the output's parent).
        #[arg(long)]
        restore_name: bool,
        /// The browser in which you are logged in, for videos that a website
        /// only shows to people it knows. Its login goes to yt-dlp, and to that
        /// website.
        #[arg(long, value_enum, value_name = "BROWSER")]
        login_from: Option<sites::Browser>,
        /// Do not wait until YouTube is ready with a new video. Smaller versions
        /// have often lost the file.
        #[arg(long)]
        no_wait: bool,
        /// Override resolution detection (requires --height).
        #[arg(long, requires = "height")]
        width: Option<usize>,
        /// Override resolution detection (requires --width).
        #[arg(long, requires = "width")]
        height: Option<usize>,
        /// Override block-size detection.
        #[arg(long)]
        block_size: Option<usize>,
    },
    /// Show the files of a video, read-only, until you close it. On Windows
    /// they get a drive letter, elsewhere a folder. They are unpacked in the
    /// cache folder in the meantime, and removed afterwards.
    Open {
        /// The video or its link on a website, or all videos of a file in
        /// several videos.
        #[arg(required = true, value_name = "INPUT")]
        inputs: Vec<PathBuf>,
        #[command(flatten)]
        password: Password,
        /// The browser in which you are logged in, for videos that a website
        /// only shows to people it knows. Its login goes to yt-dlp, and to that
        /// website.
        #[arg(long, value_enum, value_name = "BROWSER")]
        login_from: Option<sites::Browser>,
        /// Do not wait until YouTube is ready with a new video. Smaller versions
        /// have often lost the file.
        #[arg(long)]
        no_wait: bool,
    },
    /// Check that a video can be restored, without writing the file.
    Verify {
        /// The video or its link on a website, or several.
        #[arg(required = true, value_name = "INPUT")]
        inputs: Vec<PathBuf>,
        /// Also compare every byte with this file or folder.
        #[arg(long, value_name = "FILE")]
        original: Option<PathBuf>,
        #[command(flatten)]
        password: Password,
        /// The browser in which you are logged in, for videos that a website
        /// only shows to people it knows. Its login goes to yt-dlp, and to that
        /// website.
        #[arg(long, value_enum, value_name = "BROWSER")]
        login_from: Option<sites::Browser>,
        /// Do not wait until YouTube is ready with a new video. Smaller versions
        /// have often lost the file.
        #[arg(long)]
        no_wait: bool,
    },
    /// Show what a video contains, and whether it has a password.
    Info {
        input: PathBuf,
        #[command(flatten)]
        password: Password,
    },
    /// Write one file from a video to the standard output, without restoring it.
    /// It comes after the whole video was checked, and is at most 64 MB.
    View {
        input: PathBuf,
        /// The file, when the video has several; the info command shows the names.
        #[arg(value_name = "PATH")]
        files: Vec<String>,
        #[command(flatten)]
        password: Password,
    },
    /// Look for text in the names and the contents of the files in a video,
    /// without restoring them. Only plain text is searched, not for example
    /// PDF or Word documents.
    Search {
        input: PathBuf,
        text: String,
        #[command(flatten)]
        password: Password,
    },
    /// Write the pictures of a video to the standard output (used by the window).
    #[command(hide = true)]
    Play {
        input: PathBuf,
        /// Where to start, in seconds.
        #[arg(long, default_value_t = 0.0)]
        from: f64,
        /// How wide the pictures become.
        #[arg(long, default_value_t = 560)]
        wide: usize,
    },
    /// Calculate the exact frame count and playback duration without writing video.
    Estimate {
        /// The file, or a folder, or several files and folders.
        #[arg(required = true, value_name = "INPUT")]
        inputs: Vec<PathBuf>,
        #[command(flatten)]
        settings: Encoding,
    },
    /// Upload videos that are ready to YouTube, Odysee, Rumble or VK Video, and
    /// give their links. Only videos made with --online survive that, except
    /// on Odysee.
    Upload {
        #[arg(required = true, value_name = "VIDEO")]
        videos: Vec<PathBuf>,
        /// Where they go: youtube, odysee, rumble or vk. Several at the same
        /// time with a comma, and each with its own choice who can see them
        /// when needed: --to youtube,rumble=public.
        #[arg(
            long,
            value_name = "WEBSITE",
            default_value = "youtube",
            value_delimiter = ','
        )]
        to: Vec<To>,
        /// Who can see them. Only YouTube has private videos, and Rumble only
        /// takes public ones.
        #[arg(long, value_enum, value_name = "WHO", default_value_t)]
        privacy: youtube::Privacy,
    },
    /// Connect your YouTube account, which --youtube and upload need.
    Youtube {
        #[command(subcommand)]
        action: Account,
    },
    /// Connect your Odysee account, which --odysee and upload --to odysee need.
    Odysee {
        #[command(subcommand)]
        action: OdyseeAccount,
    },
    /// Connect your VK account, which --vk and upload --to vk need.
    Vk {
        #[command(subcommand)]
        action: VkAccount,
    },
    /// Give your key for uploads, which --rumble and upload --to rumble need.
    Rumble {
        #[command(subcommand)]
        action: RumbleAccount,
    },
    /// Check whether every GPU can encode, and offer to install the driver it needs.
    Drivers,
    /// Benchmark encode/decode configurations on this machine (backend x mode).
    Benchmark {
        /// Use this input file instead of generated random payload.
        input: Option<PathBuf>,
        /// MiB of random payload to generate when --input is not used.
        #[arg(long, default_value_t = 8)]
        size: u64,
        #[command(flatten)]
        settings: Encoding,
    },
}

#[derive(Subcommand)]
enum Account {
    /// Log in with Google in your browser. file2video only gets permission to
    /// upload videos, and remembers it.
    Connect {
        /// The file of your own "Desktop app" client from Google, only needed
        /// the first time. Without it, file2video looks in your Downloads
        /// folder, or shows the steps to get it.
        #[arg(long, value_name = "FILE")]
        client: Option<PathBuf>,
        /// Only show the link to log in, and open no browser. Use the link on
        /// this computer, in any browser.
        #[arg(long)]
        no_browser: bool,
    },
    /// Forget the account, here and at Google.
    Disconnect,
    /// Tell whether an account is connected and still works.
    Status,
}

#[derive(Subcommand)]
enum OdyseeAccount {
    /// Log in with a link that Odysee sends you by email. file2video never
    /// sees your password.
    Connect {
        /// The email address of your account; otherwise file2video asks.
        #[arg(long, value_name = "ADDRESS")]
        email: Option<String>,
        /// The channel for your videos, when you have several. Without
        /// --email, this changes it for the account that is connected.
        #[arg(long, value_name = "NAME")]
        channel: Option<String>,
    },
    /// Forget the account, here and at Odysee.
    Disconnect,
    /// Tell whether an account is connected, and which channel gets the videos.
    Status,
}

#[derive(Subcommand)]
enum VkAccount {
    /// Log in at VK in your browser. Then file2video asks for the address of
    /// the empty page that comes after it.
    Connect {
        /// The number of your own app of the kind "Standalone", which you make
        /// for free at https://dev.vk.com/ru/admin/create-app. Only needed the
        /// first time.
        #[arg(long, value_name = "NUMBER")]
        app: Option<u64>,
    },
    /// Forget the account on this computer.
    Disconnect,
    /// Tell whether an account is connected and still works.
    Status,
}

#[derive(Subcommand)]
enum RumbleAccount {
    /// Remember the key that Rumble gave you; file2video asks for it. Rumble
    /// gives one to people who ask for it at bd@rumble.com.
    Connect {
        /// The number of the channel for your videos, when you have several.
        #[arg(long, value_name = "NUMBER")]
        channel: Option<u64>,
    },
    /// Forget the key on this computer.
    Disconnect,
    /// Tell whether there is a key.
    Status,
}

/// A password, and how it becomes a key.
type Secret = (Zeroizing<Vec<u8>>, Kdf);

fn password_for(program: &str) -> Password {
    Password {
        password: Some(program.to_owned()),
        password_file: None,
        known: OnceLock::new(),
    }
}

#[derive(Args)]
struct Password {
    /// Read the password from a UTF-8 text file (one trailing newline is ignored).
    #[arg(long, conflicts_with = "password")]
    password_file: Option<PathBuf>,
    /// Set the password directly (may be visible in shell history and process lists).
    #[arg(long, hide_default_value = true)]
    password: Option<String>,
    /// What was typed, so that nobody has to type it again.
    #[arg(skip)]
    known: OnceLock<Zeroizing<Vec<u8>>>,
}

impl Password {
    fn none() -> Password {
        Password {
            password: None,
            password_file: None,
            known: OnceLock::new(),
        }
    }

    /// The password for a new video, and how it becomes a key.
    fn for_encoding(&self, without: bool, kdf: Kdf) -> Result<Option<Secret>> {
        if without {
            return Ok(None);
        }
        Ok(Some((self.get(true)?, kdf)))
    }

    /// Whether it can be used without asking for it.
    fn is_given(&self) -> bool {
        self.password.is_some()
            || self.password_file.is_some()
            || self.known.get().is_some()
            || worker::password().is_some_and(|typed| !typed.is_empty())
    }

    fn get(&self, confirm: bool) -> Result<Zeroizing<Vec<u8>>> {
        if let Some(known) = self.known.get() {
            return Ok(known.clone());
        }
        let password = self.read(confirm)?;
        Ok(self.known.get_or_init(|| password).clone())
    }

    fn read(&self, confirm: bool) -> Result<Zeroizing<Vec<u8>>> {
        let value = Zeroizing::new(if let Some(s) = &self.password {
            s.clone()
        } else if let Some(path) = &self.password_file {
            const LIMIT: u64 = 65536;
            let mut text = String::new();
            File::open(path)?
                .take(LIMIT + 1)
                .read_to_string(&mut text)?;
            ensure!(text.len() as u64 <= LIMIT, "password file is too large");
            if text.ends_with('\n') {
                text.pop();
                if text.ends_with('\r') {
                    text.pop();
                }
            }
            text
        } else if let Some(typed) = worker::password() {
            ensure!(!typed.is_empty(), PASSWORD_NEEDED);
            typed.to_owned()
        } else {
            let typed = Zeroizing::new(rpassword::prompt_password("Password: ")?);
            if confirm {
                let repeated = Zeroizing::new(rpassword::prompt_password("Confirm password: ")?);
                ensure!(*typed == *repeated, "passwords do not match");
            }
            return crypto::password_bytes(&typed);
        });
        crypto::password_bytes(&value)
    }
}

#[derive(Clone, Args)]
struct Encoding {
    #[arg(long, value_name = "PIXELS")]
    width: Option<usize>,
    #[arg(long, value_name = "PIXELS")]
    height: Option<usize>,
    #[arg(long, value_name = "PIXELS")]
    block_size: Option<usize>,
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=60))]
    fps: Option<u8>,
    /// The websites that the video is for, when those are known.
    #[arg(skip)]
    sites: Sites,
    /// Use a smaller-output profile (can reduce recovery margin).
    #[arg(long, value_enum)]
    compress: Option<Profile>,
    /// x264 quality (default: 8; capped at 8 so every cell survives quantization).
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=51))]
    crf: Option<u8>,
    /// x264 speed/size preset (default: faster, or set by --compress, for the CPU fallback and GPU speed tiers).
    #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(config::PRESETS))]
    preset: Option<String>,
    /// Reed-Solomon parity bytes per 255-byte codeword (default: 4; 32 with --cells).
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=127))]
    ecc_symbols: Option<u8>,
    /// Store payload cells in the U and V chroma planes too (+50% capacity per
    /// frame, ~33% fewer frames, same MP4 size; verify with a round trip on
    /// your GPU encoder first).
    #[arg(long, num_args(0..=1), default_missing_value = "true")]
    chroma: Option<bool>,
    /// Encode every frame as a keyframe (all-intra): smaller at CRF 6 and
    /// faster to decode, 10x more cells for error correction to watch.
    #[arg(long, num_args(0..=1), default_missing_value = "true")]
    intra: Option<bool>,
    /// Store cells that a video encoder compresses, like older versions did.
    /// Those can read it, but the video is 1.6 times as large and slower.
    /// Options such as --crf, --preset, --chroma and --intra imply this.
    #[arg(long, num_args(0..=1), default_missing_value = "true")]
    cells: Option<bool>,
    /// With --online or --stealth: make an H.264 video, which also plays on
    /// iPhones and in QuickTime. The VP9 video of the default is about half
    /// as large. Options such as --crf, --preset and --gpu imply this.
    #[arg(long, num_args(0..=1), default_missing_value = "true")]
    h264: Option<bool>,
    /// Make JPEG photos about 20% smaller. They come back byte for byte, but
    /// it takes time. Videos with --cells never do this (default: true).
    #[arg(long, num_args(0..=1), default_missing_value = "true", value_name = "BOOL")]
    photos: Option<bool>,
    /// Automatically pick the best measured backend and frame mode for this
    /// machine (default: off, or set by the config file).
    #[arg(long, value_enum, value_name = "TARGET")]
    optimise: Option<Target>,
    /// Protect the password with this many rounds of PBKDF2-HMAC-SHA256, which
    /// older versions can read, instead of with Argon2id. --cells always uses
    /// PBKDF2 (default: 600000).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_KDF)))]
    pbkdf2_iterations: Option<u32>,
}

impl Encoding {
    /// How the password of a new video becomes a key.
    fn kdf(&self, config: &Config, cells: bool) -> Kdf {
        match self.pbkdf2_iterations.or(config.pbkdf2_iterations) {
            Some(rounds) => Kdf::Pbkdf2(rounds),
            // Older versions can read these videos.
            None if cells => Kdf::Pbkdf2(600_000),
            None => Kdf::ARGON2,
        }
    }

    /// Whether to make photos smaller.
    fn photos(&self, config: &Config) -> bool {
        self.photos.or(config.photos).unwrap_or(true)
    }

    /// The shortest side of the largest pictures that a long video for
    /// websites may get. `None` when somebody chose a size.
    fn largest(&self, config: &Config) -> Option<usize> {
        let free = self.width.or(config.width).is_none() && self.height.or(config.height).is_none();
        free.then(|| self.sites.side())
    }

    /// What to optimise for: an explicit flag wins over the config file.
    fn optimise_target(&self, config: &Config) -> Target {
        self.optimise.or(config.optimise).unwrap_or(Target::Off)
    }

    /// Whether to use cells instead of storing the bytes directly.
    fn cells(&self, config: &Config, gpu: video::Gpu) -> bool {
        self.cells.or(config.cells).unwrap_or(
            self.crf.or(config.crf).is_some()
                || self.preset.is_some()
                || config.preset.is_some()
                || self.compress.is_some()
                || config.compress.is_some()
                || self.chroma.or(config.chroma) == Some(true)
                || self.intra.or(config.intra) == Some(true)
                || !matches!(gpu, video::Gpu::Auto | video::Gpu::Off),
        )
    }

    /// Whether to lay the data over a video in VP9.
    fn vp9(&self, config: &Config, tools: &video::Tools) -> bool {
        self.h264.or(config.h264) != Some(true)
            && self.online_without_encoder(config, tools.gpu)
            && tools.has_encoder("libvpx-vp9")
    }

    /// Whether an online video over grey can be written directly. Choices for a
    /// video encoder need that encoder.
    fn online_without_encoder(&self, config: &Config, gpu: video::Gpu) -> bool {
        self.crf.or(config.crf).is_none()
            && self.preset.is_none()
            && config.preset.is_none()
            && forced_backend(gpu).is_none_or(|backend| backend == "cpu")
    }

    fn resolve(&self, config: &Config) -> Result<(video::Settings, usize)> {
        // Compact mode draws the transport header into the cell video, which
        // is at least 256x256 pixels, so only the display grid's own layout
        // needs to be valid here; demanding room for the header on the
        // display grid wrongly rejected small resolutions (e.g. 320x240).
        let display = Grid {
            width: self.width.or(config.width).unwrap_or(1920),
            height: self.height.or(config.height).unwrap_or(1080),
            block: self.block_size.or(config.block_size).unwrap_or(8),
        }
        .validate_layout()?;
        // Compact mode stores one cell per video pixel at cell resolution;
        // the padded cells carry stream data just like any other cell.
        let (crf, preset, parity) = match self.compress.or(config.compress) {
            None => (8, "faster", 32),
            Some(Profile::Light) => (8, "slow", 64),
            Some(Profile::Medium) => (8, "slower", 32),
            Some(Profile::High) => (8, "veryslow", 16),
        };
        let grid = Grid {
            width: video_dimension(display.width / display.block),
            height: video_dimension(display.height / display.block),
            block: 1,
        };
        ensure!(
            grid.bits() >= TRANSPORT_SIZE * 8,
            "the cell video is too small for the video header"
        );
        let preset = self
            .preset
            .clone()
            .or_else(|| config.preset.clone())
            .unwrap_or_else(|| preset.to_owned());
        let intra = self.intra.or(config.intra).unwrap_or(false);
        let parity = self
            .ecc_symbols
            .or(config.ecc_symbols)
            .map_or(parity, usize::from);
        let crf = self.crf.or(config.crf).unwrap_or(crf);
        Ok((
            video::Settings {
                grid,
                display,
                fps: self.fps.or(config.fps).unwrap_or(30),
                crf: crf.min(video::max_crf(&preset, intra, parity)),
                preset,
                cell_bits: 4,
                compact: true,
                chroma: self.chroma.or(config.chroma).unwrap_or(false),
                intra,
            },
            parity,
        ))
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn temporary(dir: &Path) -> Result<NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".file2video-")
        .tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))
}

/// A temporary folder that only this user can open: there will be restored
/// files in it.
fn private_folder(dir: &Path) -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".file2video-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder
        .tempdir_in(dir)
        .with_context(|| format!("could not make a folder in {}", dir.display()))
}

/// The same, also when the folder around it lets others in on Windows and
/// macOS. A file keeps its rights when it moves, so this is not for files that
/// leave it as they are.
fn closed_folder(dir: &Path) -> Result<tempfile::TempDir> {
    let folder = private_folder(dir)?;
    rights::close_folder(folder.path()).with_context(|| {
        format!(
            "could not make a folder in {} that {} can open; use another disk for this",
            dir.display(),
            rights::WHO
        )
    })?;
    Ok(folder)
}

fn mode_name(intra: bool, chroma: bool) -> &'static str {
    MODES
        .iter()
        .find(|(_, i, c)| *i == intra && *c == chroma)
        .map(|(label, _, _)| *label)
        .unwrap_or("custom")
}

fn check_output(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => bail!("output already exists: {}", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// The path itself, or the first `name (2).ext` that does not exist yet.
fn free_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    let mut free = path.to_owned();
    let mut number = 2;
    while fs::symlink_metadata(&free).is_ok() {
        free = path.with_file_name(format!("{stem} ({number}){extension}"));
        number += 1;
    }
    free
}

/// Gives a new file its name. Also remembers which file that is, from before
/// anybody else could find it.
fn publish(file: NamedTempFile, path: &Path) -> Result<Option<parts::Seen>> {
    // Not worth losing the file for.
    let seen = parts::Seen::new(file.path()).ok();
    file.persist_noclobber(path)
        .with_context(|| format!("could not publish {}", path.display()))?;
    Ok(seen)
}

/// A new video.
struct Made {
    frames: u64,
    seen: Option<parts::Seen>,
}

/// Encrypts or scrambles the file into a temporary file. An encoder that fails
/// can start again from there.
fn stage(
    payload: Payload,
    password: Option<&Secret>,
    dir: &Path,
    earlier: Option<&Journal>,
) -> Result<([u8; CRYPTO_SIZE], File)> {
    // This copy, and a video of at least the same size.
    space::ensure(
        dir,
        payload.size.saturating_mul(2),
        "this video and a temporary file",
    )?;
    let mut staged = tempfile::tempfile_in(dir)
        .with_context(|| format!("could not create a temporary file in {}", dir.display()))?;
    details::step(match password {
        Some(_) => "Encrypting the file",
        None => "Preparing the file",
    });
    let mut sealer = seal(payload, password, earlier)?;
    sealer.read_exact(&mut [0; CRYPTO_SIZE])?;
    let mut buffer = vec![0; CHUNK];
    loop {
        let count = sealer.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        staged
            .write_all(&buffer[..count])
            .context("could not stage the file (check free disk space)")?;
    }
    staged.rewind()?;
    let header = sealer.finish()?.bytes();
    if let Some(journal) = earlier {
        journal.check(&header)?;
    }
    Ok((header, staged))
}

/// Shows what goes into the video and how it is protected.
fn show_input(
    source: Source,
    payload: &Payload,
    password: Option<&Secret>,
    layout: Layout,
    parity: usize,
) {
    let (size, original) = (payload.size, payload.original);
    details::file(Group::Input, source.path);
    if let Some(package) = source.package {
        details::fact(Group::Input, "Contents", &package.count_text());
        details::fact(Group::Input, "Size", &details::exact_size(package.size));
    }
    let stored = payload::stored_text(size, original, payload.method, payload.photos);
    details::fact(Group::Input, "Stored as", &stored);
    let encryption = match password {
        Some((_, kdf)) => format!("AES-256-GCM, the key takes {kdf}"),
        None => "none, anyone with the video can restore the file".to_owned(),
    };
    details::fact(Group::Protection, "Encryption", &encryption);
    let check = match password {
        Some(_) => "AES-256-GCM notices every change",
        None => "SHA-256 notices every change",
    };
    details::fact(Group::Protection, "Check", check);
    show_correction(Group::Protection, parity);
    details::fact(
        Group::Protection,
        "All together",
        &format!(
            "{} in the pictures, {:.1}% more than what is stored",
            video::size_text(layout.protected),
            100.0 * (layout.protected as f64 / size.max(1) as f64 - 1.0)
        ),
    );
}

fn show_correction(group: Group, parity: usize) {
    details::fact(
        group,
        "Error correction",
        &format!(
            "Reed-Solomon, repairs {} wrong bytes in every {}",
            parity / 2,
            ecc::WORD
        ),
    );
}

/// Shows the video that is about to be made.
fn show_output(
    output: &Path,
    kind: &str,
    (width, height): (usize, usize),
    fps: u8,
    frames: u64,
    layout: Layout,
) {
    details::plays(f64::from(fps));
    let show = |name: &str, value: &str| details::fact(Group::Output, name, value);
    details::file(Group::Output, output);
    show("Kind", kind);
    show("Picture", &format!("{width}x{height}, {fps} fps"));
    show("Frames", &details::count(frames));
    let seconds = frames as f64 / f64::from(fps);
    show("Length", &details::length(seconds));
    show(
        "Stored per second",
        &video::size_text((layout.encrypted as f64 / seconds.max(1e-3)) as u64),
    );
}

/// Shows the video that hides the data. `seconds` is the length of the new one.
fn show_background(tools: &video::Tools, path: &Path, audio: bool, seconds: f64) {
    details::file(Group::Background, path);
    let Ok(stream) = tools.probe(path) else {
        return;
    };
    let size = fs::metadata(path).map_or(0, |metadata| metadata.len());
    details::video(Group::Background, &stream, size);
    if let Some(length) = stream.seconds {
        details::fact(
            Group::Background,
            "Played",
            &format!("{:.1} times", seconds / length),
        );
    }
    let sound = match (audio, audio && tools.has_sound(path)) {
        (_, true) => "kept",
        (true, false) => "it has none",
        (false, _) => "left out",
    };
    details::fact(Group::Background, "Sound", sound);
}

fn seal(
    payload: Payload,
    password: Option<&Secret>,
    earlier: Option<&Journal>,
) -> Result<crypto::Sealer<impl Read + Send + use<>>> {
    let size = payload.size;
    if let Some(journal) = earlier {
        let password = password.map(|(password, _)| password.as_slice());
        return crypto::Sealer::again(payload.into_reader(), size, password, journal.header());
    }
    let password = password.map(|(password, kdf)| (password.as_slice(), *kdf));
    crypto::Sealer::new(payload.into_reader(), size, password)
}

fn encode(
    tools: &video::Tools,
    source: Source,
    output: &Path,
    password: &Password,
    no_password: bool,
    options: Encoding,
    ctx: &Ctx,
) -> Result<Made> {
    let (settings, mut parity) = options.resolve(ctx.config)?;
    let direct = !options.cells(ctx.config, tools.gpu);
    if direct {
        let chosen = options.ecc_symbols.or(ctx.config.ecc_symbols);
        parity = chosen.map_or(direct::PARITY, usize::from);
    }
    check_output(output)?;
    source.size()?;
    let password = password.for_encoding(no_password, options.kdf(ctx.config, !direct))?;
    let dir = parent(output);
    let effort = if direct { Effort::Fast } else { Effort::None };
    let payload = Payload::open(source, effort, options.photos(ctx.config), dir)?;
    let (size, plain_size) = (payload.original, payload.size);
    let encrypted_size = plain_size + CRYPTO_SIZE as u64;
    let layout = if settings.compact {
        Layout::compact(encrypted_size, parity)?
    } else {
        Layout::new(encrypted_size, parity)?
    };
    if direct {
        let shape = direct::dimensions(settings.grid.width, settings.grid.height);
        let frames = direct::frames(layout.words, shape.0, shape.1);
        if !ctx.quiet {
            let what = if no_password {
                format!("Storing {plain_size} bytes without a password (integrity hash only)")
            } else {
                format!("Encrypting {plain_size} bytes")
            };
            eprintln!("{what}; writing {frames} video frames (bytes as pixels).");
        }
        show_input(source, &payload, password.as_ref(), layout, parity);
        show_output(
            output,
            "compact, the bytes are the pixels",
            shape,
            settings.fps,
            frames,
            layout,
        );
        let expected = direct::video_bytes(frames, shape.0, shape.1);
        space::ensure(dir, expected, "this video")?;
        details::begin(Some(size));
        details::runs_on_cpu();
        details::show("Encoder", "none needed, the bytes are the pixels");
        let stream = seal(payload, password.as_ref(), None)?;
        let written = direct::encode(shape, settings.fps, parity, layout, dir, stream)?;
        let seen = publish(written, output)?;
        return Ok(Made { frames, seen });
    }

    let mut tools = tools.clone();
    let original_gpu = tools.gpu;
    let fallback = settings.clone();
    let settings = apply_optimisation(&mut tools, &settings, &options, ctx);
    let replaced = settings.chroma != fallback.chroma
        || settings.intra != fallback.intra
        || tools.gpu != original_gpu;
    let frames = layout.frames(settings.grid, settings.cell_bits, settings.chroma);
    if !ctx.quiet {
        eprintln!(
            "{}; writing {frames} video frames ({} luma levels per cell{}).",
            if no_password {
                format!("Storing {size} bytes without a password (integrity hash only)")
            } else {
                format!("Encrypting {size} bytes")
            },
            1 << settings.cell_bits,
            if settings.chroma {
                ", data in the chroma planes too"
            } else {
                ""
            }
        );
    }

    show_input(source, &payload, password.as_ref(), layout, parity);
    // The format places the final GCM tag before the ciphertext. Stage only
    // the ciphertext (never the input file) so the original is read once.
    let (bytes, mut staged) = stage(payload, password.as_ref(), dir, None)?;
    drop(password);
    let ecc_header = layout.ecc_header(parity);
    let mut attempt = settings;
    // What to try after a failure, the last one first.
    let mut fallbacks = Vec::new();
    if original_gpu == video::Gpu::Auto {
        fallbacks.push((video::Gpu::Off, fallback.clone()));
    }
    if replaced {
        fallbacks.push((original_gpu, fallback));
    }
    let written = loop {
        staged.rewind()?;
        details::begin(Some(size));
        let attempt_frames = layout.frames(attempt.grid, attempt.cell_bits, attempt.chroma);
        show_output(
            output,
            &cells_text(attempt.cell_bits, attempt.chroma),
            (
                video_dimension(attempt.grid.width),
                video_dimension(attempt.grid.height),
            ),
            attempt.fps,
            attempt_frames,
            layout,
        );
        let mut stream = bytes.as_slice().chain(&mut staged);
        match write_video(
            &tools,
            &attempt,
            dir,
            parity,
            layout.protected,
            attempt_frames,
            &ecc_header,
            layout.encrypted,
            &mut stream,
        ) {
            Ok(tmp) => break tmp,
            Err(error) => {
                if !worker::cancelled()
                    && let Some((gpu, settings)) = fallbacks.pop()
                {
                    eprintln!(
                        "Warning: encoding failed ({error:#}); retrying with {} and {}.",
                        gpu.short_name(),
                        mode_name(settings.intra, settings.chroma),
                    );
                    attempt = settings;
                    tools.gpu = gpu;
                } else {
                    return Err(error);
                }
            }
        }
    };
    let seen = publish(written, output)?;
    Ok(Made { frames, seen })
}

#[allow(clippy::too_many_arguments)]
fn write_video<R: Read + Send>(
    tools: &video::Tools,
    settings: &video::Settings,
    dir: &Path,
    parity: usize,
    protected: u64,
    frames: u64,
    ecc_header: &[u8],
    stream_len: u64,
    stream: R,
) -> Result<NamedTempFile> {
    let transport = format::transport(
        settings.display,
        parity,
        protected,
        settings.cell_bits,
        settings.compact,
        settings.chroma,
    );
    let tmp = temporary(dir)?;
    details::writes(tmp.path());
    (|| -> Result<NamedTempFile> {
        let mut process = tools.encode(settings, tmp.path())?;
        let pipe = process.child.stdin.take().context("missing FFmpeg stdin")?;
        let pushed = (|| -> Result<()> {
            let mut sink = video::Sink::new(pipe, settings.grid, settings.chroma, frames);
            sink.push(&transport)?;
            let codec = ecc::Codec::new(parity);
            if settings.compact {
                // In compact mode the ECC header leads the first
                // Reed-Solomon word's data, so parity protects it against
                // quantization noise too.
                codec.encode(
                    ecc_header.chain(stream),
                    ECC_SIZE as u64 + stream_len,
                    |data| sink.push(data),
                )?;
            } else {
                sink.push(ecc_header)?;
                codec.encode(stream, stream_len, |data| sink.push(data))?;
            }
            sink.finish()?;
            Ok(())
        })();
        if let Err(error) = pushed {
            return Err(process.explain(error));
        }
        process.finish()?;
        Ok(tmp)
    })()
}
/// How visible the pattern of a video for websites is.
fn online_intensity(layer: Option<StealthLayer>, config: &Config) -> Result<u8> {
    Ok(layer
        .and_then(|layer| layer.intensity.map(usize::from))
        .or(config.stealth_intensity)
        .filter(|_| layer.is_some())
        .map(u8::try_from)
        .transpose()
        .context("--stealth-intensity out of range")?
        .unwrap_or(online::INTENSITY))
}

/// The shape of a video for websites, before it is known how much goes into
/// it, and its frames per second.
fn online_header(
    tools: &video::Tools,
    layer: Option<StealthLayer>,
    options: &Encoding,
    config: &Config,
) -> Result<(online::Header, u8)> {
    let background = layer.map(|layer| layer.background);
    let plain = background.is_none();
    let chosen = (
        options.width.or(config.width),
        options.height.or(config.height),
    );
    let (width, height) = match (chosen, background) {
        ((Some(width), Some(height)), _) => (width, height),
        (_, Some(background)) => {
            let (width, height) = tools
                .dimensions(background)
                .context("could not probe the stealth background video")?;
            online::standard_size(width, height)
        }
        (_, None) => (1920, 1080),
    };
    let fps = options.fps.or(config.fps).unwrap_or(30);
    let header = online::Header {
        width: chosen.0.unwrap_or(width),
        height: chosen.1.unwrap_or(height),
        plain,
        waves: online::WAVES,
        intensity: online::strength(online_intensity(layer, config)?, plain),
        hold: online::hold(fps, plain),
        parity: options
            .ecc_symbols
            .or(config.ecc_symbols)
            .unwrap_or(online::PARITY),
        words: 1,
    };
    Ok((header, fps))
}

/// Encodes a video for websites, over a background or over grey.
#[allow(clippy::too_many_arguments)]
fn encode_online(
    tools: &video::Tools,
    source: Source,
    output: &Path,
    layer: Option<StealthLayer>,
    password: &Password,
    no_password: bool,
    options: Encoding,
    ctx: &Ctx,
) -> Result<Made> {
    let config = ctx.config;
    let background = layer.map(|layer| layer.background);
    let plain = background.is_none();
    let (mut header, fps) = online_header(tools, layer, &options, config)?;
    let intensity = online_intensity(layer, config)?;
    let parity = header.parity;
    // Faster presets need more bits for the same strength.
    let (preset, crf) = match options.optimise_target(config) {
        Target::Fastest => ("superfast", online::FAST_CRF),
        _ => ("medium", online::CRF),
    };
    let crf = options.crf.or(config.crf).unwrap_or(crf);
    let preset = options
        .preset
        .clone()
        .or_else(|| config.preset.clone())
        .unwrap_or_else(|| preset.to_owned());
    check_output(output)?;
    source.size()?;
    let password = password.for_encoding(no_password, options.kdf(config, false))?;
    let dir = parent(output);
    let payload = Payload::open(source, Effort::Thorough, options.photos(config), dir)?;
    let (size, plain_size) = (payload.original, payload.size);
    let layout = Layout::compact(plain_size + CRYPTO_SIZE as u64, usize::from(parity))?;
    header.words = layout.words;
    if let Some(side) = options.largest(config) {
        header.shorten(fps, side);
    }
    header.check()?;
    let (width, height) = (header.width, header.height);
    if !ctx.quiet && !online::is_standard(width, height) {
        eprintln!(
            "Warning: {width}x{height} is not a usual size. When a website changes it, restoring needs --width {width} --height {height}."
        );
    }
    show_input(
        source,
        &payload,
        password.as_ref(),
        layout,
        usize::from(parity),
    );
    details::fact(
        Group::Protection,
        "Against websites",
        "LDPC, repairs about 8% wrong bits",
    );
    let keep_audio =
        layer.is_some_and(|layer| !layer.no_audio) && config.stealth_no_audio != Some(true);
    let built_in = plain && options.online_without_encoder(config, tools.gpu);
    // x264 cannot continue halfway.
    let about = (built_in || !plain && options.vp9(config, tools)).then(|| {
        let h264 = options.h264.or(config.h264) == Some(true);
        let background = background.map(place_and_age);
        format!(
            "{} {header:?} {fps} {h264} {background:?} {keep_audio} {} {:?}",
            env!("CARGO_PKG_VERSION"),
            payload.size,
            payload.method,
        )
    });
    let mut journal = match &about {
        Some(about) => Journal::find(output, about)?,
        None => None,
    };
    let (start, mut staged) = stage(payload, password.as_ref(), dir, journal.as_ref())?;
    drop(password);
    if let (Some(about), None) = (&about, &journal) {
        let pixels = header.pictures() * (width * height) as u64;
        journal = Journal::start(output, about, start, pixels, 9 * plain_size);
    }
    let frames = header.frames();
    if !ctx.quiet {
        eprintln!(
            "Encoding {size} bytes for websites at {width}x{height}, {fps} fps, {}; writing {frames} frames ({}).",
            match background {
                Some(background) =>
                    format!("over {} at intensity {intensity}", background.display()),
                None => "without a background".to_owned(),
            },
            video::human_duration(frames.div_ceil(u64::from(fps)))
        );
    }
    let sites = match options.sites.is_empty() {
        true => Site::YouTube.into(),
        false => options.sites,
    };
    let longest = sites.longest();
    if frames.div_ceil(u64::from(fps)) > longest {
        eprintln!(
            "Warning: {} accepts videos of at most {}. Use --split {sites}, or leave out --online if no website has to compress this video: that is far smaller and faster.",
            sites.names(),
            video::human_duration(longest)
        );
    }
    show_output(
        output,
        &match background {
            Some(_) => format!(
                "stealth for websites, intensity {intensity}, a new pattern every {} frames",
                header.hold
            ),
            None => format!("for websites, a new pattern every {} frames", header.hold),
        },
        (width, height),
        fps,
        frames,
        layout,
    );
    if let Some(background) = background {
        let seconds = frames as f64 / f64::from(fps);
        show_background(tools, background, keep_audio, seconds);
    }
    details::begin(Some(size));
    // Over grey no video encoder can do better than file2video itself.
    if built_in {
        details::runs_on_cpu();
        details::show("Encoder", "built in, made for this pattern");
        let stream = start.as_slice().chain(&mut staged);
        let (written, frames) = online::encode_waves(
            header,
            fps,
            options.h264.or(config.h264) == Some(true),
            layout,
            dir,
            stream,
            journal.as_ref(),
        )?;
        let seen = publish(written, output)?;
        if let Some(journal) = journal {
            journal.remove();
        }
        return Ok(Made { frames, seen });
    }
    // The pattern hardly changes, so a processor is fast enough, and x264
    // makes far smaller videos than a GPU at this quality.
    let gpu = match tools.gpu {
        video::Gpu::Auto if tools.has_encoder("libx264") => video::Gpu::Off,
        gpu => gpu,
    };
    let write = if options.vp9(config, tools) {
        online::overlay
    } else {
        online::encode
    };
    let written = write(
        &video::Tools {
            gpu,
            ..tools.clone()
        },
        &online::Settings {
            header,
            background,
            fps,
            crf,
            preset,
            audio: keep_audio,
        },
        layout,
        dir,
        start.as_slice().chain(&mut staged),
        journal.as_ref(),
    )?;
    let seen = publish(written, output)?;
    if let Some(journal) = journal {
        journal.remove();
    }
    Ok(Made { frames, seen })
}

/// The stealth options of `encode`, before the config defaults apply.
#[derive(Clone, Copy)]
struct StealthLayer<'a> {
    background: &'a Path,
    block: Option<u16>,
    intensity: Option<u16>,
    dense: bool,
    gaps: bool,
    no_audio: bool,
}

/// Encodes the file as a faint differential-luma data layer over a looping
/// background video. Calibration profiles do not apply: the stealth layer is
/// modulated into normal gameplay footage, not into cells.
#[allow(clippy::too_many_arguments)]
fn encode_stealth(
    tools: &video::Tools,
    source: Source,
    output: &Path,
    layer: StealthLayer,
    password: &Password,
    no_password: bool,
    options: Encoding,
    ctx: &Ctx,
) -> Result<Made> {
    // The looping background's audio is muxed into the output by default so
    // the stealth video looks (and sounds) like the original footage; an
    // explicit flag or config default drops it and saves the AAC bitrate.
    let background = layer.background;
    let keep_audio = !(layer.no_audio || ctx.config.stealth_no_audio == Some(true));
    let chosen_block = layer.block.map(usize::from).or(ctx.config.stealth_block);
    let block = chosen_block.unwrap_or(stealth::BLOCK);
    ensure!(
        block.is_multiple_of(2),
        "--stealth-block must be an even number of pixels"
    );
    let intensity = i16::try_from(
        layer
            .intensity
            .map(usize::from)
            .or(ctx.config.stealth_intensity)
            .unwrap_or(stealth::INTENSITY as usize),
    )
    .context("--stealth-intensity out of range")?;
    let dense = layer.dense || ctx.config.stealth_dense == Some(true);
    let gaps = layer.gaps || ctx.config.stealth_gaps == Some(true);
    // The chroma planes carry the background colours in stealth encoding, so
    // any chroma request (explicit flag or config default) is ignored with a
    // warning; a config default must never block a stealth encode.
    let chroma_requested = options.chroma.is_some_and(|chroma| chroma)
        || (options.chroma.is_none() && ctx.config.chroma == Some(true));
    if chroma_requested && !ctx.quiet {
        eprintln!(
            "Warning: ignoring the chroma setting; the chroma planes carry the background colours in stealth encoding."
        );
    }
    let intra = options.intra.or(ctx.config.intra).unwrap_or(false);
    let (bg_width, bg_height) = tools
        .dimensions(background)
        .context("could not probe the stealth background video")?;
    let width = options
        .width
        .or(ctx.config.width)
        .unwrap_or_else(|| bg_width / block * block);
    let height = options
        .height
        .or(ctx.config.height)
        .unwrap_or_else(|| bg_height / block * block);
    check_output(output)?;
    source.size()?;
    let password = password.for_encoding(no_password, options.kdf(ctx.config, false))?;
    let dir = parent(output);
    let payload = Payload::open(source, Effort::Thorough, options.photos(ctx.config), dir)?;
    let size = payload.original;
    // VP9 is smaller, but only `overlay` can write it.
    let vp9 = options.vp9(ctx.config, tools);
    // These layers need VP9 or x264. Whoever picks a block size, a GPU or (for the
    // dense layer) all-intra video gets block pairs instead.
    let grid = (chosen_block.is_none()
        && !(dense && intra)
        && matches!(tools.gpu, video::Gpu::Auto | video::Gpu::Off)
        && (vp9 || tools.has_encoder("libx264")))
    .then(|| {
        let build = match (dense, vp9) {
            (true, true) => lattice::Grid::thirds,
            (true, false) => lattice::Grid::new,
            (false, true) => lattice::Grid::strong,
            (false, false) => lattice::Grid::robust,
        };
        build(width, height, intensity).ok()
    })
    .flatten()
    .map(|mut grid| {
        grid.gaps = gaps && dense && !vp9;
        grid
    })
    .filter(|grid| grid.suits(payload.size));
    if layer.gaps && !grid.is_some_and(|grid| grid.gaps) && !ctx.quiet {
        eprintln!(
            "Warning: --stealth-gaps has no effect here; it belongs to --stealth-dense with --h264. Without --h264 the video is smaller than that, and every frame has data."
        );
    }
    let on_cpu;
    let (data_layer, tools) = match grid {
        Some(grid) => {
            on_cpu = video::Tools {
                gpu: video::Gpu::Off,
                ..tools.clone()
            };
            (stealth::Layer::Lattice(grid), &on_cpu)
        }
        None => {
            let bits = if dense { 4 } else { 2 };
            let geometry = stealth::Geometry::build(width, height, block, bits, intensity)
                .context("the stealth geometry does not fit these settings")?;
            (stealth::Layer::Pairs(geometry), tools)
        }
    };
    let fps = options.fps.or(ctx.config.fps).unwrap_or(30);
    let preset = options
        .preset
        .clone()
        .or_else(|| ctx.config.preset.clone())
        .unwrap_or_else(|| "faster".to_owned());
    // Stealth defaults to 64 Reed-Solomon parity symbols: the extra symbols
    // of the older 96 default never earned their keep in measured round
    // trips (a re-encoded dense layer fails both settings), while they cost
    // ~25% more frames and output size.
    let parity = usize::from(
        options
            .ecc_symbols
            .or(ctx.config.ecc_symbols)
            .unwrap_or_else(|| grid.map_or(64, |grid| grid.parity())),
    );
    // Without an explicit choice, never pick a quality that this layer's
    // level spacing is known not to survive.
    let safe_crf = data_layer.safe_quality(parity, intra);
    let fixed_crf = options.crf.or(ctx.config.crf);
    let crf = fixed_crf.unwrap_or_else(|| match data_layer {
        stealth::Layer::Lattice(_) => safe_crf,
        stealth::Layer::Pairs(_) => safe_crf.min(18),
    });
    let plain_size = payload.size;
    let encrypted_size = plain_size + CRYPTO_SIZE as u64;
    let layout = Layout::compact(encrypted_size, parity)?;
    show_input(source, &payload, password.as_ref(), layout, parity);
    let vp9 = vp9 && grid.is_some();
    // x264 cannot continue halfway.
    let about = vp9.then(|| {
        format!(
            "{} {grid:?} {fps} {parity} {:?} {keep_audio} {plain_size} {:?}",
            env!("CARGO_PKG_VERSION"),
            place_and_age(background),
            payload.method,
        )
    });
    let mut journal = match &about {
        Some(about) => Journal::find(output, about)?,
        None => None,
    };
    let (crypto_header, mut staged) = stage(payload, password.as_ref(), dir, journal.as_ref())?;
    drop(password);
    if let (Some(about), None) = (&about, &journal) {
        let pixels = data_layer.frames(layout.protected) * (width * height) as u64;
        journal = Journal::start(output, about, crypto_header, pixels, 5 * plain_size);
    }
    let configured = StealthEncoder {
        gpu: tools.gpu,
        preset,
        crf,
    };
    let fixed_preset = options.preset.is_some() || ctx.config.preset.is_some();
    // There is one way to write VP9, so there is nothing to measure.
    let measured = if vp9 {
        None
    } else {
        optimise_for_stealth(
            tools,
            layer,
            &options,
            &StealthProbe {
                layer: &data_layer,
                fps,
                parity,
                intra,
                configured: &configured,
                fixed_preset,
                fixed_crf: fixed_crf.is_some(),
            },
            ctx,
        )?
    };
    let crf = measured.as_ref().unwrap_or(&configured).crf;
    let frames = data_layer.frames(layout.protected);
    if !ctx.quiet {
        let style = match (grid, dense) {
            (Some(_), false) => "robust".to_owned(),
            (Some(grid), true) if grid.gaps => "dense with gaps".to_owned(),
            (Some(_), true) => "dense".to_owned(),
            (None, true) => format!("block {block}, dense"),
            (None, false) => format!("block {block}"),
        };
        let quality = if vp9 {
            "VP9".to_owned()
        } else {
            format!("{} {crf}", data_layer.quality_name())
        };
        eprintln!(
            "Encoding {size} bytes as a stealth layer over {} at {}x{}, {style} at intensity {intensity}, {} fps, {quality}, {parity} parity symbols{}; writing {frames} frames.",
            background.display(),
            width,
            height,
            fps,
            if keep_audio {
                ", keeping the background audio"
            } else {
                ", without background audio"
            }
        );
        // The spacing of the levels decides how much compression noise the
        // layer survives (see `stealth::Layer::safe_quality`).
        if crf > safe_crf && !vp9 {
            eprintln!(
                "Warning: {crf} is usually too lossy to restore this stealth layer reliably. Use --crf {safe_crf} or lower, a higher --stealth-intensity{}.",
                if dense {
                    ", or drop --stealth-dense"
                } else {
                    ""
                }
            );
        }
        if parity > 64 {
            eprintln!(
                "Note: the stealth MP4 goes several times larger than the payload; {parity} parity symbols add ~1% stream size per symbol over the 64 default -- lower --stealth-intensity too if size matters."
            );
        }
    }
    let kind = match (grid, dense) {
        (Some(_), false) | (None, false) => "stealth, extra robust",
        (_, true) => "stealth, dense",
    };
    show_output(
        output,
        &format!("{kind}, intensity {intensity}"),
        (width, height),
        fps,
        frames,
        layout,
    );
    let seconds = frames as f64 / f64::from(fps);
    show_background(tools, background, keep_audio, seconds);
    let mut write = |encoder: &StealthEncoder| {
        staged.rewind()?;
        details::begin(Some(size));
        let mut stream = crypto_header.as_slice().chain(&mut staged);
        let tools = video::Tools {
            gpu: encoder.gpu,
            ..tools.clone()
        };
        let settings = stealth::StealthSettings {
            layer: data_layer,
            fps,
            crf: encoder.crf,
            preset: encoder.preset.clone(),
            intra,
            audio: keep_audio,
            parity,
        };
        if vp9 {
            let journal = journal.as_ref();
            stealth::overlay(
                &tools,
                background,
                &settings,
                layout,
                dir,
                &mut stream,
                journal,
            )
        } else {
            stealth::encode(&tools, background, &settings, layout, dir, &mut stream)
        }
    };
    let mut attempts: Vec<StealthEncoder> = measured.into_iter().collect();
    attempts.push(configured.clone());
    if configured.gpu == video::Gpu::Auto {
        attempts.push(StealthEncoder {
            gpu: video::Gpu::Off,
            ..configured
        });
    }
    let last = attempts.len() - 1;
    let mut tmp = None;
    for (index, encoder) in attempts.iter().enumerate() {
        match write(encoder) {
            Ok(file) => {
                tmp = Some(file);
                break;
            }
            Err(error) if index < last && !worker::cancelled() => {
                let next = &attempts[index + 1];
                eprintln!(
                    "Warning: encoding failed ({error:#}); retrying with {} {}.",
                    next.gpu.short_name(),
                    next.preset
                );
            }
            Err(error) => return Err(error),
        }
    }
    let tmp = tmp.expect("a stealth write attempt succeeded");
    let seen = publish(tmp, output)?;
    if let Some(journal) = journal {
        journal.remove();
    }
    Ok(Made { frames, seen })
}

/// Recognises a background video, also after a restart.
fn place_and_age(path: &Path) -> (PathBuf, u64, u128) {
    let place = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let (size, age) = Source::from(path).state().unwrap_or_default();
    (place, size, age)
}

/// The part of a stealth encode that `--optimise` may choose.
#[derive(Clone, Debug)]
struct StealthEncoder {
    gpu: video::Gpu,
    preset: String,
    crf: u8,
}

/// What stays the same while `--optimise` compares encoders.
struct StealthProbe<'a> {
    layer: &'a stealth::Layer,
    fps: u8,
    parity: usize,
    intra: bool,
    configured: &'a StealthEncoder,
    fixed_preset: bool,
    fixed_crf: bool,
}

/// Names a stealth profile in the calibration file: every setting besides the
/// encoder that decides speed, size or readability. The background counts by
/// content, because busy footage compresses very differently from calm footage.
fn stealth_profile(background: &Path, probe: &StealthProbe, threads: usize) -> Result<String> {
    const SAMPLE: u64 = 1024 * 1024;
    let mut file = File::open(background)?;
    let length = file.metadata()?.len();
    let mut start = Vec::new();
    Read::by_ref(&mut file)
        .take(SAMPLE)
        .read_to_end(&mut start)?;
    let mut hash = Sha256::new();
    hash.update(length.to_le_bytes());
    hash.update(&start);
    file.seek(std::io::SeekFrom::Start(length.saturating_sub(SAMPLE)))?;
    start.clear();
    file.take(SAMPLE).read_to_end(&mut start)?;
    hash.update(&start);
    let background: String = hash.finalize()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let (width, height) = probe.layer.size();
    let fixed = |fixed: bool, value: &dyn std::fmt::Display| {
        if fixed {
            value.to_string()
        } else {
            "any".to_owned()
        }
    };
    Ok(format!(
        "{}x{} layer={} block={} bits={} intensity={} parity={} fps={} intra={} threads={threads} gpu={} preset={} crf={} background={background}",
        width,
        height,
        probe.layer.version(),
        probe.layer.block(),
        probe.layer.symbol_bits(),
        probe.layer.intensity(),
        probe.parity,
        probe.fps,
        u8::from(probe.intra),
        probe.configured.gpu.short_name(),
        fixed(probe.fixed_preset, &probe.configured.preset),
        fixed(probe.fixed_crf, &probe.configured.crf),
    ))
}

/// Measures real stealth encodes over the user's own background with every
/// usable encoder and a range of presets, and returns the best one that
/// restored its payload exactly. The layer itself (block size, intensity,
/// density) is never changed: it decides how visible and robust the video is.
/// `None` keeps the configured encoder.
fn optimise_for_stealth(
    tools: &video::Tools,
    layer: StealthLayer,
    options: &Encoding,
    probe: &StealthProbe,
    ctx: &Ctx,
) -> Result<Option<StealthEncoder>> {
    let target = options.optimise_target(ctx.config);
    if target == Target::Off {
        return Ok(None);
    }
    let fingerprint = diag::fingerprint(&tools.ffmpeg);
    let profile = stealth_profile(layer.background, probe, tools.threads)?;
    let mut calibration = match Calibration::load(ctx.calibration) {
        Ok(Some(saved)) if saved.is_fresh(&fingerprint) => saved,
        _ => Calibration::new(fingerprint),
    };
    if calibration.choose_stealth(target, &profile).is_none() {
        let rows = measure_stealth(tools, layer, options, probe, &profile, ctx);
        worker::check()?;
        calibration.set_stealth(&profile, &rows?);
        if let Err(error) = calibration.save(ctx.calibration) {
            eprintln!(
                "Warning: the calibration could not be saved ({error:#}); the results are used for this run only."
            );
        }
    }
    let Some(best) = calibration.choose_stealth(target, &profile) else {
        eprintln!(
            "Warning: no measured encoder restored this stealth layer; keeping the configured settings."
        );
        return Ok(None);
    };
    let result = &best.result;
    eprintln!(
        "Optimised for {}: {} with preset {} and {} {} ({:.1}s per MiB, video {:.1}x the file size in the measurement).",
        target.label(),
        result.backend,
        best.preset,
        probe.layer.quality_name(),
        best.crf,
        (result.encode_s + result.decode_s) * 1_048_576.0 / result.payload.max(1) as f64,
        result.mp4 as f64 / result.payload.max(1) as f64,
    );
    Ok(
        video::Gpu::from_name(&result.backend).map(|gpu| StealthEncoder {
            gpu,
            preset: best.preset.clone(),
            crf: best.crf,
        }),
    )
}

fn measure_stealth(
    tools: &video::Tools,
    layer: StealthLayer,
    options: &Encoding,
    probe: &StealthProbe,
    profile: &str,
    ctx: &Ctx,
) -> Result<Vec<calibrate::Stealth>> {
    // Enough frames for a stable size and speed, few enough to stay quick.
    // A lattice frame carries over ten times as much.
    let data_frames = match probe.layer {
        stealth::Layer::Pairs(_) => 96,
        stealth::Layer::Lattice(_) => 28,
    };
    const CPU_PRESETS: [&str; 5] = ["ultrafast", "veryfast", "faster", "medium", "slow"];
    // Hardware encoders fold the x264 names into about three speeds.
    const GPU_PRESETS: [&str; 3] = ["ultrafast", "medium", "slow"];

    let configured = probe.configured;
    let mut candidates: Vec<(StealthEncoder, Option<u8>)> = Vec::new();
    let backends = match configured.gpu {
        video::Gpu::Auto => {
            let mut backends = tools.available_backends();
            backends.push(video::Gpu::Off);
            backends
        }
        fixed => vec![fixed],
    };
    for gpu in backends {
        let hardware = gpu != video::Gpu::Off;
        if hardware && !tools.usable(gpu) {
            continue;
        }
        let presets = match (probe.fixed_preset, hardware) {
            (true, _) => &[configured.preset.as_str()][..],
            (false, true) => &GPU_PRESETS,
            (false, false) => &CPU_PRESETS,
        };
        for preset in presets {
            // The safe CRF was measured with x264. Give other encoders some
            // margin, and one more try when that was still too lossy.
            let (crf, retry) = if hardware && !probe.fixed_crf {
                let crf = configured.crf.saturating_sub(2);
                (crf, Some(crf.saturating_sub(4)))
            } else {
                let retry = (!probe.fixed_crf).then(|| configured.crf.saturating_sub(3));
                (configured.crf, retry)
            };
            let encoder = StealthEncoder {
                gpu,
                preset: (*preset).to_owned(),
                crf,
            };
            candidates.push((encoder, retry));
        }
    }

    let temp = tempfile::tempdir().context("could not create a calibration directory")?;
    let payload = temp.path().join("payload.bin");
    let bytes = (data_frames * probe.layer.frame_bytes() * (255 - probe.parity) / 255) as u64;
    generate_bytes(&payload, bytes)?;
    eprintln!(
        "Measuring {} encoders with this background (once per background and layer)...",
        candidates.len()
    );
    let quiet = Ctx {
        config: ctx.config,
        calibration: ctx.calibration,
        quiet: true,
    };
    let measuring = worker::Measuring::start();
    let run = |encoder: &StealthEncoder, name: usize| -> Result<calibrate::Stealth> {
        let run_tools = video::Tools {
            gpu: encoder.gpu,
            ..tools.clone()
        };
        let mut settings = options.clone();
        settings.optimise = Some(Target::Off);
        settings.preset = Some(encoder.preset.clone());
        settings.crf = Some(encoder.crf);
        let video_path = temp.path().join(format!("{name}-{}.mp4", encoder.crf));
        let restored = video_path.with_extension("bin");
        let started = Instant::now();
        let Made { frames, .. } = encode_stealth(
            &run_tools,
            payload.as_path().into(),
            &video_path,
            StealthLayer {
                // A chosen block size keeps the layer of a tiny file.
                block: match probe.layer {
                    stealth::Layer::Pairs(geometry) => Some(geometry.block as u16),
                    stealth::Layer::Lattice(_) => None,
                },
                no_audio: true,
                ..layer
            },
            &Password::none(),
            true,
            settings,
            &quiet,
        )?;
        let encode_s = started.elapsed().as_secs_f64();
        let mp4 = fs::metadata(&video_path)?.len();
        let started = Instant::now();
        let (width, height) = probe.layer.size();
        decode_stealth(
            &run_tools,
            &video_path,
            &Restoring {
                password: &Password::none(),
                options: DecodeOptions {
                    strict: true,
                    ..DecodeOptions::default()
                },
                goal: Goal::file(&restored),
                found: OnceLock::new(),
            },
            width,
            height,
        )?;
        let decode_s = started.elapsed().as_secs_f64();
        ensure!(
            files_equal(&payload, &restored)?,
            "the restored payload differs"
        );
        let _ = fs::remove_file(&video_path);
        let _ = fs::remove_file(&restored);
        Ok(calibrate::Stealth {
            profile: profile.to_owned(),
            preset: encoder.preset.clone(),
            crf: encoder.crf,
            result: calibrate::Measurement {
                backend: encoder.gpu.short_name().to_owned(),
                intra: probe.intra,
                chroma: false,
                frames,
                payload: bytes,
                encode_s,
                decode_s,
                mp4,
            },
        })
    };
    let mut rows = Vec::new();
    let total = candidates.len();
    for (index, (mut encoder, retry)) in candidates.into_iter().enumerate() {
        measuring.step(index + 1, total);
        let mut outcome = run(&encoder, index);
        worker::check()?;
        if let (Err(_), Some(crf)) = (&outcome, retry) {
            encoder.crf = crf;
            outcome = run(&encoder, index);
            worker::check()?;
        }
        let name = format!(
            "{} {} {} {}",
            encoder.gpu.short_name(),
            encoder.preset,
            probe.layer.quality_name(),
            encoder.crf
        );
        match outcome {
            Ok(row) => {
                let result = &row.result;
                eprintln!(
                    "  [{}/{total}] {name}: {:.1}s encode, {:.1}s decode, {:.1}x size",
                    index + 1,
                    result.encode_s,
                    result.decode_s,
                    result.mp4 as f64 / bytes as f64
                );
                rows.push(row);
            }
            Err(error) => eprintln!("  [{}/{total}] {name}: not usable ({error:#})", index + 1),
        }
    }
    Ok(rows)
}

fn quick_calibration(tools: &video::Tools, options: &Encoding, ctx: &Ctx) -> Result<Calibration> {
    let temp = tempfile::tempdir().context("could not create a calibration directory")?;
    let payload = temp.path().join("calibration.bin");
    generate_payload(&payload, CALIBRATION_PAYLOAD_MIB)?;
    eprintln!(
        "Calibrating the encoders with {:.0} MiB of generated payload...",
        CALIBRATION_PAYLOAD_MIB
    );
    let bytes = file_size(&payload)?;
    let rows = run_matrix(tools, &payload, bytes, options, true, ctx);
    worker::check()?;
    let calibration = calibration_from(diag::fingerprint(&tools.ffmpeg), &rows, ctx.calibration);
    if let Err(error) = calibration.save(ctx.calibration) {
        eprintln!(
            "Warning: the calibration could not be saved ({error:#}); the results are used for this run only."
        );
    }
    Ok(calibration)
}

/// Rewrites the settings with the best measured backend and frame mode for
/// this machine, calibrating on the fly when the saved results are missing
/// or refer to different hardware. `Off` keeps the configured settings.
fn apply_optimisation(
    tools: &mut video::Tools,
    settings: &video::Settings,
    options: &Encoding,
    ctx: &Ctx,
) -> video::Settings {
    let target = options.optimise_target(ctx.config);
    if target == Target::Off {
        return settings.clone();
    }
    if !ctx.quiet {
        eprintln!("Optimising video encoding for {}...", target.label());
    }
    let fingerprint = diag::fingerprint(&tools.ffmpeg);
    let calibration = match Calibration::load(ctx.calibration) {
        Ok(Some(saved)) if saved.is_fresh(&fingerprint) && saved.has_cells() => saved,
        _ => match quick_calibration(tools, options, ctx) {
            Ok(fresh) => fresh,
            Err(error) => {
                eprintln!(
                    "Warning: calibration failed ({error:#}); using the configured settings."
                );
                return settings.clone();
            }
        },
    };
    let chosen = match calibration.choose(
        target,
        forced_backend(tools.gpu),
        options.intra,
        options.chroma,
    ) {
        Some(measurement) => measurement,
        None => {
            if !ctx.quiet {
                eprintln!(
                    "No measured candidate matches the configured settings; keeping {} {}.",
                    tools.gpu.short_name(),
                    mode_name(settings.intra, settings.chroma)
                );
            }
            return settings.clone();
        }
    };
    if !ctx.quiet {
        eprintln!(
            "Using {}{} for this machine ({:.2}s per {:.0} MiB, {:.0}% file size in the benchmark).",
            chosen.backend,
            match mode_name(chosen.intra, chosen.chroma) {
                "base" => String::new(),
                label => format!(" {label}"),
            },
            chosen.encode_s + chosen.decode_s,
            chosen.payload as f64 / (1024.0 * 1024.0),
            (chosen.mp4 as f64 / chosen.payload.max(1) as f64) * 100.0
        );
    }
    if let Some(backend) = video::Gpu::from_name(&chosen.backend) {
        tools.gpu = backend;
    }
    video::Settings {
        chroma: chosen.chroma,
        intra: chosen.intra,
        ..settings.clone()
    }
}

/// The stored name, changed where it is not safe on every system.
fn safe_name(name: &str) -> String {
    if restorable_name(name).is_ok() {
        return name.to_owned();
    }
    let safe = name.replace(
        |letter: char| letter.is_control() || "/\\:<>\"|?*".contains(letter),
        "_",
    );
    // Also for names that Windows reserves, such as `con.txt`.
    let safe = format!("_{}", safe.trim_end_matches(['.', ' ']));
    match restorable_name(&safe) {
        Ok(_) => safe,
        Err(_) => "restored".to_owned(),
    }
}

fn restorable_name(name: &str) -> Result<&str> {
    ensure!(
        name != "."
            && name != ".."
            && !name.ends_with(['.', ' '])
            && !name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            && !name.chars().any(char::is_control),
        "stored filename is not safe to restore; use an explicit output filename"
    );
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].into_iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    ensure!(
        !numbered_device
            && !matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ),
        "stored filename is a device name; use an explicit output filename"
    );
    Ok(name)
}

/// What to do with the file in a video.
enum Goal<'a> {
    Restore {
        output: &'a Path,
        /// Use the stored name, also when the output has a name.
        restore_name: bool,
        /// The files to restore from a package; empty means all.
        only: &'a [String],
    },
    /// Only read it, and compare it with this.
    Check(Option<Source<'a>>),
    /// Stop as soon as it is known what is in the video.
    Describe,
    /// Show the files to somebody, without writing them.
    Look {
        eye: look::Shared,
        /// The files from a package; empty means all.
        only: &'a [String],
    },
}

impl<'a> Goal<'a> {
    fn file(output: &'a Path) -> Self {
        Self::Restore {
            output,
            restore_name: false,
            only: &[],
        }
    }
}

struct Restoring<'a> {
    password: &'a Password,
    options: DecodeOptions,
    goal: Goal<'a>,
    /// The kind of video, as soon as it is known.
    found: OnceLock<Found>,
}

/// A kind of video.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Found {
    Compact,
    Cells,
    /// With its options, as far as the video shows them.
    Stealth {
        dense: bool,
        intensity: Option<u16>,
    },
    Online {
        plain: bool,
        intensity: u16,
    },
}

/// What came out of a video.
#[derive(Debug, Default)]
struct Restored {
    /// The restored file; absent for a part, and when nothing had to be kept.
    path: Option<PathBuf>,
    /// The stored name.
    name: Option<String>,
    part: Option<format::Part>,
    /// Whether there are several files in it.
    package: bool,
    /// Whether it has a password.
    sealed: bool,
    /// The files, before they have their place.
    folder: Option<Unpacked>,
    /// What is in a package, when only that was the question.
    items: Vec<package::Item>,
}

/// The files of a package, in a temporary folder.
#[derive(Debug)]
struct Unpacked {
    folder: tempfile::TempDir,
    /// The only file that somebody wanted.
    single: Option<PathBuf>,
}

/// Stops the work because nothing else is needed. Not a failure.
#[derive(Debug)]
struct Enough(Restored);

impl std::fmt::Display for Enough {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("nothing else is needed")
    }
}

impl std::error::Error for Enough {}

impl Restoring<'_> {
    /// The folder for the file and for temporary files.
    fn dir(&self) -> &Path {
        match &self.goal {
            Goal::Restore { output, .. } if output.is_dir() => output,
            Goal::Restore { output, .. } => parent(output),
            _ => Path::new("."),
        }
    }

    /// Gives a restored file its place.
    fn keep(&self, (file, mut restored): (Option<NamedTempFile>, Restored)) -> Result<Restored> {
        if let Some(unpacked) = restored.folder.take() {
            restored.path = Some(self.publish_folder(unpacked, restored.name.clone())?);
            return Ok(restored);
        }
        let Some(file) = file else {
            return Ok(restored);
        };
        match &restored.part {
            Some(part) => parts::keep(file, self.dir(), part)?,
            None => restored.path = Some(self.publish(file, restored.name.clone())?),
        }
        Ok(restored)
    }

    fn publish(&self, file: NamedTempFile, name: Option<String>) -> Result<PathBuf> {
        let destination = self.destination(name)?;
        publish(file, &destination)?;
        Ok(destination)
    }

    fn destination(&self, name: Option<String>) -> Result<PathBuf> {
        let Goal::Restore {
            output,
            restore_name,
            ..
        } = &self.goal
        else {
            bail!("internal error: this job makes no file");
        };
        destination_for(name, output, self.dir(), output.is_dir(), *restore_name)
    }

    fn publish_folder(&self, unpacked: Unpacked, name: Option<String>) -> Result<PathBuf> {
        let Unpacked { folder, single } = unpacked;
        let (from, name) = match &single {
            Some(file) => {
                let name = file.file_name().map(|name| name.to_string_lossy());
                (file.as_path(), name.map(String::from))
            }
            None => (folder.path(), name),
        };
        let destination = self.destination(name)?;
        // A rename may replace an empty folder.
        check_output(&destination)?;
        if single.is_none() {
            open_folder(from)?;
        }
        let failed = || format!("could not publish {}", destination.display());
        if single.is_some() {
            // Never replaces a file that appeared in the meantime.
            tempfile::TempPath::try_from_path(from)?
                .persist_noclobber(&destination)
                .with_context(failed)?;
        } else {
            // This can only replace a folder that is empty.
            fs::rename(from, &destination).with_context(failed)?;
            // It has another name now, so there is nothing to clean up.
            let _ = folder.keep();
        }
        Ok(destination)
    }

    fn only(&self) -> &[String] {
        match &self.goal {
            Goal::Restore { only, .. } | Goal::Look { only, .. } => only,
            _ => &[],
        }
    }

    /// A temporary folder for the files of a package, and who writes them.
    fn unpacker(&self) -> Result<(tempfile::TempDir, package::Unpacker)> {
        let folder = private_folder(self.dir())?;
        let unpacker = package::Unpacker::new(Some(folder.path().to_owned()), self.only());
        Ok((folder, unpacker))
    }
}

/// Gives a temporary folder, which only this user can open, the usual rights.
fn open_folder(folder: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A new folder shows what is usual here.
        let example = folder.with_extension("rights");
        fs::create_dir(&example)?;
        let mode = fs::metadata(&example).map(|about| about.permissions().mode());
        fs::remove_dir(&example)?;
        fs::set_permissions(folder, fs::Permissions::from_mode(mode?))?;
    }
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct DecodeOptions {
    width: Option<usize>,
    height: Option<usize>,
    block: Option<usize>,
    /// Stealth: fail instead of repairing with second readings.
    strict: bool,
}

const NOT_A_FILE2VIDEO_VIDEO: &str = "not a file2video video; wrong layout or damaged first frame";

/// Decodes a regular (cell-based) video, and falls back to the blind stealth
/// decoder automatically when the first frame carries no cell layout.
fn decode(tools: &video::Tools, input: &Path, job: &Restoring) -> Result<Restored> {
    match find_and_decode(tools, input, job) {
        Err(error) => error.downcast::<Enough>().map(|enough| enough.0),
        done => done,
    }
}

fn find_and_decode(tools: &video::Tools, input: &Path, job: &Restoring) -> Result<Restored> {
    file_size(input)?;
    let options = &job.options;
    if let Goal::Restore {
        output,
        restore_name: false,
        ..
    } = &job.goal
        && !output.is_dir()
    {
        check_output(output)?;
    }
    details::begin(None);
    if let Some(reader) = direct::Reader::open_file(input)? {
        return restore_direct(reader, job);
    }
    let (width, height) = if let Some((width, height)) = options.width.zip(options.height) {
        format::validate_resolution(width, height)?;
        (width, height)
    } else {
        let video = describe(tools, input)?;
        (video.width, video.height)
    };
    if let Some(done) = decode_direct(tools, input, job, width, height)? {
        return Ok(done);
    }
    // Another kind of video may show itself in the meantime.
    let (regular, online) = std::thread::scope(|scope| {
        let online = scope.spawn(|| online::detect(tools, input, width, height, true));
        let regular = decode_regular(tools, input, job, width, height);
        (regular, online.join())
    });
    match regular {
        Err(error) if error.to_string().contains(NOT_A_FILE2VIDEO_VIDEO) => {}
        result => return result,
    }
    if let Ok(Ok(Some(header))) = online {
        return decode_online(tools, input, job, header);
    }
    eprintln!("Not a regular file2video video; trying the stealth decoder...");
    match decode_stealth(tools, input, job, width, height) {
        Err(error) if error.to_string().contains(stealth::NOT_STEALTH) => {
            let Some(header) = online::detect(tools, input, width, height, false)? else {
                eprintln!(
                    "If this video was made with --online in an unusual size, give that size with --width and --height."
                );
                return Err(error);
            };
            decode_online(tools, input, job, header)
        }
        result => result,
    }
}

/// Restores a file whose bytes are the pixels; `None` for other formats.
fn decode_direct(
    tools: &video::Tools,
    input: &Path,
    job: &Restoring,
    width: usize,
    height: usize,
) -> Result<Option<Restored>> {
    let mut process = tools.decode(input)?;
    let pipe = process
        .child
        .stdout
        .take()
        .context("missing FFmpeg stdout")?;
    let pictures = direct::Pictures::Pipe(video::Prefetch::new(pipe));
    let Some(reader) = direct::Reader::open(pictures, width, height)? else {
        return Ok(None);
    };
    restore_direct(reader, job).map(Some)
}

fn restore_direct(mut reader: direct::Reader, job: &Restoring) -> Result<Restored> {
    let (parity, words) = (reader.parity(), reader.words());
    let _ = job.found.set(Found::Compact);
    show_contents("compact, the bytes are the pixels", parity);
    let codec = ecc::Codec::new(parity);
    let mut stream = codec.reader(&mut reader, words * (255 - parity) as u64);
    let mut ecc_header = [0; ECC_SIZE];
    stream.read_exact(&mut ecc_header)?;
    let protected = ECC_SIZE as u64 + words * 255;
    let layout = Layout::parse(&ecc_header, parity, protected, true)?;
    let restored = decrypt_staged(stream, layout, job)?;
    job.keep(restored)
}

fn decode_regular(
    tools: &video::Tools,
    input: &Path,
    job: &Restoring,
    width: usize,
    height: usize,
) -> Result<Restored> {
    let mut process = tools.decode(input)?;
    let pipe = process
        .child
        .stdout
        .take()
        .context("missing FFmpeg stdout")?;
    let (mut frames, parity, protected) =
        video::Source::open(video::Prefetch::new(pipe), width, height, job.options.block)?;
    let chroma = frames.chroma();
    let grid = frames.grid();
    let cell_bits = frames.cell_bits();
    let _ = job.found.set(Found::Cells);
    show_contents(&cells_text(cell_bits, chroma), parity);
    let codec = ecc::Codec::new(parity);
    let mut ecc_header = [0; ECC_SIZE];
    let (mut reader, layout) = if frames.compact() {
        // Plain allowance for the codewords: words carry 255 - parity data
        // bytes each, which is all the encoder ever wrote.
        let words = (protected - ECC_SIZE as u64) / 255;
        let mut stream = codec.reader(&mut frames, words * (255 - parity) as u64);
        stream.read_exact(&mut ecc_header)?;
        let layout = Layout::parse(&ecc_header, parity, protected, true)?;
        (stream, layout)
    } else {
        frames.read_exact(&mut ecc_header)?;
        let layout = Layout::parse(&ecc_header, parity, protected, false)?;
        (codec.reader(&mut frames, layout.encrypted), layout)
    };
    reader
        .input_mut()
        .set_frames(layout.frames(grid, cell_bits, chroma));
    let restored = decrypt_staged(reader, layout, job)?;
    frames.finish()?;
    process.finish()?;
    job.keep(restored)
}

fn decode_stealth(
    tools: &video::Tools,
    input: &Path,
    job: &Restoring,
    width: usize,
    height: usize,
) -> Result<Restored> {
    let mut process = tools.decode(input)?;
    let pipe = process
        .child
        .stdout
        .take()
        .context("missing FFmpeg stdout")?;
    let mut reader = stealth::AnyReader::open(video::Prefetch::new(pipe), width, height)?;
    reader.set_strict(job.options.strict);
    let parity = reader.parity();
    let protected = reader.protected();
    let _ = job.found.set(reader.found());
    show_contents("stealth", parity);
    let codec = ecc::Codec::new(parity);
    // Plain allowance for the codewords: words carry 255 - parity data
    // bytes each, which is all the encoder ever wrote.
    let words = (protected - ECC_SIZE as u64) / 255;
    let mut stream = codec.reader(&mut reader, words * (255 - parity) as u64);
    let mut ecc_header = [0; ECC_SIZE];
    stream.read_exact(&mut ecc_header)?;
    let layout = Layout::parse(&ecc_header, parity, protected, true)?;
    let restored = decrypt_staged(stream, layout, job)?;
    reader.finish()?;
    process.finish()?;
    job.keep(restored)
}

/// Validates and stages the plaintext from an ECC reader; the reader must
/// already sit at the first codeword byte. The 128-byte video header says
/// whether the bytes that follow are still to be decrypted.
fn decode_online(
    tools: &video::Tools,
    input: &Path,
    job: &Restoring,
    header: online::Header,
) -> Result<Restored> {
    eprintln!(
        "Found a video for websites, made at {}x{}.",
        header.width, header.height
    );
    let _ = job.found.set(Found::Online {
        plain: header.plain,
        intensity: online::chosen(&header).into(),
    });
    show_contents(
        &format!(
            "{}, made at {}x{}, a new pattern every {} frames",
            if header.plain {
                "for websites"
            } else {
                "stealth for websites"
            },
            header.width,
            header.height,
            header.hold
        ),
        usize::from(header.parity),
    );
    // Only the start is needed to say what is in it.
    let whole = !matches!(job.goal, Goal::Describe | Goal::Look { .. });
    let plan = whole.then(|| online::Plan::new(tools, input, &header));
    if let Some(plan) = plan.flatten() {
        let mut reader = online::Reader::sections(plan, header);
        let restored = restore_online(&mut reader, &header, job);
        // The times in a strange video may be wrong, or the computer cannot
        // run so many programs. Reading from start to end needs neither.
        if restored.is_ok() || !reader.may_differ() || worker::cancelled() {
            let restored = restored?;
            drop(reader);
            // That may have taken a moment.
            worker::check()?;
            return job.keep(restored);
        }
        // Ends the other programs first.
        drop(reader);
        details::again();
        eprintln!("Trying again, from start to end...");
    }
    let size = (header.width, header.height);
    let every = online::every(tools, input, &header);
    let mut process = tools.decode_scaled(input, size, video::Take::Every(every))?;
    let pipe = process
        .child
        .stdout
        .take()
        .context("missing FFmpeg stdout")?;
    let mut reader = online::Reader::new(video::Prefetch::new(pipe), header, every);
    let restored = restore_online(&mut reader, &header, job)?;
    drop(reader);
    drop(process);
    // That may have taken a moment too.
    worker::check()?;
    job.keep(restored)
}

fn restore_online(
    reader: &mut online::Reader,
    header: &online::Header,
    job: &Restoring,
) -> Result<(Option<NamedTempFile>, Restored)> {
    let parity = usize::from(header.parity);
    let codec = ecc::Codec::new(parity);
    let restored = (|| {
        let plain = u64::from(header.words) * (255 - parity) as u64;
        let mut stream = codec.reader(&mut *reader, plain);
        let mut ecc_header = [0; ECC_SIZE];
        stream.read_exact(&mut ecc_header)?;
        let layout = Layout::parse(&ecc_header, parity, header.protected(), true)?;
        decrypt_staged(stream, layout, job)
    })();
    reader.report();
    if reader.broken() > 0 {
        eprintln!(
            "Warning: {} parts of the video were too damaged for the first error correction.",
            reader.broken()
        );
    }
    restored
}

fn cells_text(bits: u8, chroma: bool) -> String {
    format!(
        "cells, {} levels of brightness{}",
        1 << bits,
        if chroma { " and colour" } else { "" }
    )
}

/// Shows what kind of video was found.
fn show_contents(kind: &str, parity: usize) {
    details::fact(Group::Contents, "Kind", kind);
    report::set("kind", kind);
    show_correction(Group::Contents, parity);
}

fn decrypt_staged<R: ecc::Reread + Send>(
    mut reader: ecc::Reader<'_, R>,
    layout: Layout,
    job: &Restoring,
) -> Result<(Option<NamedTempFile>, Restored)> {
    let mut header = [0; CRYPTO_SIZE];
    reader.read_exact(&mut header)?;
    let header = crypto::Header::parse(&header, layout.encrypted - CRYPTO_SIZE as u64)?;
    details::fact(
        Group::Contents,
        "Encryption",
        &if let Some(lock) = &header.lock {
            format!("AES-256-GCM, the key takes {}", lock.kdf)
        } else {
            "none, anyone with the video can restore the file".to_owned()
        },
    );
    if matches!(job.goal, Goal::Describe) {
        let inside = describe_payload(&mut reader, &header, job.password)?;
        bail!(Enough(Restored {
            sealed: header.sealed(),
            ..inside
        }));
    }
    // Ask for a password only when the video actually carries ciphertext.
    let asked = Instant::now();
    let password = match header.sealed() {
        true => Some(job.password.get(false)?),
        false => None,
    };
    details::pause(asked);
    let dir = job.dir();
    let looking = match &job.goal {
        Goal::Look { eye, .. } => Some(eye.clone()),
        _ => None,
    };
    let (tmp, target) = match job.goal {
        Goal::Check(None) | Goal::Describe => (None, Destination::Nothing),
        Goal::Check(Some(source)) => (None, Destination::Compare(Original::new(source))),
        // Until it is known how many files there are.
        Goal::Look { .. } => (None, Destination::Nothing),
        Goal::Restore { .. } => {
            let tmp = temporary(dir)?;
            let file = tmp.as_file().try_clone()?;
            (Some(tmp), Destination::File(file))
        }
    };
    let restoring = tmp.is_some();
    let mut folder = None;
    // With a wrong password these bytes mean nothing, and that is the better
    // explanation.
    let mut refused = None;
    let mut refuse = |error: anyhow::Error| match header.sealed() {
        true => {
            refused = Some(error);
            Ok(Some(Destination::Nothing))
        }
        false => Err(error),
    };
    // An earlier job may have restored this part already.
    let inspect = |metadata: &format::Metadata| {
        if let Some(part) = metadata.part {
            details::fact(Group::Contents, "Part", &part_text(&part));
            if restoring && parts::is_waiting(dir, &part, metadata.original) {
                bail!(Enough(Restored {
                    name: metadata.name.map(str::to_owned),
                    part: Some(part),
                    package: metadata.package,
                    ..Restored::default()
                }));
            }
            ensure!(
                looking.is_none(),
                "this is one part of a file in several videos; restore all of them first"
            );
        } else if let Some(eye) = &looking {
            if metadata.package {
                let unpacker = package::Unpacker::watched(eye.clone(), job.only());
                return Ok(Some(Destination::Package(Box::new(unpacker))));
            }
            let name = metadata.name.unwrap_or("file");
            if job.only().iter().any(|only| only != name) {
                return refuse(anyhow::anyhow!(
                    "{} {} in this video; it has one file: {name}",
                    package::NOT_THERE,
                    job.only().join(", ")
                ));
            }
            look::with(eye, |eye| eye.start(name, metadata.original))?;
            return Ok(Some(Destination::Look(eye.clone())));
        } else if restoring && metadata.package {
            let (place, unpacker) = job.unpacker()?;
            folder = Some(place);
            return Ok(Some(Destination::Package(Box::new(unpacker))));
        }
        if restoring {
            if !metadata.package && !job.only().is_empty() {
                return refuse(anyhow::anyhow!(
                    "--only is for videos with several files, and this one has one file"
                ));
            }
            space::ensure(dir, metadata.original, "the file")?;
        }
        Ok(None)
    };
    let mut restorer = Restorer::new(target, header.size, Box::new(inspect));
    crypto::unseal(
        &header,
        password.as_ref().map(|password| password.as_slice()),
        |out| reader.read_exact(out),
        |data| restorer.write(data),
    )?;
    let done = restorer.finish();
    if let Some(error) = refused {
        return Err(error);
    }
    let done = done?;
    if let Some(eye) = looking.as_ref().filter(|_| !done.package) {
        look::with(eye, |eye| eye.end())?;
    }
    let single = done.single;
    let restored = Restored {
        name: done.name,
        part: done.part,
        package: done.package,
        sealed: header.sealed(),
        folder: folder.map(|folder| Unpacked { folder, single }),
        ..Restored::default()
    };
    Ok((tmp, restored))
}

fn part_text(part: &format::Part) -> String {
    format!(
        "{} of {}, of a file of {}",
        part.index + 1,
        part.count,
        details::exact_size(part.total)
    )
}

/// Shows the name and the size of the file in a video.
fn describe_payload<R: ecc::Reread + Send>(
    reader: &mut ecc::Reader<'_, R>,
    header: &crypto::Header,
    password: &Password,
) -> Result<Restored> {
    let show = |name: &str, value: &str| details::fact(Group::Contents, name, value);
    report::set("password", header.sealed());
    if header.sealed() && !password.is_given() {
        show(
            "File",
            &format!(
                "about {}; the name is only visible with the password",
                details::exact_size(header.size)
            ),
        );
        return Ok(Restored::default());
    }
    let password = match header.sealed() {
        true => Some(password.get(false)?),
        false => None,
    };
    // Room for everything in front of the contents, and whole blocks.
    const LONGEST: u64 = 8192;
    const { assert!(format::META_SIZE + format::MAX_NAME + 64 <= LONGEST as usize) };
    let mut start = Zeroizing::new(vec![0; header.size.min(LONGEST) as usize]);
    reader.read_exact(&mut start)?;
    let peek = crypto::Peek::new(
        header,
        password.as_ref().map(|password| password.as_slice()),
    )?;
    peek.at(0, &mut start);
    let metadata = format::parse_metadata(&start, header.size)?;
    let Some(name) = metadata.name else {
        ensure!(
            !header.sealed(),
            "authentication failed: wrong password, or a video from a very old version"
        );
        show("File", &details::exact_size(header.size));
        report::set("size", header.size);
        return Ok(Restored::default());
    };
    show("File name", name);
    show("File", &details::exact_size(metadata.original));
    report::set("name", name);
    report::set("size", metadata.original);
    if let Some(part) = &metadata.part {
        show("Part", &part_text(part));
        report::set("part", u64::from(part.index) + 1);
        report::set("parts", u64::from(part.count));
        report::set("total", part.total);
    }
    show(
        "Stored as",
        &payload::stored_text(
            header.size,
            metadata.original,
            metadata.method,
            metadata.photos.is_some(),
        ),
    );
    let inside = Restored {
        name: Some(name.to_owned()),
        part: metadata.part,
        package: metadata.package,
        ..Restored::default()
    };
    if !metadata.package {
        if metadata.part.is_none() {
            worker::send("single", &[&name, &metadata.original]);
        }
        return Ok(inside);
    }
    if metadata.part.is_some_and(|part| part.index > 0) {
        show("Contents", "several files; the first part has the list");
        return Ok(inside);
    }
    // Read on until the whole list is there.
    let list = package::Unpacker::new(None, &[]);
    let seen = list.seen();
    let take = || seen.lock().ok()?.take();
    let inspect = Box::new(|_: &format::Metadata| Ok(None));
    let target = Destination::Package(Box::new(list));
    let mut restorer = Restorer::new(target, header.size, inspect);
    restorer.write(&start)?;
    let mut at = start.len() as u64;
    let items = loop {
        if let Some(items) = take() {
            break items;
        }
        worker::check()?;
        if at == header.size {
            restorer.finish()?;
            break take().context("the list of files is damaged")?;
        }
        let count = (header.size - at).min(CHUNK as u64) as usize;
        start.resize(count, 0);
        reader.read_exact(&mut start)?;
        peek.at(at, &mut start);
        restorer.write(&start)?;
        at += count as u64;
    };
    show("Contents", &package::count_text(&items));
    Ok(Restored { items, ..inside })
}

fn destination_for(
    name: Option<String>,
    output: &Path,
    dir: &Path,
    is_dir: bool,
    restore_name: bool,
) -> Result<PathBuf> {
    match (name, is_dir, restore_name) {
        (Some(name), true, _) | (Some(name), _, true) => {
            // The window cannot know the stored name before the work is done.
            Ok(if worker::active() {
                free_path(&dir.join(safe_name(&name)))
            } else {
                dir.join(restorable_name(&name)?)
            })
        }
        (None, true, _) => bail!("video has no stored filename; specify an output filename"),
        _ => Ok(output.to_owned()),
    }
}

fn estimate(tools: &video::Tools, inputs: &[PathBuf], options: Encoding, ctx: &Ctx) -> Result<()> {
    let package = package::from(inputs, Path::new(""))?;
    let source = Source {
        path: &inputs[0],
        package: package.as_ref(),
        part: None,
    };
    let size = source.total()?;
    report::set("input", size);
    if !options.cells(ctx.config, tools.gpu) {
        return estimate_direct(source, &options, ctx);
    }
    let target = options.optimise_target(ctx.config);
    let mut optimise_note: Option<String> = None;
    if target != Target::Off {
        let fingerprint = diag::fingerprint(&tools.ffmpeg);
        optimise_note = Some(match Calibration::load(ctx.calibration) {
            Ok(Some(saved)) if saved.is_fresh(&fingerprint) && saved.has_cells() => {
                let forced = forced_backend(tools.gpu);
                match saved.choose(target, forced, options.intra, options.chroma) {
                    Some(measurement) => format!(
                        "Optimising for {} would use: {} {}.",
                        target.label(),
                        measurement.backend,
                        mode_name(measurement.intra, measurement.chroma)
                    ),
                    None => "No measured candidate matches these settings; run `file2video benchmark` with the same flags first.".to_owned(),
                }
            }
            Ok(None) => "The calibration file does not exist yet; run `file2video benchmark` to measure this machine.".to_owned(),
            Ok(Some(saved)) if !saved.has_cells() => "The regular format was not measured yet; run `file2video benchmark` to measure this machine.".to_owned(),
            Ok(Some(_)) => "The calibration file refers to other hardware; run `file2video benchmark` to measure this machine again.".to_owned(),
            Err(error) => format!(
                "The calibration file could not be read ({error:#}); run `file2video benchmark` to recreate it."
            ),
        });
    }
    let (settings, parity) = options.resolve(ctx.config)?;
    let metadata = source.metadata()?.len() as u64;
    let encrypted = size
        .checked_add(metadata + CRYPTO_SIZE as u64)
        .context("input size overflow")?;
    let layout = if settings.compact {
        Layout::compact(encrypted, parity)?
    } else {
        Layout::new(encrypted, parity)?
    };
    let frames = layout.frames(settings.grid, settings.cell_bits, settings.chroma);
    report::set("frames", frames);
    report::set("seconds", frames as f64 / f64::from(settings.fps));
    if report::active() {
        return Ok(());
    }
    println!("Input:            {size} bytes");
    println!("Encrypted:        {} bytes", layout.encrypted);
    println!(
        "Video payload:    {} bytes including Reed-Solomon and transport headers",
        layout.protected + TRANSPORT_SIZE as u64
    );
    println!(
        "Grid:             {}x{} pixels, {} pixels/block",
        settings.display.width, settings.display.height, settings.display.block
    );
    if settings.compact {
        println!(
            "Video:            {}x{} pixels, one cell per pixel",
            settings.grid.width, settings.grid.height
        );
    }
    println!(
        "Cell depth:       {} luma levels per cell",
        1 << settings.cell_bits
    );
    println!("Frames:           {frames}");
    println!(
        "Duration:         {:.2} seconds at {} fps",
        frames as f64 / f64::from(settings.fps),
        settings.fps
    );
    println!("MP4 file size depends on H.264 compression and cannot be predicted exactly.");
    if let Some(note) = optimise_note {
        println!("{note}");
    }
    Ok(())
}

fn estimate_direct(source: Source, options: &Encoding, ctx: &Ctx) -> Result<()> {
    let (settings, _) = options.resolve(ctx.config)?;
    let chosen = options.ecc_symbols.or(ctx.config.ecc_symbols);
    let parity = chosen.map_or(direct::PARITY, usize::from);
    let size = source.total()?;
    let metadata = source.metadata()?.len() as u64;
    let part = source.estimate(options.photos(ctx.config))?.min(1.0);
    let packed = (size as f64 * part).ceil() as u64;
    let encrypted = packed
        .checked_add(metadata + CRYPTO_SIZE as u64)
        .context("input size overflow")?;
    let layout = Layout::compact(encrypted, parity)?;
    let (width, height) = direct::dimensions(settings.grid.width, settings.grid.height);
    let frames = direct::frames(layout.words, width, height);
    report::set("frames", frames);
    report::set("seconds", frames as f64 / f64::from(settings.fps));
    report::set("video", direct::video_bytes(frames, width, height));
    if report::active() {
        return Ok(());
    }
    println!("Input:            {size} bytes");
    if packed < size {
        println!("Compressed:       about {packed} bytes");
    }
    println!("Encrypted:        {} bytes", layout.encrypted);
    println!("Video:            {width}x{height} pixels, bytes as pixels");
    println!("Frames:           {frames}");
    println!(
        "Duration:         {:.2} seconds at {} fps",
        frames as f64 / f64::from(settings.fps),
        settings.fps
    );
    println!(
        "MP4 file size:    about {} bytes",
        direct::video_bytes(frames, width, height)
    );
    Ok(())
}

fn forced_backend(gpu: video::Gpu) -> Option<&'static str> {
    if gpu == video::Gpu::Auto {
        None
    } else {
        Some(gpu.short_name())
    }
}

fn generate_payload(path: &Path, mib: u64) -> Result<u64> {
    ensure!(mib > 0, "--size must be positive");
    generate_bytes(path, mib.saturating_mul(1024 * 1024))
}

fn generate_bytes(path: &Path, bytes: u64) -> Result<u64> {
    let mut state = 0x243f_6a88_85a3_08d3u64;
    let mut file =
        File::create(path).with_context(|| format!("could not create {}", path.display()))?;
    let mut buffer = vec![0u8; CHUNK];
    let mut left = bytes;
    while left != 0 {
        let n = (left as usize).min(buffer.len());
        let chunk = &mut buffer[..n];
        for word in chunk.as_chunks_mut::<8>().0 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            word.copy_from_slice(&state.to_le_bytes());
        }
        for byte in chunk.as_chunks_mut::<8>().1 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = state as u8;
        }
        file.write_all(chunk)
            .with_context(|| format!("could not write {}", path.display()))?;
        left -= n as u64;
    }
    Ok(bytes)
}

fn files_equal(a: &Path, b: &Path) -> Result<bool> {
    let mut left = BufReader::new(File::open(a)?);
    let mut right = BufReader::new(File::open(b)?);
    let (mut one, mut two) = ([0; 64 * 1024], [0; 64 * 1024]);
    loop {
        let l = left.read(&mut one)?;
        let r = right.read(&mut two)?;
        if l != r || one[..l] != two[..r] {
            return Ok(false);
        }
        if l == 0 {
            return Ok(true);
        }
    }
}

enum Row {
    Measured(calibrate::Measurement),
    Failed {
        failure: calibrate::Failure,
        error: String,
    },
}

/// Every usable backend for the current `--gpu` choice, ending with the
/// CPU fallback.
fn backend_list(tools: &video::Tools) -> Vec<(&'static str, video::Gpu)> {
    let mut backends: Vec<(&'static str, video::Gpu)> = Vec::new();
    if tools.gpu != video::Gpu::Off {
        if tools.gpu == video::Gpu::Auto {
            for backend in tools.available_backends() {
                backends.push((backend.short_name(), backend));
            }
        } else {
            backends.push((tools.gpu.short_name(), tools.gpu));
        }
    }
    backends.push(("cpu", video::Gpu::Off));
    backends
}

/// Encodes and decodes the payload with every backend x frame-mode
/// combination, returning one row per combination. This is the shared engine
/// for `benchmark` and for the automatic calibration inside `encode`, which
/// skips hardware encoders that do not work here instead of listing them.
fn run_matrix(
    tools: &video::Tools,
    payload: &Path,
    bytes: u64,
    base: &Encoding,
    skip_broken: bool,
    ctx: &Ctx,
) -> Vec<Row> {
    let quiet = Ctx {
        config: ctx.config,
        calibration: ctx.calibration,
        quiet: true,
    };
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => return Vec::new(),
    };
    let mut rows = Vec::new();
    let mut backends = backend_list(tools);
    if skip_broken {
        backends.retain(|&(_, gpu)| gpu == video::Gpu::Off || tools.usable(gpu));
    }
    let steps = backends.len() * MODES.len();
    let measuring = worker::Measuring::start();
    for (name, gpu) in backends {
        let run_tools = video::Tools {
            ffmpeg: tools.ffmpeg.clone(),
            ffprobe: tools.ffprobe.clone(),
            threads: tools.threads,
            gpu,
        };
        for (_, intra, chroma) in MODES {
            if worker::cancelled() {
                return rows;
            }
            measuring.step(rows.len() + 1, steps);
            let mut bench = base.clone();
            bench.optimise = Some(Target::Off);
            bench.cells = Some(true);
            bench.intra = Some(intra);
            bench.chroma = Some(chroma);
            bench.crf = None;
            bench.pbkdf2_iterations = Some(1000);
            let run = rows.len() + 1;
            let video_path = temp.path().join(format!("bench-{run}.mp4"));
            let restored = temp.path().join(format!("restored-{run}"));
            let started = Instant::now();
            let outcome = encode(
                &run_tools,
                payload.into(),
                &video_path,
                &password_for("file2video benchmark"),
                false,
                bench,
                &quiet,
            )
            .map(|Made { frames, .. }| {
                let encode_time = started.elapsed().as_secs_f64();
                let mp4 = fs::metadata(&video_path).map(|m| m.len()).unwrap_or(0);
                let decode_started = Instant::now();
                decode(
                    &run_tools,
                    &video_path,
                    &Restoring {
                        password: &password_for("file2video benchmark"),
                        options: DecodeOptions::default(),
                        goal: Goal::file(&restored),
                        found: OnceLock::new(),
                    },
                )
                .map(|_| {
                    let decode_time = decode_started.elapsed().as_secs_f64();
                    (frames, encode_time, decode_time, mp4)
                })
            });
            match outcome {
                Ok(Ok((frames, encode_time, decode_time, mp4))) => {
                    if files_equal(payload, &restored).unwrap_or(false) {
                        rows.push(Row::Measured(calibrate::Measurement {
                            backend: name.to_owned(),
                            intra,
                            chroma,
                            frames,
                            payload: bytes,
                            encode_s: encode_time,
                            decode_s: decode_time,
                            mp4,
                        }));
                    } else {
                        rows.push(Row::Failed {
                            failure: calibrate::Failure {
                                backend: name.to_owned(),
                                intra,
                                chroma,
                            },
                            error: "decoded output does not match the payload".to_owned(),
                        });
                    }
                }
                Ok(Err(error)) | Err(error) => rows.push(Row::Failed {
                    failure: calibrate::Failure {
                        backend: name.to_owned(),
                        intra,
                        chroma,
                    },
                    error: format!("{error:#}"),
                }),
            }
        }
    }
    rows
}

fn as_table(rows: &[Row], bytes: u64) {
    for row in rows {
        match row {
            Row::Measured(measurement) => println!(
                "{:<22} {:<15} {:>7} {:>8.2}s {:>10} {:>8.2}s {:>10} {:>8} MB {:>6}%",
                measurement.backend,
                mode_name(measurement.intra, measurement.chroma),
                measurement.frames,
                measurement.encode_s,
                speed(bytes, measurement.encode_s),
                measurement.decode_s,
                speed(bytes, measurement.decode_s),
                format!("{:.1}", measurement.mp4 as f64 / (1024.0 * 1024.0)),
                format!("{:.0}", (measurement.mp4 as f64 / bytes as f64) * 100.0)
            ),
            Row::Failed { failure, error } => {
                println!(
                    "{:<22} {:<15} {:>7} {:>8} {:>10} {:>8} {:>10} {:>8} MB {:>6}%",
                    failure.backend,
                    mode_name(failure.intra, failure.chroma),
                    "-",
                    "-",
                    "-",
                    "-",
                    "-",
                    "-",
                    "-"
                );
                eprintln!(
                    "{} {}: {error}",
                    failure.backend,
                    mode_name(failure.intra, failure.chroma)
                );
            }
        }
    }
}

/// The new results of the cell format, next to the stealth results that this
/// machine already saved.
fn calibration_from(fingerprint: String, rows: &[Row], saved: &Path) -> Calibration {
    let mut calibration = Calibration::new(fingerprint);
    if let Ok(Some(saved)) = Calibration::load(saved)
        && saved.is_fresh(&calibration.fingerprint)
    {
        calibration.stealth = saved.stealth;
    }
    for row in rows {
        match row {
            Row::Measured(measurement) => calibration.measurements.push(measurement.clone()),
            Row::Failed { failure, .. } => calibration.failures.push(failure.clone()),
        }
    }
    calibration
}

fn show_checked() {
    eprintln!("Checked: the video gives exactly the same bytes back.");
    details::fact(
        Group::Result,
        "Checked",
        "read back, every byte is the same as in your file",
    );
}

fn benchmark(
    tools: &video::Tools,
    input: Option<PathBuf>,
    size: u64,
    options: Encoding,
    ctx: &Ctx,
) -> Result<()> {
    let temp = tempfile::tempdir().context("could not create a benchmark directory")?;
    let payload: PathBuf = match input {
        Some(path) => path,
        None => {
            let path = temp.path().join("payload.bin");
            eprintln!("Generating {size} MiB of pseudo-random payload...");
            generate_payload(&path, size)?;
            path
        }
    };
    let bytes = file_size(&payload)?;
    println!(
        "Payload: {:.1} MB | {} fps | {} parity symbols | CRF cap 8 (intra: 6)",
        bytes as f64 / (1024.0 * 1024.0),
        options.fps.or(ctx.config.fps).unwrap_or(30),
        options.ecc_symbols.or(ctx.config.ecc_symbols).unwrap_or(32)
    );
    println!(
        "{:<22} {:<15} {:>7} {:>9} {:>10} {:>9} {:>10} {:>10} {:>7}",
        "Backend",
        "Mode",
        "Frames",
        "Enc time",
        "Enc speed",
        "Dec time",
        "Dec speed",
        "MP4",
        "Result"
    );
    let rows = run_matrix(tools, &payload, bytes, &options, false, ctx);
    as_table(&rows, bytes);
    calibration_from(diag::fingerprint(&tools.ffmpeg), &rows, ctx.calibration)
        .save(ctx.calibration)
        .with_context(|| format!("could not save {}", ctx.calibration.display()))?;
    eprintln!(
        "Calibration results saved to {}; encode with --optimise smallest|fastest|balanced to use them.",
        ctx.calibration.display()
    );
    Ok(())
}

// The estimate command never touches FFmpeg.
fn uses_video(cli: &Cli) -> bool {
    !matches!(cli.command, Operation::Estimate { .. })
}

/// Whether file2video does this job itself, so that FFmpeg may be missing.
fn needs_no_ffmpeg(cli: &Cli, config: &Config) -> Result<bool> {
    let gpu = cli.gpu.or(config.gpu).unwrap_or(video::Gpu::Auto);
    Ok(match &cli.command {
        Operation::Encode {
            stealth: None,
            online,
            settings,
            verify,
            split,
            add,
            output,
            ..
        } => {
            if *add {
                !online
                    && !settings.cells(&Config::default(), gpu)
                    && direct::Reader::open_file(output)?.is_some()
            } else if *online || config.online == Some(true) {
                // Reading it back is work for FFmpeg.
                !verify && split.is_none() && settings.online_without_encoder(config, gpu)
            } else {
                !settings.cells(config, gpu)
            }
        }
        Operation::Decode { inputs, .. }
        | Operation::Open { inputs, .. }
        | Operation::Verify { inputs, .. } => all_direct(&parts::videos(inputs)?)?,
        Operation::Info { input, .. }
        | Operation::View { input, .. }
        | Operation::Search { input, .. } => direct::Reader::open_file(input)?.is_some(),
        // Others first look whether the website destroys the video. That needs
        // nothing for compact ones, which it does.
        Operation::Upload { videos, to, .. } => {
            let cannot = |to: &To| !to.site.uploads() && to.site != Site::YouTube;
            to.iter().all(|to| to.site.keeps()) || to.iter().any(cannot) || any_direct(videos)?
        }
        _ => false,
    })
}

fn any_direct(videos: &[PathBuf]) -> Result<bool> {
    for video in videos {
        file_size(video)?;
        if direct::Reader::open_file(video)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether file2video can read all these videos without FFmpeg.
fn all_direct(videos: &[PathBuf]) -> Result<bool> {
    for video in videos {
        if direct::Reader::open_file(video)?.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Describes a finished or given video, if possible without FFmpeg.
fn describe(tools: &video::Tools, path: &Path) -> Result<video::Stream> {
    let file =
        payload::open_file(path).with_context(|| format!("could not read {}", path.display()))?;
    match mp4::Index::read(&file) {
        Some(index) => {
            format::validate_resolution(index.width, index.height)?;
            Ok(video::Stream {
                codec: if index.vp9 { "vp9" } else { "h264" }.to_owned(),
                width: index.width,
                height: index.height,
                fps: index.fps,
                frames: Some(index.samples.len() as u64),
                seconds: None,
            })
        }
        None => tools.probe(path),
    }
}

fn pick_ffmpeg(cli: &Cli, gpu: video::Gpu) -> Result<PathBuf> {
    if let Some(path) = &cli.ffmpeg {
        return Ok(path.clone());
    }
    let default = PathBuf::from(video::default_ffmpeg());
    let ffprobe = cli.ffprobe.as_deref();
    if let Some(bundle) = bundle::ffmpeg() {
        let encodes = matches!(
            cli.command,
            Operation::Encode { .. } | Operation::Benchmark { .. } | Operation::Drivers
        );
        if !encodes || gpu == video::Gpu::Off || download::bundle_knows_the_gpus(&bundle) {
            return Ok(bundle);
        }
        // Another FFmpeg makes it faster, but nothing depends on that.
        if download::is_complete(&default, ffprobe, true) {
            return Ok(default);
        }
        if cli.no_download {
            return Ok(bundle);
        }
        return Ok(download::install().unwrap_or_else(|error| {
            if !worker::cancelled() {
                eprintln!("Warning: {error:#}. Continuing with the built-in FFmpeg.");
            }
            bundle
        }));
    }
    if cli.no_download {
        return Ok(default);
    }
    if download::is_complete(&default, ffprobe, gpu != video::Gpu::Off) {
        return Ok(default);
    }
    if !uses_video(cli) {
        // Estimation must never download; an existing cached build still
        // matches the fingerprint of a real encode run.
        return Ok(download::cached().unwrap_or(default));
    }
    install_ffmpeg(default, ffprobe)
}

/// Downloads or installs FFmpeg, because the `default` one is not enough.
fn install_ffmpeg(default: PathBuf, ffprobe: Option<&Path>) -> Result<PathBuf> {
    #[cfg(not(target_os = "linux"))]
    let _ = ffprobe;
    Ok(match download::install() {
        Ok(path) => path,
        // Not a failed download; the job itself stops at its first check.
        Err(_) if worker::cancelled() => default,
        Err(error) => {
            // The download needs a common Linux; use the system's packages
            // elsewhere, for example on Alpine.
            #[cfg(target_os = "linux")]
            if !download::is_complete(&default, ffprobe, false)
                && linux::offer(
                    &linux::Need::Ffmpeg,
                    "file2video needs FFmpeg, and downloading it did not work.",
                ) == linux::Offer::Installed
                && download::is_complete(&default, ffprobe, false)
            {
                return Ok(default);
            }
            ensure!(
                download::ffmpeg_works(&default),
                "FFmpeg is missing: {error:#}. Install FFmpeg yourself, or pass its location with --ffmpeg and --ffprobe."
            );
            eprintln!("Warning: {error:#}. Continuing with {}.", default.display());
            default
        }
    })
}

/// The files that a command reads or makes.
fn files(cli: &Cli) -> Vec<&Path> {
    let (inputs, output, other, password): (&[PathBuf], _, _, _) = match &cli.command {
        Operation::Encode {
            inputs,
            output,
            stealth,
            password,
            ..
        } => (inputs, Some(output), stealth.as_ref(), Some(password)),
        Operation::Decode {
            inputs,
            output,
            password,
            ..
        } => (inputs, Some(output), None, Some(password)),
        Operation::Open {
            inputs, password, ..
        } => (inputs, None, None, Some(password)),
        Operation::Verify {
            inputs,
            original,
            password,
            ..
        } => (inputs, None, original.as_ref(), Some(password)),
        Operation::Info { input, password }
        | Operation::View {
            input, password, ..
        }
        | Operation::Search {
            input, password, ..
        } => (std::slice::from_ref(input), None, None, Some(password)),
        Operation::Play { input, .. } => (std::slice::from_ref(input), None, None, None),
        Operation::Estimate { inputs, .. } => (inputs, None, None, None),
        Operation::Benchmark { input, .. } => (input.as_slice(), None, None, None),
        Operation::Upload { videos, .. } => (videos, None, None, None),
        Operation::Youtube { action } => match action {
            Account::Connect { client, .. } => (client.as_slice(), None, None, None),
            _ => (&[], None, None, None),
        },
        Operation::Odysee { .. }
        | Operation::Vk { .. }
        | Operation::Rumble { .. }
        | Operation::Drivers => (&[], None, None, None),
    };
    [
        output,
        other,
        password.and_then(|password| password.password_file.as_ref()),
        cli.ffmpeg.as_ref(),
        cli.ffprobe.as_ref(),
    ]
    .into_iter()
    .flatten()
    .chain(inputs)
    .map(PathBuf::as_path)
    .chain([
        cli.config
            .as_deref()
            .unwrap_or(Path::new(config::FILE_NAME)),
        cli.calibration
            .as_deref()
            .unwrap_or(Path::new(calibrate::FILE_NAME)),
    ])
    .collect()
}

/// Where a file is or would be made: the full path without links.
fn destination(path: &Path) -> Option<PathBuf> {
    let mut path = path.to_owned();
    // A link to a file that does not exist yet; links can go in circles.
    for _ in 0..40 {
        if let Ok(path) = fs::canonicalize(&path) {
            return Some(path);
        }
        match fs::read_link(&path) {
            Ok(target) => path = parent(&path).join(target),
            Err(_) => {
                let folder = fs::canonicalize(parent(&path)).ok()?;
                return Some(folder.join(path.file_name()?));
            }
        }
    }
    None
}

/// Whether two paths lead to the same file, also through links and when it
/// does not exist yet.
fn same_file(a: &Path, b: &Path) -> bool {
    if let (Some(a), Some(b)) = (destination(a), destination(b)) {
        // These systems usually see no difference between upper and lower case.
        let same = if cfg!(any(windows, target_os = "macos")) {
            a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
        } else {
            a == b
        };
        if same {
            return true;
        }
    }
    // Without opening the files: one may be a pipe that is read only once.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let place = |path| fs::metadata(path).map(|file| (file.dev(), file.ino()));
        matches!((place(a), place(b)), (Ok(a), Ok(b)) if a == b)
    }
    #[cfg(not(unix))]
    same_file::is_same_file(a, b).unwrap_or(false)
}

/// Whether a log file in this place would end up in one of the files of this
/// job. Folders count with everything in them.
fn log_is_in_the_way(cli: &Cli, log: &Path) -> Result<bool> {
    if files(cli).into_iter().any(|file| same_file(file, log)) {
        return Ok(true);
    }
    let (folders, videos) = match &cli.command {
        Operation::Encode { inputs, .. } | Operation::Estimate { inputs, .. } => {
            (inputs.as_slice(), Vec::new())
        }
        Operation::Decode { inputs, .. } | Operation::Open { inputs, .. } => {
            (&[][..], parts::videos(inputs)?)
        }
        Operation::Verify {
            inputs, original, ..
        } => (original.as_slice(), parts::videos(inputs)?),
        _ => return Ok(false),
    };
    let place = destination(log);
    Ok(videos.iter().any(|video| same_file(video, log))
        || folders
            .iter()
            .filter(|folder| folder.is_dir())
            .any(|folder| {
                let whole = fs::canonicalize(folder).ok();
                let inside = place
                    .as_ref()
                    .zip(whole)
                    .is_some_and(|(place, folder)| place.starts_with(folder));
                inside || has_other_names(log) && is_in_folder(log, folder)
            }))
}

/// Whether the same file may also be somewhere else, with a hard link.
fn has_other_names(file: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(file).is_ok_and(|file| file.nlink() > 1)
    }
    #[cfg(not(unix))]
    file.exists()
}

fn is_in_folder(file: &Path, folder: &Path) -> bool {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.into_iter().any(|entry| {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => is_in_folder(file, &path),
            Ok(kind) if kind.is_file() => same_file(&path, file),
            _ => false,
        }
    })
}

fn run(mut cli: Cli) -> Result<()> {
    if cli.gentle {
        gentle::lower_priority();
    }
    worker::attach()?;
    if let Some(path) = &cli.log {
        ensure!(
            !log_is_in_the_way(&cli, path)?,
            "the log file {} is one of the files of this job; choose another name with --log=<FILE>",
            path.display()
        );
        log::open(path)?;
    }
    let config = Config::load(cli.config.as_deref())?;
    match &mut cli.command {
        Operation::Encode {
            youtube,
            odysee,
            vk,
            rumble,
            site,
            online,
            split,
            settings,
            stealth_block,
            stealth_dense,
            stealth_gaps,
            ..
        } => {
            let sends = targets(*odysee, *vk, *rumble);
            let sends = sends.iter().map(|(site, _)| *site);
            let youtube = youtube.map(|_| Site::YouTube);
            let chosen: Sites = sends.chain(youtube).chain(site.iter().copied()).collect();
            if !chosen.is_empty() {
                // Most websites destroy all others, and all refuse long or
                // large ones.
                if !chosen.keeps() {
                    ensure!(
                        stealth_block.is_none()
                            && !*stealth_dense
                            && !*stealth_gaps
                            && settings.chroma != Some(true)
                            && settings.intra != Some(true),
                        "{} compresses every video again, and only --online survives that; leave out --stealth-block, --stealth-dense, --stealth-gaps, --chroma and --intra",
                        chosen
                            .iter()
                            .find(|site| !site.keeps())
                            .map_or("", Site::name)
                    );
                    *online = true;
                }
                *split = Some(split.map_or(Split::Sites(chosen), |split| split.with(chosen)));
            }
            settings.sites = match split {
                Some(Split::Sites(sites)) => *sites,
                _ => chosen,
            };
        }
        Operation::Odysee { action } => {
            return match action {
                OdyseeAccount::Connect { email, channel } => {
                    odysee::account::connect(email.as_deref(), channel.as_deref())
                }
                OdyseeAccount::Disconnect => odysee::account::disconnect(),
                OdyseeAccount::Status => odysee::account::status(),
            };
        }
        Operation::Vk { action } => {
            return match action {
                VkAccount::Connect { app } => vk::connect(*app),
                VkAccount::Disconnect => vk::disconnect(),
                VkAccount::Status => vk::status(),
            };
        }
        Operation::Rumble { action } => {
            return match action {
                RumbleAccount::Connect { channel } => rumble::connect(*channel),
                RumbleAccount::Disconnect => rumble::disconnect(),
                RumbleAccount::Status => rumble::status(),
            };
        }
        Operation::Youtube { action } => {
            return match action {
                Account::Connect { client, no_browser } => {
                    if *no_browser {
                        web::open_by_hand();
                    }
                    youtube::account::connect(client.as_deref())
                }
                Account::Disconnect => youtube::account::disconnect(),
                Account::Status => youtube::account::status(),
            };
        }
        _ => {}
    }
    let threads = threads(&cli, &config);
    // Before anything uses the threads, which the wait for a website does.
    if threads != 0 {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()?;
    }
    let downloads = download_links(&mut cli, threads)?;
    let restored = work(cli, &config);
    if let Some(downloads) = downloads {
        match restored {
            Ok(()) => downloads.remove(),
            Err(_) => downloads.explain(),
        }
    }
    restored
}

/// Where the video goes when it is ready, and who can see it there.
fn targets(odysee: Option<Visible>, vk: Option<Visible>, rumble: bool) -> Vec<(Site, Visible)> {
    let all = [
        (Site::Odysee, odysee),
        (Site::Rumble, rumble.then_some(Visible::Public)),
        (Site::Vk, vk),
    ];
    let chosen = all.into_iter();
    chosen
        .filter_map(|(site, visible)| Some((site, visible?)))
        .collect()
}

/// Uploads videos that are ready.
fn upload(
    tools: &video::Tools,
    videos: &[PathBuf],
    to: &[To],
    privacy: youtube::Privacy,
) -> Result<()> {
    let mut chosen = Sites::default();
    let (mut youtube, mut others) = (None, Vec::new());
    for to in to {
        let (site, privacy) = (to.site, to.privacy.unwrap_or(privacy));
        ensure!(!chosen.contains(site), "--to has {} twice", site.name());
        chosen = chosen.set(site, true);
        if site == Site::YouTube {
            youtube = Some(privacy);
            continue;
        }
        ensure!(
            site.uploads(),
            "file2video cannot upload to {} by itself; do that at {}",
            site.name(),
            site.about().page
        );
        let visible = match privacy {
            youtube::Privacy::Unlisted => Visible::Unlisted,
            youtube::Privacy::Public => Visible::Public,
            youtube::Privacy::Private => bail!(
                "file2video makes no private videos on {}; choose another --privacy, and use a password",
                site.name()
            ),
        };
        uploads::check_visible(site, visible)?;
        others.push((site, visible));
    }
    for video in videos {
        for site in chosen.iter() {
            survives(tools, video, site)?;
        }
    }
    // Nothing goes anywhere before all accounts are there.
    for &(site, visible) in &others {
        uploads::check(site, visible)?;
    }
    let uploads = youtube
        .map(|privacy| youtube::Uploads::start(privacy, !others.is_empty()))
        .transpose()?;
    if let Some(uploads) = &uploads {
        for video in videos {
            uploads.upload(video)?;
        }
    }
    uploads::together(uploads, &others, videos)?;
    for video in videos {
        worker::send("done", &[&worker::exact(video)]);
    }
    Ok(())
}

/// Fails when a website would destroy this video.
fn survives(tools: &video::Tools, video: &Path, site: Site) -> Result<()> {
    file_size(video)?;
    if site.keeps() {
        return Ok(());
    }
    let (video_name, name) = (video.display(), site.name());
    match strength(tools, video)? {
        Strength::None => bail!(
            "{video_name} does not survive {name}, which compresses every video again; make one with --online, or with --{site} to upload it right away"
        ),
        Strength::Some => eprintln!(
            "Warning: {name} compresses every video again, often more than {video_name} survives. Restore the file from the link before you delete anything, or make a video with --online."
        ),
        Strength::Enough => {}
    }
    Ok(())
}

/// How well a video survives being compressed again.
enum Strength {
    None,
    Some,
    /// Also for videos that file2video does not know.
    Enough,
}

/// Looks at the first frames, in the same order as restoring does.
fn strength(tools: &video::Tools, video: &Path) -> Result<Strength> {
    if direct::Reader::open_file(video)?.is_some() {
        return Ok(Strength::None);
    }
    // It is not a video of file2video, or nobody could look.
    let unknown = || {
        worker::check()?;
        ensure!(
            download::ffmpeg_works(&tools.ffmpeg),
            "without FFmpeg, file2video cannot see whether {} survives being compressed again. Install FFmpeg, or pass its location with --ffmpeg",
            video.display()
        );
        Ok(Strength::Enough)
    };
    let Ok(video::Stream { width, height, .. }) = describe(tools, video) else {
        return unknown();
    };
    let online = online::detect(tools, video, width, height, true);
    worker::check()?;
    if let Ok(Some(_)) = online {
        return Ok(Strength::Enough);
    }
    let start = || -> Result<_> {
        let mut process = tools.decode(video)?;
        let pipe = process.child.stdout.take();
        let pipe = video::Prefetch::new(pipe.context("missing FFmpeg stdout")?);
        Ok((process, pipe))
    };
    let exact = start().and_then(|(_process, pipe)| {
        let direct = direct::Reader::open(direct::Pictures::Pipe(pipe), width, height)?;
        Ok(direct.is_some())
    });
    let cells = || {
        start()
            .and_then(|(_process, pipe)| video::Source::open(pipe, width, height, None).map(drop))
    };
    if matches!(exact, Ok(true)) || cells().is_ok() {
        return Ok(Strength::None);
    }
    let stealth = start().and_then(|(_process, pipe)| {
        Ok(stealth::AnyReader::open(pipe, width, height)?.is_fragile())
    });
    worker::check()?;
    match stealth {
        Ok(true) => Ok(Strength::None),
        Ok(false) => Ok(Strength::Some),
        Err(_) => unknown(),
    }
}

/// How many threads may work; 0 for all.
fn threads(cli: &Cli, config: &Config) -> usize {
    let gentle = || cli.gentle.then(gentle::threads);
    cli.threads.or_else(gentle).or(config.threads).unwrap_or(0)
}

/// Whether one of these is a link to YouTube.
fn from_youtube(inputs: &[PathBuf]) -> bool {
    let links = inputs.iter().filter_map(|input| input.to_str());
    links
        .filter(|input| sites::is_address(input))
        .any(|link| sites::Link::parse(link).is_ok_and(|link| link.site == Site::YouTube))
}

/// Gets the videos that somebody gave the link of.
fn download_links(cli: &mut Cli, threads: usize) -> Result<Option<fetch::Downloads>> {
    let is_link = |input: &PathBuf| input.to_str().is_some_and(sites::is_address);
    let wait = match &cli.command {
        Operation::Decode {
            inputs, no_wait, ..
        }
        | Operation::Open {
            inputs, no_wait, ..
        }
        | Operation::Verify {
            inputs, no_wait, ..
        } if !no_wait && from_youtube(inputs) => Some(video::Tools {
            ffmpeg: pick_ffmpeg(cli, video::Gpu::Off)?,
            ffprobe: cli.ffprobe.clone(),
            threads,
            gpu: video::Gpu::Off,
        }),
        _ => None,
    };
    let (inputs, folder, login) = match &mut cli.command {
        // On the disk with room for what comes out of it.
        Operation::Decode {
            inputs,
            output,
            login_from,
            ..
        } => {
            let folder = if output.is_dir() {
                output.as_path()
            } else {
                parent(output)
            };
            (inputs, Some(folder.to_owned()), *login_from)
        }
        Operation::Open {
            inputs, login_from, ..
        }
        | Operation::Verify {
            inputs, login_from, ..
        } => (inputs, None, *login_from),
        _ => return Ok(None),
    };
    if !inputs.iter().any(is_link) {
        return Ok(None);
    }
    let folder = match folder {
        Some(folder) => folder,
        None => fetch::waiting_room()?,
    };
    let choices = fetch::Choices {
        may_download: !cli.no_download,
        login,
        wait,
    };
    fetch::Downloads::get(inputs, &folder, &choices)
}

/// Does what somebody asked.
fn work(cli: Cli, config: &Config) -> Result<()> {
    let threads = threads(&cli, config);
    let calibration = cli
        .calibration
        .clone()
        .unwrap_or_else(|| PathBuf::from(calibrate::FILE_NAME));
    let ctx = Ctx {
        config,
        calibration: &calibration,
        quiet: false,
    };
    let alone = needs_no_ffmpeg(&cli, config)?;
    // An upload only looks at some frames.
    let with_video = uses_video(&cli) && !alone && !matches!(cli.command, Operation::Upload { .. });
    let tools = video::Tools {
        ffmpeg: match &cli.ffmpeg {
            None if alone => PathBuf::from(video::default_ffmpeg()),
            _ => pick_ffmpeg(&cli, cli.gpu.or(config.gpu).unwrap_or(video::Gpu::Auto))?,
        },
        ffprobe: cli.ffprobe,
        threads,
        gpu: cli.gpu.or(config.gpu).unwrap_or(video::Gpu::Auto),
    };
    if with_video {
        diag::print(&tools.ffmpeg);
    }
    if matches!(cli.command, Operation::Drivers) {
        driver::improve(&tools, true, !cli.no_download);
        return Ok(());
    }
    // Check before the work starts, so that this video already benefits.
    if matches!(cli.command, Operation::Encode { .. })
        && !alone
        && tools.gpu != video::Gpu::Off
        && !cli.no_download
    {
        driver::improve(&tools, false, true);
        worker::check()?;
    }
    match cli.command {
        Operation::Encode {
            inputs,
            output,
            no_password,
            password,
            settings,
            online,
            stealth,
            stealth_block,
            stealth_intensity,
            stealth_dense,
            stealth_gaps,
            stealth_no_audio,
            split,
            missing,
            verify,
            add,
            youtube,
            odysee,
            vk,
            rumble,
            site,
            preview,
        } => {
            let targets = targets(odysee, vk, rumble);
            // Before work that would be for nothing.
            for &(site, visible) in &targets {
                uploads::check(site, visible)?;
            }
            // Also those where the user uploads it.
            let others = !targets.is_empty() || site.iter().any(|&site| site != Site::YouTube);
            let uploads = youtube
                .map(|privacy| youtube::Uploads::start(privacy, others))
                .transpose()?;
            let stealth = stealth
                .map(|path| scenery::background(&tools, path))
                .transpose()?;
            let job = Making {
                tools: &tools,
                layer: stealth.as_deref().map(|background| StealthLayer {
                    background,
                    block: stealth_block,
                    intensity: stealth_intensity,
                    dense: stealth_dense,
                    gaps: stealth_gaps,
                    no_audio: stealth_no_audio,
                }),
                // An existing video already has a kind.
                online: online || !add && config.online == Some(true),
                password: &password,
                no_password,
                settings,
                ctx: &ctx,
            };
            if preview {
                preview::make(&job, &output)?;
                worker::send("done", &[&worker::exact(&output)]);
            } else if add {
                job.add(&inputs, &output)?;
            } else {
                let package = package::from(&inputs, &output)?;
                let source = Source {
                    path: &inputs[0],
                    package: package.as_ref(),
                    part: None,
                };
                if let Some(package) = &package {
                    eprintln!(
                        "Putting {} ({}) in one video.",
                        package.count_text(),
                        video::size_text(package.size)
                    );
                }
                let to = (uploads, &targets[..]);
                let (videos, result) = job.all(source, &output, split, missing, verify, to)?;
                worker::check()?;
                let sent = targets.iter().map(|(site, _)| *site).collect::<Sites>();
                let site: Sites = site.into_iter().collect();
                for site in site.iter().filter(|&site| !sent.contains(site)) {
                    explain_upload(site, &videos);
                }
                result?;
            }
        }
        Operation::Decode {
            inputs,
            output,
            password,
            only,
            restore_name,
            width,
            height,
            block_size,
            login_from: _,
            no_wait: _,
        } => {
            let job = Restoring {
                password: &password,
                options: DecodeOptions {
                    width,
                    height,
                    block: block_size,
                    strict: false,
                },
                goal: Goal::Restore {
                    output: &output,
                    restore_name,
                    only: &only,
                },
                found: OnceLock::new(),
            };
            restore_all(&tools, &parts::videos(&inputs)?, &job, true)?;
        }
        Operation::Open {
            inputs, password, ..
        } => {
            ensure!(
                !report::active(),
                "--json does not go together with open, which waits until you close it"
            );
            let mut disk = disk::Disk::new()?;
            let job = Restoring {
                password: &password,
                options: DecodeOptions::default(),
                goal: Goal::Restore {
                    output: &disk.files(),
                    restore_name: true,
                    only: &[],
                },
                found: OnceLock::new(),
            };
            restore_all(&tools, &parts::videos(&inputs)?, &job, false)?;
            let path = disk.show()?;
            worker::send("open", &[&worker::exact(&path)]);
            if !worker::active() {
                let mut out = std::io::stdout().lock();
                writeln!(out, "{}", path.display()).and_then(|()| out.flush())?;
                eprintln!(
                    "The files are there, read-only. Press Enter to close this and remove them."
                );
            }
            disk::wait();
        }
        Operation::Verify {
            inputs,
            original,
            password,
            login_from: _,
            no_wait: _,
        } => {
            let package = original
                .as_ref()
                .map(|path| package::from(std::slice::from_ref(path), Path::new("")))
                .transpose()?
                .flatten();
            let original = original.as_deref().map(|path| Source {
                path,
                package: package.as_ref(),
                part: None,
            });
            let job = Restoring {
                password: &password,
                options: DecodeOptions::default(),
                goal: Goal::Check(original),
                found: OnceLock::new(),
            };
            restore_all(&tools, &parts::videos(&inputs)?, &job, true)?;
        }
        Operation::Info { input, password } => {
            if !report::active() {
                details::to_stdout();
            }
            let job = Restoring {
                password: &password,
                options: DecodeOptions::default(),
                goal: Goal::Describe,
                found: OnceLock::new(),
            };
            let items = restore_one(&tools, &input, &job)?.items;
            if worker::active() {
                for item in items.iter().filter(|item| !item.folder) {
                    worker::send("file", &[&item.path, &item.size]);
                }
            } else if !report::active() && !items.is_empty() {
                println!("Files:");
                for line in package::lines(&items) {
                    println!("{line}");
                }
            }
            for item in items {
                report::add(
                    "files",
                    vec![
                        ("path", item.path.into()),
                        ("size", item.size.into()),
                        ("folder", item.folder.into()),
                    ],
                );
            }
            worker::send("done", &[&worker::exact(&input)]);
        }
        Operation::View {
            input,
            files,
            password,
        } => {
            let window = worker::active();
            ensure!(
                !report::active(),
                "--json does not go together with view, which writes the file itself"
            );
            ensure!(
                window || files.len() < 2,
                "one file can be written to the standard output at a time"
            );
            let view = Arc::new(Mutex::new(look::View::default()));
            look_at(&tools, &input, &password, view.clone(), &files)?;
            let view = view.lock().unwrap_or_else(|error| error.into_inner());
            if window {
                let mut tools = tools;
                // Only pictures need it, and not to see that they are there.
                if !(alone && cli.ffmpeg.is_none() && view.has_pictures()) {
                    // Not needed, or chosen already.
                } else if let Some(bundle) = bundle::ffmpeg() {
                    tools.ffmpeg = bundle;
                } else if !cli.no_download
                    && !download::is_complete(&tools.ffmpeg, tools.ffprobe.as_deref(), false)
                {
                    match install_ffmpeg(tools.ffmpeg.clone(), tools.ffprobe.as_deref()) {
                        Ok(path) => tools.ffmpeg = path,
                        Err(error) => eprintln!("Warning: {error:#}"),
                    }
                }
                look::send(&tools, &view, std::io::stdout().lock())?;
            } else {
                let [(_, data)] = &view.files[..] else {
                    bail!(
                        "this video has several files; name one of them. The info command shows the names"
                    );
                };
                let mut out = std::io::stdout().lock();
                out.write_all(data).and_then(|()| out.flush())?;
            }
            worker::send("done", &[&worker::exact(&input)]);
        }
        Operation::Search {
            input,
            text,
            password,
        } => {
            let search = Arc::new(Mutex::new(look::Search::new(&text)?));
            look_at(&tools, &input, &password, search.clone(), &[])?;
            let search = search.lock().unwrap_or_else(|error| error.into_inner());
            for found in &search.found {
                worker::send("found", &[&found.path, &found.line, &found.text]);
                if !worker::active() && !report::active() {
                    match found.line {
                        0 => println!("{}", found.path),
                        line => println!("{}:{line}: {}", found.path, found.text),
                    }
                }
                report::add(
                    "matches",
                    vec![
                        ("path", found.path.as_str().into()),
                        ("line", found.line.into()),
                        ("text", found.text.as_str().into()),
                    ],
                );
            }
            if search.found.is_empty() {
                eprintln!("Nothing was found.");
            } else if search.more {
                eprintln!("There is more; only the start is shown.");
            }
            worker::send("done", &[&worker::exact(&input)]);
        }
        Operation::Play { input, from, wide } => {
            ensure!(
                !report::active(),
                "--json does not go together with play, which writes the pictures itself"
            );
            let video = describe(&tools, &input)?;
            play::play(&tools, &input, &video, from, wide)?;
            worker::send("done", &[&worker::exact(&input)]);
        }
        Operation::Upload {
            videos,
            to,
            privacy,
        } => upload(&tools, &videos, &to, privacy)?,
        Operation::Drivers
        | Operation::Youtube { .. }
        | Operation::Odysee { .. }
        | Operation::Vk { .. }
        | Operation::Rumble { .. } => {
            unreachable!("handled above")
        }
        Operation::Estimate { inputs, settings } => estimate(&tools, &inputs, settings, &ctx)?,
        Operation::Benchmark {
            input,
            size,
            settings,
        } => benchmark(&tools, input, size, settings, &ctx)?,
    }
    Ok(())
}

/// Says where somebody uploads the videos that are ready.
fn explain_upload(site: Site, videos: &[PathBuf]) {
    let about = site.about();
    for video in videos {
        let size = fs::metadata(video).map_or(0, |file| file.len());
        if size > about.largest {
            eprintln!(
                "Warning: {} has {}, and {} accepts {}. Give a smaller size with --split.",
                video.display(),
                video::size_text(size),
                about.name,
                video::size_text(about.largest)
            );
        }
    }
    eprintln!("Upload to {}: {}\n{}", about.name, about.page, about.note);
}

/// How to make the videos of a file.
struct Making<'a> {
    tools: &'a video::Tools,
    layer: Option<StealthLayer<'a>>,
    online: bool,
    password: &'a Password,
    no_password: bool,
    settings: Encoding,
    ctx: &'a Ctx<'a>,
}

/// Part of the message about videos that can be lost; the window looks for it.
const GONE: &str = "not in their place any more";

impl Making<'_> {
    /// Makes one video.
    fn one(&self, source: Source, output: &Path) -> Result<Made> {
        let settings = self.settings.clone();
        let (tools, password, ctx) = (self.tools, self.password, self.ctx);
        let open = self.no_password;
        match self.layer {
            layer if self.online => {
                encode_online(tools, source, output, layer, password, open, settings, ctx)
            }
            Some(layer) => {
                encode_stealth(tools, source, output, layer, password, open, settings, ctx)
            }
            None => encode(tools, source, output, password, open, settings, ctx),
        }
    }

    /// How much larger a video that is not for websites becomes, at most.
    fn growth(&self) -> f64 {
        let (config, settings) = (self.ctx.config, &self.settings);
        let gpu = self.tools.gpu;
        let way = match self.layer {
            None if settings.cells(config, gpu) => sites::Way::Cells,
            None => sites::Way::Direct,
            Some(layer) => {
                let dense = layer.dense || config.stealth_dense == Some(true);
                let intra = settings.intra.or(config.intra) == Some(true);
                let block = layer.block.is_some() || config.stealth_block.is_some();
                if block || dense && intra || !matches!(gpu, video::Gpu::Auto | video::Gpu::Off) {
                    sites::Way::Pairs
                } else if dense {
                    sites::Way::Dense
                } else {
                    sites::Way::Robust
                }
            }
        };
        let h264 = !settings.vp9(config, self.tools);
        sites::growth(way, h264, settings.ecc_symbols.or(config.ecc_symbols))
    }

    /// The largest part of a file that may go into one video.
    fn part_size(&self, split: Split) -> Result<u64> {
        let sites = match split {
            Split::Size(size) => return Ok(size),
            Split::Sites(sites) => sites,
        };
        ensure!(
            self.online || sites.keeps(),
            "--split {sites} only works with --online; {} destroys the data in other videos",
            sites
                .iter()
                .find(|site| !site.keeps())
                .map_or("", Site::name)
        );
        let config = self.ctx.config;
        if !self.online {
            return Ok((sites.largest() as f64 / self.growth()) as u64);
        }
        let (header, fps) = online_header(self.tools, self.layer, &self.settings, config)?;
        header.check()?;
        let h264 = match self.layer {
            Some(_) => !self.settings.vp9(config, self.tools),
            None => self.settings.h264.or(config.h264) == Some(true),
        };
        let encoder = !self.settings.online_without_encoder(config, self.tools.gpu);
        let growth = online::growth(self.layer.is_none(), h264, encoder);
        let room = header.room_on(sites, fps, self.settings.largest(config), growth);
        ensure!(room > 0, "nothing fits in a video with these settings");
        Ok(room)
    }

    /// Makes all videos of a file, and tells which ones are here, and how the
    /// uploads went. Videos that an earlier job finished stay.
    fn all(
        &self,
        source: Source,
        output: &Path,
        split: Option<Split>,
        missing: Option<parts::Missing>,
        verify: bool,
        (uploads, others): (Option<youtube::Uploads>, &[(Site, Visible)]),
    ) -> Result<(Vec<PathBuf>, Result<()>)> {
        report::set("input", source.total()?);
        let split = split
            .map(|split| Ok::<_, anyhow::Error>((split, self.part_size(split)?)))
            .transpose()?;
        // Without a split there is nothing to remember.
        let password = match split {
            Some(_) if !self.no_password => Some(self.password.get(true)?),
            _ => None,
        };
        let password = password.as_ref().map(|password| password.as_slice());
        // Two processes with the same videos would each make other parts.
        let _turn = split.map(|_| Turn::wait(output)).transpose()?;
        let mut plan = parts::Plan::new(source, output, split, password)?;
        let count = plan.count();
        let away = plan.gone();
        // Videos that nobody can check any more, and those that can be lost.
        let (mut gone, mut lost) = (Vec::new(), Vec::new());
        for index in 0..count {
            worker::check()?;
            let path = plan.path(index);
            if count > 1 {
                worker::send("item", &[&(index + 1), &count, &worker::exact(&path)]);
            }
            let source = plan.source(index);
            let here = path.exists();
            // Not for a video that disappeared after the user said this.
            let fate = missing
                .as_ref()
                .filter(|_| away.contains(&index))
                .and_then(|missing| missing.fate(&plan, index));
            if plan.is_done(index) && !here && fate == Some(parts::Fate::Again) {
                eprintln!(
                    "{} was made earlier and is no longer there, so it is made again.",
                    path.display()
                );
                plan.forget(index)?;
            }
            if plan.is_done(index) {
                if here {
                    // Also when that was done before: it must be about the
                    // videos that are here now. Another file can have the name
                    // of a video that was moved away.
                    let verify = verify || !plan.is_same(index, parts::video_state(&path));
                    if verify {
                        details::step("Reading the video back");
                        let read = || {
                            let seen = parts::Seen::new(&path)?;
                            self.verify(source, &path).map_err(|error| {
                                if worker::cancelled() {
                                    return error;
                                }
                                error.context(format!(
                                    "{} was made earlier, but does not give the file back; keep the file, delete this video and start again to make it once more",
                                    path.display()
                                ))
                            })?;
                            Ok(seen)
                        };
                        let (checked, change) = match read() {
                            Ok(seen) => (seen.unchanged(&path), true),
                            Err(error) => (Err(error), false),
                        };
                        let state = match checked {
                            Ok(state) => state,
                            Err(error) => {
                                // An earlier check says nothing any more. Only
                                // a cancelled one says nothing itself.
                                if change || !worker::cancelled() {
                                    plan.forget(index)?;
                                }
                                return Err(error);
                            }
                        };
                        show_checked();
                        plan.done(index, true, state)?;
                    }
                    if let Some(uploads) = &uploads {
                        uploads.catch_up(&path)?;
                    }
                    worker::send("done", &[&worker::exact(&path)]);
                    self.tell(source, &path, None, verify)?;
                } else if fate.is_none() {
                    lost.push(path.display().to_string());
                } else if verify && !plan.is_checked(index) {
                    gone.push(path.display().to_string());
                } else {
                    worker::send("moved", &[&worker::exact(&path)]);
                    let moved = vec![("path", path.as_path().into()), ("moved", true.into())];
                    report::add("videos", moved);
                }
                eprintln!(
                    "{} was made earlier{}.",
                    path.display(),
                    if here { "" } else { ", and is no longer there" }
                );
                continue;
            }
            // The computer stopped after the video was ready, but before that
            // was written down.
            if count > 1 && path.exists() {
                let seen = parts::Seen::new(&path)?;
                if self.verify(source, &path).is_ok() {
                    plan.done(index, true, seen.unchanged(&path)?)?;
                    if let Some(uploads) = &uploads {
                        uploads.catch_up(&path)?;
                    }
                    worker::send("done", &[&worker::exact(&path)]);
                    self.tell(source, &path, None, true)?;
                    continue;
                }
            }
            let following = uploads
                .as_ref()
                .map(|uploads| uploads.follow(&path))
                .transpose()?;
            let made = self.report(source, &path);
            // The problem at YouTube, and not what stopping led to.
            let refused = || uploads.as_ref().and_then(youtube::Uploads::refused);
            let Made { frames, seen } = made.map_err(|error| refused().unwrap_or(error))?;
            if let Some(following) = &following {
                following.made();
            }
            let state = if verify {
                self.read_back(source, &path, seen)?
            } else {
                seen.and_then(|seen| seen.state)
            };
            plan.done(index, verify, state)?;
            if let Some(following) = following {
                following.ready()?;
            }
            worker::send("done", &[&worker::exact(&path)]);
            self.tell(source, &path, Some(frames), verify)?;
        }
        let videos = (0..count).map(|index| plan.path(index));
        let videos: Vec<PathBuf> = videos.filter(|path| path.exists()).collect();
        // The other websites wait until all videos are there.
        let complete = lost.is_empty() && gone.is_empty();
        let others = if complete { others } else { &[] };
        if !others.is_empty() {
            worker::check()?;
            // The same command again would send them to those websites again.
            plan.finish()?;
        }
        // First, because this can take long, and what is lost is not here.
        let mut sent = uploads::together(uploads, others, &videos);
        // They were moved, and nobody knows whether those websites have them.
        let away = (0..count).map(|index| plan.path(index));
        let away: Vec<_> = away
            .filter(|path| !others.is_empty() && !videos.contains(path))
            .map(|path| path.display().to_string())
            .collect();
        if !away.is_empty() {
            worker::check()?;
            let names: Sites = others.iter().map(|(site, _)| *site).collect();
            let to = others.iter().map(|(site, who)| format!("{site}={who}"));
            let away = format!(
                "these videos {} {}: {}. The file cannot be restored from there without them. Send them from where they are now with \"file2video upload --to {}\"",
                uploads::NOT_SENT,
                names.names(),
                away.join(", "),
                to.collect::<Vec<_>>().join(",")
            );
            sent = Err(match sent {
                Ok(()) => anyhow::anyhow!("the other videos are ready, but {away}"),
                Err(error) => anyhow::anyhow!("{error:#}. Also, {away}"),
            });
        }
        if !complete {
            sent?;
            sent = Ok(());
        }
        ensure!(
            lost.is_empty(),
            "the other videos are ready, but these were made earlier and are {GONE}: {}. The file cannot be restored without them. Give the same command again with --missing moved when you put them somewhere else, or with --missing again to make them once more",
            lost.join(", ")
        );
        ensure!(
            gone.is_empty(),
            "the videos are ready, but these were made earlier and are no longer there, so they could not be checked: {}. Keep the file, or check them with the verify command",
            gone.join(", ")
        );
        // After a problem, the same command sends the rest to YouTube.
        if others.is_empty() && sent.is_ok() {
            worker::check()?;
            plan.finish()?;
        }
        Ok((videos, sent))
    }

    /// Adds a video to the JSON answer.
    fn tell(&self, source: Source, path: &Path, frames: Option<u64>, checked: bool) -> Result<()> {
        if !report::active() {
            return Ok(());
        }
        let mut video = vec![
            ("path", path.into()),
            ("size", fs::metadata(path)?.len().into()),
            ("input", source.size()?.into()),
            ("checked", checked.into()),
        ];
        if let Some(frames) = frames {
            video.push(("frames", frames.into()));
        }
        if let Ok(stream) = describe(self.tools, path) {
            video.push(("codec", stream.codec.into()));
            let played = stream
                .frames
                .or(frames)
                .map(|frames| frames as f64 / stream.fps);
            if let Some(seconds) = stream.seconds.or(played) {
                video.push(("seconds", seconds.into()));
            }
        }
        report::add("videos", video);
        Ok(())
    }

    /// Checks a new video, and removes it when it is wrong. `made` is the file
    /// that this process made. Says how the video was when it was read.
    fn read_back(
        &self,
        source: Source,
        path: &Path,
        made: Option<parts::Seen>,
    ) -> Result<Option<parts::State>> {
        details::step("Reading the video back");
        // Otherwise this could be a good video of another program.
        let made = made.with_context(|| {
            format!(
                "{} is ready, but could not be recognised, so it was not checked; keep the file, or check the video with the verify command",
                path.display()
            )
        })?;
        let own = extend::Before::of_new(path, &made)?;
        let seen = parts::Seen::new(path)?;
        let Err(error) = self.verify(source, path) else {
            made.ensure_at(path)?;
            let state = seen.unchanged(path)?;
            show_checked();
            return Ok(state);
        };
        // A video that is only not checked yet can still be good.
        if worker::cancelled() {
            return Err(error);
        }
        // Windows cannot always remove a file that is open.
        drop((made, seen));
        let removed = own.is_some_and(|own| extend::discard(path, &own));
        Err(error.context(if removed {
            "the new video does not give the file back, and was removed; keep the file"
        } else {
            "the new video does not give the file back, and was not removed, because that did not work or another program changed it; keep the file"
        }))
    }

    /// Reads a video back and compares it with the file.
    fn verify(&self, source: Source, video: &Path) -> Result<()> {
        worker::phase(worker::Phase::Check);
        let job = Restoring {
            password: self.password,
            options: DecodeOptions::default(),
            goal: Goal::Check(Some(source)),
            found: OnceLock::new(),
        };
        let restored = decode(self.tools, video, &job)?;
        ensure!(
            restored.part == source.part.map(|(part, _)| part),
            "the video contains another part of the file"
        );
        Ok(())
    }

    /// Makes one video and tells about it.
    fn report(&self, source: Source, output: &Path) -> Result<Made> {
        let start = Instant::now();
        worker::phase(worker::Phase::Make);
        let made = self.one(source, output)?;
        let frames = made.frames;
        let video = describe(self.tools, output).ok();
        details::finish(start.elapsed());
        let video_size = fs::metadata(output)?.len();
        let compared = video_size as f64 / source.size()?.max(1) as f64;
        eprintln!(
            "Wrote {frames} frames in {} in {:.2}s: {}, {compared:.2}x the {} size.",
            output.display(),
            start.elapsed().as_secs_f64(),
            video::size_text(video_size),
            if source.part.is_some() {
                "part"
            } else {
                "file"
            },
        );
        details::fact(Group::Output, "Size", &details::exact_size(video_size));
        details::fact(
            Group::Output,
            "Compared",
            &format!("{compared:.2}x the size of the file"),
        );
        if let Some(video) = video {
            let seconds = frames as f64 / video.fps.max(1e-3);
            details::fact(Group::Output, "Codec", &video.codec);
            details::fact(
                Group::Output,
                "Bit rate",
                &details::bit_rate(video_size, seconds),
            );
        }
        Ok(made)
    }
}

/// Shows the files in a video to `eye`. It may only use them afterwards,
/// because the bytes are checked at the end.
fn look_at(
    tools: &video::Tools,
    input: &Path,
    password: &Password,
    eye: look::Shared,
    only: &[String],
) -> Result<()> {
    let job = Restoring {
        password,
        options: DecodeOptions::default(),
        goal: Goal::Look { eye, only },
        found: OnceLock::new(),
    };
    restore_one(tools, input, &job)?;
    Ok(())
}

/// Reads one video and tells about it.
fn restore_one(tools: &video::Tools, input: &Path, job: &Restoring) -> Result<Restored> {
    let start = Instant::now();
    file_size(input)?;
    let sized = job.options.width.is_some() && job.options.height.is_some();
    let video = match describe(tools, input) {
        // Somebody who names the size does not need ffprobe.
        Err(_) if sized => None,
        video => Some(video?),
    };
    details::file(Group::Source, input);
    if let Some(video) = &video {
        details::plays(video.fps);
        details::video(Group::Source, video, fs::metadata(input)?.len());
    }
    if matches!(job.goal, Goal::Describe | Goal::Look { .. }) {
        details::step("Looking for data in the video");
        return decode(tools, input, job);
    }
    details::runs_on_cpu();
    let direct = direct::Reader::open_file(input)?.is_some();
    let decoder = match &video {
        _ if direct => "none needed, the pixels are the bytes".to_owned(),
        Some(video) => format!("FFmpeg, {} in software", video.codec),
        None => "FFmpeg, in software".to_owned(),
    };
    details::show("Decoder", &decoder);
    details::step("Looking for data in the video");
    let restored = decode(tools, input, job);
    details::repaired();
    let restored = restored?;
    let seconds = start.elapsed().as_secs_f64();
    let checked = match (&job.goal, &restored) {
        (Goal::Check(original), _) => {
            eprintln!(
                "{} is healthy, checked in {seconds:.2}s{}.",
                input.display(),
                if original.is_some() {
                    ": every byte is the same as in the file"
                } else {
                    ""
                }
            );
            match original {
                Some(_) => "passed, every byte is the same as in the file",
                None => "passed, the video can be restored",
            }
        }
        (
            _,
            Restored {
                path: Some(path), ..
            },
        ) => {
            eprintln!("Restored {} in {seconds:.2}s.", path.display());
            if restored.package {
                details::fact(Group::Restored, "Folder", &path.display().to_string());
            } else {
                details::file(Group::Restored, path);
            }
            "passed, every byte is the same as in the original"
        }
        (_, Restored { part, .. }) => {
            if let Some(part) = part {
                eprintln!(
                    "Restored part {} of {} in {seconds:.2}s.",
                    part.index + 1,
                    part.count
                );
            }
            "passed, every byte of this part is the same as in the original"
        }
    };
    details::fact(Group::Restored, "Check", checked);
    details::finish(start.elapsed());
    Ok(restored)
}

/// Restores or checks videos in any order, and puts parts together.
/// `stays` is false for files that go away again.
fn restore_all(
    tools: &video::Tools,
    videos: &[PathBuf],
    job: &Restoring,
    stays: bool,
) -> Result<()> {
    let mut problems = Vec::new();
    // One part of every file that is not complete yet.
    let mut sets: Vec<(format::Part, Option<String>)> = Vec::new();
    for (index, video) in videos.iter().enumerate() {
        if videos.len() > 1 {
            worker::send(
                "item",
                &[&(index + 1), &videos.len(), &worker::exact(video)],
            );
            eprintln!(
                "Video {} of {}: {}",
                index + 1,
                videos.len(),
                video.display()
            );
        }
        let restored = match restore_one(tools, video, job) {
            Ok(restored) => restored,
            // The others may still work.
            Err(error) if videos.len() > 1 && !worker::cancelled() => {
                if matches!(job.goal, Goal::Check(_)) {
                    report::add(
                        "videos",
                        vec![
                            ("path", video.as_path().into()),
                            ("healthy", false.into()),
                            ("error", format!("{error:#}").into()),
                        ],
                    );
                }
                eprintln!("{}: {error:#}", video.display());
                problems.push(format!("{}: {error:#}", video.display()));
                continue;
            }
            Err(error) => return Err(error),
        };
        let path = match (&job.goal, restored.part) {
            (Goal::Restore { .. }, None) => restored.path,
            (Goal::Restore { .. }, Some(part)) => {
                sets.retain(|(other, _)| other.set != part.set);
                if parts::missing(job.dir(), &part).is_empty() {
                    let path = join(job, &part, restored.name, restored.package)?;
                    eprintln!("Restored {} from {} parts.", path.display(), part.count);
                    if !restored.package {
                        details::file(Group::Restored, &path);
                    }
                    Some(path)
                } else {
                    sets.push((part, restored.name));
                    None
                }
            }
            _ => {
                let healthy = vec![("path", video.as_path().into()), ("healthy", true.into())];
                report::add("videos", healthy);
                Some(video.clone())
            }
        };
        if let Some(path) = path {
            if matches!(job.goal, Goal::Restore { .. }) {
                let mut file = vec![
                    ("path", path.as_path().into()),
                    ("folder", path.is_dir().into()),
                ];
                if let Some(size) = fs::metadata(&path).ok().filter(|about| about.is_file()) {
                    file.push(("size", size.len().into()));
                }
                report::add("files", file);
            }
            if stays {
                worker::send("done", &[&worker::exact(&path)]);
            }
        }
    }
    for (part, name) in sets {
        let missing = parts::missing(job.dir(), &part);
        problems.push(format!(
            "{} is not complete: the {} (of {}) must still be restored. The other parts are restored and wait in {}; restore the missing {} to the same folder to finish",
            name.as_deref().unwrap_or("the file"),
            match missing.len() {
                1 => format!("video of part {}", missing[0]),
                _ => format!("videos of parts {}", parts::list(&missing)),
            },
            part.count,
            job.dir().display(),
            if missing.len() == 1 { "video" } else { "videos" },
        ));
    }
    ensure!(problems.is_empty(), "{}", problems.join("; "));
    Ok(())
}

/// Makes the file, or the files, of all parts that wait.
fn join(
    job: &Restoring,
    part: &format::Part,
    name: Option<String>,
    package: bool,
) -> Result<PathBuf> {
    details::step("Putting the parts together");
    let dir = job.dir();
    let path = if package {
        let (folder, mut unpacker) = job.unpacker()?;
        parts::join(dir, part, |data| unpacker.push(data))?;
        let single = unpacker.finish()?;
        job.publish_folder(Unpacked { folder, single }, name)?
    } else {
        // Before the work, because the parts stay until this worked.
        check_output(&job.destination(name.clone())?)?;
        space::ensure(dir, part.total, "the parts and the whole file together")?;
        let mut whole = temporary(dir)?;
        parts::join(dir, part, |data| {
            whole
                .write_all(data)
                .context("could not write the file (check free disk space)")
        })?;
        job.publish(whole, name)?
    };
    parts::discard(dir, part);
    Ok(path)
}

/// The window opens without arguments (a double click) or with just the full
/// path of a file (a file dropped on the program, or "Open with").
fn window_file(arguments: &[std::ffi::OsString]) -> Option<Option<PathBuf>> {
    match arguments {
        [] => Some(None),
        [file] => {
            let file = PathBuf::from(file);
            (file.is_absolute() && file.exists()).then_some(Some(file))
        }
        _ => None,
    }
}

#[cfg(not(target_os = "linux"))]
fn open_window(file: Option<PathBuf>) -> std::result::Result<(), String> {
    gui::run(file).map_err(|error| error.to_string())
}

/// Opens the window, and works around what usually goes wrong on Linux:
/// missing libraries, a broken OpenGL driver and a broken Wayland session.
/// A process can only try once, so every new attempt is a new process.
#[cfg(target_os = "linux")]
fn open_window(file: Option<PathBuf>) -> std::result::Result<(), String> {
    use std::os::unix::process::CommandExt;
    use std::sync::atomic::Ordering;
    const ATTEMPT: &str = "FILE2VIDEO_WINDOW_ATTEMPT";

    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if cfg!(target_feature = "crt-static") {
        return Err("this build works on every Linux, but has no window".into());
    }
    if !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
        return Err(
            "there is no graphical desktop (DISPLAY and WAYLAND_DISPLAY are not set)".into(),
        );
    }
    ask::ON_DESKTOP.store(true, Ordering::Relaxed);
    let again = |attempt: &str, change: &dyn Fn(&mut std::process::Command)| {
        let mut command = std::process::Command::new(
            std::env::current_exe().unwrap_or_else(|_| "file2video".into()),
        );
        command.args(&file).env(ATTEMPT, attempt);
        change(&mut command);
        format!("could not start again: {}", command.exec())
    };
    let attempt = std::env::var(ATTEMPT).unwrap_or_default();
    let missing = linux::missing_window_libraries();
    if !missing.is_empty() && attempt.is_empty() {
        let reason = format!(
            "The window needs libraries that are missing: {}.",
            missing.join(", ")
        );
        if linux::offer(&linux::Need::Window, &reason) == linux::Offer::Installed {
            return Err(again("installed", &|_| {}));
        }
    }
    // The window library panics when a system library is missing.
    let start = file.clone();
    let failure = match std::panic::catch_unwind(move || gui::run(start)) {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(error)) => error.to_string(),
        Err(_) if !missing.is_empty() => format!("missing libraries: {}", missing.join(", ")),
        Err(_) => "the window system does not work".to_owned(),
    };
    // Not a problem with opening the window.
    if gui::was_shown() {
        return Err(failure);
    }
    match attempt.as_str() {
        "" | "installed" => Err(again("software", &|command| {
            command.env("LIBGL_ALWAYS_SOFTWARE", "1");
        })),
        "software" if set("WAYLAND_DISPLAY") && set("DISPLAY") => Err(again("x11", &|command| {
            command.env_remove("WAYLAND_DISPLAY");
            command.env_remove("WAYLAND_SOCKET");
        })),
        _ => Err(failure),
    }
}

fn main() -> std::process::ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(file) = window_file(&arguments) {
        let Err(error) = open_window(file) else {
            return std::process::ExitCode::SUCCESS;
        };
        #[cfg(windows)]
        gui::report_failure(&error);
        #[cfg(target_os = "linux")]
        ask::show_error(&format!(
            "The window could not be opened: {error}\n\nfile2video still works from a terminal; run \"file2video --help\" there."
        ));
        // Without a screen, for example over SSH, show how to use the tool.
        eprintln!("The window could not be opened: {error}\n");
        let _ = <Cli as clap::CommandFactory>::command().print_help();
        return std::process::ExitCode::from(2);
    }
    let cli = Cli::parse();
    if cli.json {
        report::start();
    }
    match run(cli) {
        Ok(()) => {
            report::finish(None);
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            report::finish(Some(&format!("{error:#}")));
            eprintln!("Error: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_youtube_makes_restoring_wait() {
        let is = |inputs: &[&str]| {
            let inputs: Vec<_> = inputs.iter().map(PathBuf::from).collect();
            from_youtube(&inputs)
        };
        assert!(is(&["a.mp4", "https://youtu.be/abcdefghijk"]));
        // These may need no FFmpeg at all.
        assert!(!is(&["a.mp4", "https://rumble.com/v1abcd-notes.html"]));
        assert!(!is(&["youtube.mp4"]));
    }

    #[test]
    fn the_window_always_finds_a_safe_name() {
        for (name, safe) in [
            ("notes.txt", "notes.txt"),
            ("notes:2026.txt", "_notes_2026.txt"),
            ("con.txt", "_con.txt"),
            ("..", "_"),
        ] {
            assert_eq!(safe_name(name), safe);
            assert!(restorable_name(&safe_name(name)).is_ok());
        }
    }

    /// The largest part for a website, with these options.
    fn part(sites: impl Into<Sites>, online: bool, background: bool, options: &[&str]) -> u64 {
        #[derive(Parser)]
        struct Options {
            #[command(flatten)]
            password: Password,
            #[command(flatten)]
            settings: Encoding,
        }
        let Options { password, settings } =
            Options::parse_from(["test"].iter().chain(options).copied());
        let config = Config::default();
        let making = Making {
            // There is no FFmpeg here, so nothing makes VP9.
            tools: &video::Tools {
                ffmpeg: "no-such-ffmpeg".into(),
                ffprobe: None,
                threads: 1,
                gpu: video::Gpu::Off,
            },
            layer: background.then_some(StealthLayer {
                background: Path::new("background.mp4"),
                block: None,
                intensity: None,
                dense: false,
                gaps: false,
                no_audio: false,
            }),
            online,
            password: &password,
            no_password: true,
            settings,
            ctx: &Ctx {
                config: &config,
                calibration: Path::new("none"),
                quiet: true,
            },
        };
        making.part_size(Split::Sites(sites.into())).unwrap()
    }

    #[test]
    fn parts_fit_on_a_website() {
        let most = Site::Odysee.about().largest;
        let usual = part(Site::Odysee, false, false, &[]);
        assert!(usual > most * 10 / 11 - 1000 && usual < most);
        // Half of the video is repair data.
        assert!(part(Site::Odysee, false, false, &["--ecc-symbols", "127"]) < most / 2);
        assert!(part(Site::Odysee, false, false, &["--crf", "0"]) < most / 3);
        // Whatever turns VP9 off makes the video far larger.
        let size = ["--width", "1920", "--height", "1080"];
        let preset = [&size[..], &["--preset", "medium"]].concat();
        let h264 = [&size[..], &["--h264"]].concat();
        let most = Site::Bilibili.about().largest;
        for options in [&preset, &h264] {
            assert!(part(Site::Bilibili, true, true, options) < most / 28);
        }
        assert!(part(Site::Bilibili, true, false, &preset) < most / 12);
        // Every website accepts a video for several of them.
        let all = [Site::YouTube, Site::Odysee, Site::Bilibili, Site::Rutube];
        let each = all.map(|site| part(site, true, false, &[]));
        let together: Sites = all.into_iter().collect();
        assert!(part(together, true, false, &[]) <= *each.iter().min().unwrap());
    }
}
