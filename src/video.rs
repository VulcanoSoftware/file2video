use crate::format::{
    BLOCK_SIZES, Grid, TRANSPORT_SIZE, filler, parse_transport, resembles_transport,
    validate_resolution,
};
use crate::sections::Section;
use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

// A higher CRF erases whole single-pixel luma levels per frame; crf 8 keeps
// the residual cell noise far below the Reed-Solomon correction budget of
// every supported parity count while still letting the encoder do most of
// the compression work.
const COMPACT_MAX_CRF: u8 = 8;
// All-intra frames get no relief from temporal prediction: on random cells
// CRF 6 damages up to 17 bytes of a codeword, more than the default parity
// repairs.
const INTRA_MAX_CRF: u8 = 5;

/// The lossiest CRF a cell video survives with margin: at most half of the
/// repairable bytes per codeword were damaged in measured round trips.
pub fn max_crf(preset: &str, intra: bool, parity: usize) -> u8 {
    let little_parity = u8::from(parity < 32);
    if intra {
        let rough = matches!(preset, "veryfast" | "veryslow" | "placebo");
        INTRA_MAX_CRF - u8::from(rough) - little_parity
    } else {
        match preset {
            "superfast" => COMPACT_MAX_CRF - 1 - little_parity,
            "veryfast" => COMPACT_MAX_CRF - little_parity,
            _ => COMPACT_MAX_CRF,
        }
    }
}

// Encrypted cells are noise: no block resembles an earlier frame, so x264's
// motion search, extra references, B-frames and lookahead cost time without
// saving bits. Measured on random cells at crf 8, dropping them and spreading
// the quality evenly (aq-mode 0) makes `faster` ~25% faster and 3% smaller and
// `veryslow` ~4x faster (1% larger), with at most 3 damaged bytes per 255-byte codeword.
const NOISE_PARAMS: &str = "ref=1:me=dia:bframes=0:rc-lookahead=0:mbtree=0:weightp=0:aq-mode=0";

/// Extra libx264 parameters for a cell video. The presets below `faster`
/// already skip most of that analysis and lose recovery margin or size with
/// the override; all-intra videos have no motion search to begin with.
fn noise_params(settings: &Settings) -> Option<&'static str> {
    let fast = matches!(
        settings.preset.as_str(),
        "ultrafast" | "superfast" | "veryfast"
    );
    (settings.compact && !settings.intra && !fast).then_some(NOISE_PARAMS)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Gpu {
    /// Pick the first working hardware encoder, or fall back to CPU.
    Auto,
    /// Always encode with CPU libx264.
    Off,
    /// AMD AMF (Windows).
    Amf,
    /// NVIDIA NVENC (Windows/Linux).
    Nvenc,
    /// Intel Quick Sync (Windows/Linux).
    Qsv,
    /// VA-API (Linux).
    Vaapi,
    /// VideoToolbox (macOS).
    VideoToolbox,
}

impl Gpu {
    pub fn encoder_name(self) -> &'static str {
        match self {
            Self::Amf => "h264_amf",
            Self::Nvenc => "h264_nvenc",
            Self::Qsv => "h264_qsv",
            Self::Vaapi => "h264_vaapi",
            Self::VideoToolbox => "h264_videotoolbox",
            Self::Auto | Self::Off => unreachable!(),
        }
    }

    /// The short name used in the calibration file and the config file.
    pub fn short_name(self) -> &'static str {
        match self {
            Self::Amf => "amf",
            Self::Nvenc => "nvenc",
            Self::Qsv => "qsv",
            Self::Vaapi => "vaapi",
            Self::VideoToolbox => "video-toolbox",
            Self::Auto => "auto",
            Self::Off => "cpu",
        }
    }

    /// Parses the short name; the inverse of `short_name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "cpu" | "libx264" | "x264" => Self::Off,
            "amf" => Self::Amf,
            "nvenc" => Self::Nvenc,
            "qsv" => Self::Qsv,
            "vaapi" => Self::Vaapi,
            "video-toolbox" | "videotoolbox" => Self::VideoToolbox,
            "auto" => Self::Auto,
            _ => return None,
        })
    }

    fn candidates() -> &'static [Self] {
        if cfg!(windows) {
            &[Self::Amf, Self::Nvenc, Self::Qsv]
        } else if cfg!(target_os = "macos") {
            &[Self::VideoToolbox]
        } else {
            &[Self::Vaapi, Self::Nvenc, Self::Qsv]
        }
    }

    /// Weights a reported GPU name by the hardware encoder backend it
    /// implies. Discrete cards outweigh integrated graphics; virtual
    /// adapters produce no signal at all because no backend can use them.
    /// Returns the backend and its weight (discrete 8, integrated 4).
    fn backend_signal(name: &str) -> Option<(Self, u32)> {
        if crate::diag::is_virtual_gpu(name) {
            return None;
        }
        let lower = name.to_ascii_lowercase();
        if lower.contains("nvidia") || lower.contains("geforce") || lower.contains("quadro") {
            return Some((Self::Nvenc, 8));
        }
        if lower.contains("radeon") || lower.contains("ati ") || lower.contains("amd") {
            let discrete = lower.contains("rx") || lower.contains("pro") || lower.contains("fury");
            let weight = if discrete { 8 } else { 4 };
            return if cfg!(windows) {
                Some((Self::Amf, weight))
            } else if cfg!(target_os = "linux") {
                Some((Self::Vaapi, weight))
            } else {
                None
            };
        }
        if lower.contains("intel") || lower.contains("iris") || lower.contains("uhd") {
            let weight = if lower.contains("arc") { 8 } else { 4 };
            return if cfg!(target_os = "macos") {
                None
            } else if cfg!(target_os = "linux") {
                Some((Self::Vaapi, weight))
            } else {
                Some((Self::Qsv, weight))
            };
        }
        None
    }

    // Ranks the backends by the GPUs the OS reported: with several GPUs the
    // fastest (discrete before integrated) is tried first, and adapters
    // that cannot encode (virtual displays, hypervisor graphics) are
    // ignored entirely. Backends without a signal keep the platform order.
    pub fn prioritized_candidates(gpus: &[String]) -> Vec<Self> {
        let mut weights: Vec<(Self, u32)> = Vec::new();
        for name in gpus {
            if let Some((backend, weight)) = Self::backend_signal(name) {
                match weights.iter_mut().find(|(known, _)| *known == backend) {
                    Some((_, known)) => *known = (*known).max(weight),
                    None => weights.push((backend, weight)),
                }
            }
        }
        weights.sort_by_key(|(_, weight)| std::cmp::Reverse(*weight));
        let mut candidates = Self::candidates().to_vec();
        let mut ordered = Vec::with_capacity(candidates.len());
        for (backend, _) in weights {
            if let Some(index) = candidates
                .iter()
                .position(|candidate| *candidate == backend)
            {
                ordered.push(candidates.remove(index));
            }
        }
        ordered.extend(candidates);
        ordered
    }

    pub(crate) fn device_args(self) -> Vec<String> {
        if self == Self::Vaapi {
            vec![
                "-init_hw_device".to_owned(),
                format!("vaapi=hw:{}", vaapi_node().display()),
            ]
        } else {
            Vec::new()
        }
    }

    pub(crate) fn filter_chain(self, scale: &str) -> String {
        if self == Self::Vaapi {
            format!("{scale},format=nv12,hwupload")
        } else {
            scale.to_owned()
        }
    }

    pub(crate) fn passes_pix_fmt(self) -> bool {
        self != Self::Vaapi
    }

    /// Human-readable summary of the exact quality mode the backend's
    /// encoder runs at, mirroring [`Gpu::quality_args`]; used for progress
    /// logging so the chosen heuristics are visible in the terminal.
    pub(crate) fn mode_label(self, crf: u8, preset: &str) -> String {
        match self {
            Self::Amf => format!("AMF quality mode {}, CQP qp {crf}", amf_quality(preset)),
            Self::Nvenc => format!("NVENC preset {}, VBR cq {crf}", nvenc_preset(preset)),
            Self::Qsv => format!("QSV preset {preset}, global quality {crf}"),
            Self::Vaapi => format!("VAAPI CQP qp {crf}"),
            Self::VideoToolbox => format!("VideoToolbox q {}", vt_quality(crf)),
            Self::Auto | Self::Off => unreachable!(),
        }
    }

    pub(crate) fn quality_args(self, crf: u8, preset: &str) -> Vec<String> {
        let mut args = Vec::new();
        match self {
            Self::Amf => {
                args.push("-quality".into());
                args.push(amf_quality(preset).into());
                args.push("-rc".into());
                args.push("cqp".into());
                for option in ["-qp_i", "-qp_p", "-qp_b"] {
                    args.push(option.into());
                    args.push(crf.to_string());
                }
            }
            Self::Nvenc => {
                args.push("-preset".into());
                args.push(nvenc_preset(preset).into());
                args.extend(["-rc".into(), "vbr".into()]);
                args.push("-cq".into());
                args.push(crf.to_string());
                args.extend(["-b:v".into(), "0".into()]);
            }
            Self::Qsv => {
                args.push("-preset".into());
                args.push(preset.into());
                args.push("-global_quality".into());
                args.push(crf.to_string());
            }
            Self::Vaapi => {
                args.extend(["-rc_mode".into(), "CQP".into()]);
                args.push("-qp".into());
                args.push(crf.to_string());
            }
            Self::VideoToolbox => {
                args.push("-q:v".into());
                args.push(vt_quality(crf).to_string());
            }
            Self::Auto | Self::Off => unreachable!(),
        }
        args
    }
}

/// The GPU VA-API uses: the first one that passed a trial encode.
static VAAPI_NODE: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn vaapi_node() -> PathBuf {
    let known = VAAPI_NODE.lock().unwrap_or_else(|error| error.into_inner());
    known
        .clone()
        .unwrap_or_else(|| "/dev/dri/renderD128".into())
}

fn use_vaapi_node(node: &Path) {
    *VAAPI_NODE.lock().unwrap_or_else(|error| error.into_inner()) = Some(node.to_owned());
}

type Trials = Mutex<Vec<(PathBuf, Gpu, Result<(), String>)>>;
static TRIALS: Trials = Mutex::new(Vec::new());

/// Tries every encoder again, because a driver was installed.
pub fn forget_trials() {
    TRIALS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clear();
}

pub fn local_path(path: &Path) -> PathBuf {
    // Force FFmpeg's local-file protocol, including paths containing colons.
    let mut url = std::ffi::OsString::from("file:");
    url.push(path);
    url.into()
}

#[derive(Clone)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: Option<PathBuf>,
    pub threads: usize,
    pub gpu: Gpu,
}

/// Which frames of a video FFmpeg should give.
#[derive(Clone, Copy)]
pub enum Take {
    /// So many from the start.
    First(usize),
    /// One of this many.
    Every(u8),
    /// One of this many in a section.
    Section(Section, u8),
}

impl Tools {
    fn probe_path(&self) -> PathBuf {
        self.ffprobe.clone().unwrap_or_else(|| {
            self.ffmpeg.with_file_name(if cfg!(windows) {
                "ffprobe.exe"
            } else {
                "ffprobe"
            })
        })
    }

    pub fn dimensions(&self, input: &Path) -> Result<(usize, usize)> {
        let stream = self.probe(input)?;
        Ok((stream.width, stream.height))
    }

    /// Whether the frames of a video come in groups of `hold`, of which all
    /// but the first only repeat it, as file2video writes them.
    pub fn repeats(&self, input: &Path, hold: u8) -> bool {
        let count = 4 * usize::from(hold);
        let out = Command::new(self.probe_path())
            .args(["-v", "error", "-protocol_whitelist", "file"])
            .args(["-format_whitelist", FORMATS, "-select_streams", "v:0"])
            .args(["-show_entries", "packet=size"])
            .args(["-read_intervals", &format!("%+#{count}")])
            .args(["-of", "default=noprint_wrappers=1:nokey=1"])
            .arg(local_path(input))
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let Ok(out) = out else {
            return false;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let sizes: Vec<&str> = text.split_whitespace().collect();
        hold > 1
            && sizes.len() == count
            && (0..)
                .zip(sizes)
                .all(|(at, size)| (size == "1") == (at % usize::from(hold) != 0))
    }

    /// Divides a video of `seconds` in sections that can be read apart from
    /// each other. `None` when that is not possible, or takes too long.
    pub fn sections(&self, input: &Path, seconds: f64) -> Option<Vec<Section>> {
        // Windows allows about 32,000 characters.
        const TOGETHER: usize = 1000;
        const PATIENCE: Duration = Duration::from_secs(60);
        let started = Instant::now();
        let count = (seconds / Section::SECONDS).ceil() as usize;
        let mut keyframes = Vec::new();
        for first in (0..count).step_by(TOGETHER) {
            // One packet at every place: FFmpeg goes to the keyframe before it.
            let places: Vec<String> = (first..count.min(first + TOGETHER))
                .map(|at| format!("{}%+#1", at as f64 * Section::SECONDS))
                .collect();
            let mut command = Command::new(self.probe_path());
            command
                .args(["-v", "error", "-protocol_whitelist", "file"])
                .args(["-format_whitelist", FORMATS, "-select_streams", "v:0"])
                .args(["-show_entries", "packet=pts_time,flags"])
                .args(["-read_intervals", &places.join(",")])
                .args(["-of", "csv=print_section=0"])
                .arg(local_path(input));
            crate::log::command(&command);
            // Without an index in the video this reads all of it every time.
            let left = PATIENCE.saturating_sub(started.elapsed());
            let text = answer(&mut command, left)?;
            for line in text.lines() {
                let (time, flags) = line.split_once(',')?;
                if !flags.starts_with('K') {
                    return None;
                }
                keyframes.push(time.parse().ok()?);
            }
        }
        Section::divide(keyframes, seconds)
    }

    /// Whether a video has sound.
    pub fn has_sound(&self, input: &Path) -> bool {
        Command::new(self.probe_path())
            .args(["-v", "error", "-protocol_whitelist", "file"])
            .args(["-format_whitelist", FORMATS, "-select_streams", "a:0"])
            .args(["-show_entries", "stream=codec_name"])
            .args(["-of", "default=noprint_wrappers=1:nokey=1"])
            .arg(local_path(input))
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|out| !out.stdout.trim_ascii().is_empty())
    }

    /// How long a video takes in seconds, when that is known.
    pub fn duration(&self, input: &Path) -> Option<f64> {
        let mut command = Command::new(self.probe_path());
        command
            .args(["-v", "error", "-protocol_whitelist", "file"])
            .args(["-format_whitelist", FORMATS])
            .args(["-show_entries", "format=duration"])
            .args(["-of", "default=noprint_wrappers=1:nokey=1"])
            .arg(local_path(input));
        let text = answer(&mut command, Duration::from_secs(30))?;
        let seconds: f64 = text.trim().parse().ok()?;
        (seconds.is_finite() && seconds > 0.0).then_some(seconds)
    }

    /// Reads the properties of the first video stream.
    pub fn probe(&self, input: &Path) -> Result<Stream> {
        let probe = self.probe_path();
        let out = Command::new(&probe)
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                FORMATS,
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,width,height,r_frame_rate,nb_frames:format=duration",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(local_path(input))
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()
            .with_context(|| {
                format!(
                    "could not run {} (install FFmpeg with ffprobe or pass --ffprobe)",
                    probe.display()
                )
            })?;
        ensure!(out.status.success(), "ffprobe failed ({})", out.status);
        let text = std::str::from_utf8(&out.stdout)?.trim();
        let stream = Stream::parse(text).context("video dimensions not found")?;
        validate_resolution(stream.width, stream.height)?;
        Ok(stream)
    }

    pub fn encode(&self, settings: &Settings, output: &Path) -> Result<Process> {
        let grid = settings.grid;
        let small = if settings.compact {
            format!("{}x{}", grid.width, grid.height)
        } else {
            format!("{}x{}", grid.width / grid.block, grid.height / grid.block)
        };
        let scale = if settings.compact {
            "null".to_owned()
        } else {
            format!(
                "scale={}:{}:flags=neighbor,setsar=1",
                grid.width, grid.height
            )
        };
        // One cell is one video pixel; even sparse quantization noise breaks
        // a cell value, so compact mode caps every quality setting at a level
        // whose Reed-Solomon overhead stays comfortably below the correction
        // capacity of the frame, regardless of what the caller passed.
        let crf = if settings.compact {
            settings
                .crf
                .min(max_crf(&settings.preset, settings.intra, 32))
        } else {
            settings.crf
        };
        let encoder = self.select_encoder(crf, &settings.preset)?;
        let mut cmd = self.command();
        if let Encoder::Gpu(backend) = encoder {
            for arg in backend.device_args() {
                cmd.arg(arg);
            }
        }
        cmd.arg("-y")
            .args(["-f", "rawvideo", "-pixel_format"])
            .arg(if settings.chroma { "yuv420p" } else { "gray" })
            .arg("-video_size")
            .arg(&small)
            .args([
                "-framerate",
                &settings.fps.to_string(),
                "-i",
                "pipe:0",
                "-an",
                "-filter_threads",
                "1",
            ]);
        if settings.intra {
            cmd.args(["-g", "1"]);
        }
        cmd.arg("-vf");
        let quality: Vec<String>;
        match encoder {
            Encoder::Cpu => {
                cmd.arg(&scale)
                    .args(["-c:v", "libx264", "-preset", &settings.preset])
                    .args(["-crf", &crf.to_string()])
                    .args(["-threads:v", &self.threads.to_string()]);
                if let Some(params) = noise_params(settings) {
                    cmd.args(["-x264-params", params]);
                }
                cmd.args(["-pix_fmt", "yuv420p", "-f", "mp4"]);
            }
            Encoder::Gpu(backend) => {
                cmd.arg(backend.filter_chain(&scale))
                    .args(["-c:v", backend.encoder_name()]);
                quality = backend.quality_args(crf, &settings.preset);
                cmd.args(&quality);
                if backend.passes_pix_fmt() {
                    cmd.args(["-pix_fmt", "yuv420p"]);
                }
                cmd.args(["-f", "mp4"]);
            }
        }
        cmd.arg(local_path(output))
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
        self.spawn(cmd)
    }

    // Hardware encoder candidates this FFmpeg build could run, discrete GPUs first.
    pub fn available_backends(&self) -> Vec<Gpu> {
        let Ok(list) = self.encoder_list() else {
            return Vec::new();
        };
        let gpus = crate::diag::gpu_names();
        Gpu::prioritized_candidates(&gpus)
            .into_iter()
            .filter(|backend| {
                list.split_whitespace()
                    .any(|word| word == backend.encoder_name())
            })
            .collect()
    }

    /// Whether this FFmpeg build has the named encoder.
    pub fn has_encoder(&self, name: &str) -> bool {
        self.encoder_list()
            .is_ok_and(|list| list.split_whitespace().any(|word| word == name))
    }

    fn encoder_list(&self) -> Result<Arc<str>> {
        crate::download::query(&self.ffmpeg, "-encoders")
            .with_context(|| format!("could not list the encoders of {}", self.ffmpeg.display()))
    }

    // A tiny trial encode: hardware encoders can be listed yet still fail
    // without a usable device. The source must be large enough for every
    // encoder's minimum frame size (AMF rejects 64x64 with AMF_OUT_OF_RANGE)
    // and emit more frames than the encoder buffers internally, or the null
    // muxer receives no packets and FFmpeg aborts with an unrelated error.
    // The answer is remembered: one run can encode many times.
    fn preflight(&self, backend: Gpu, crf: u8) -> Result<(), String> {
        let answers = || TRIALS.lock().unwrap_or_else(|error| error.into_inner());
        if let Some((_, _, known)) = answers()
            .iter()
            .find(|(ffmpeg, gpu, _)| *ffmpeg == self.ffmpeg && *gpu == backend)
        {
            return known.clone();
        }
        #[cfg(target_os = "linux")]
        let answer = if backend == Gpu::Vaapi {
            self.first_vaapi_node(crf)
        } else {
            self.trial_encode(backend, crf)
        };
        #[cfg(not(target_os = "linux"))]
        let answer = self.trial_encode(backend, crf);
        answers().push((self.ffmpeg.clone(), backend, answer.clone()));
        answer
    }

    /// Whether a hardware encoder really runs on this machine.
    pub fn usable(&self, backend: Gpu) -> bool {
        self.preflight(backend, 18).is_ok()
    }

    /// With several GPUs, the best one is not always the first device.
    #[cfg(target_os = "linux")]
    fn first_vaapi_node(&self, crf: u8) -> Result<(), String> {
        let mut first_error = None;
        let nodes = crate::driver::render_nodes();
        for node in &nodes {
            use_vaapi_node(node);
            match self.trial_encode(Gpu::Vaapi, crf) {
                Ok(()) => return Ok(()),
                Err(error) => first_error.get_or_insert(error),
            };
        }
        use_vaapi_node(&nodes[0]);
        Err(first_error.unwrap_or_default())
    }

    /// Whether this particular GPU can encode.
    pub fn try_card(&self, backend: Gpu, node: Option<&Path>) -> Result<(), String> {
        let listed = self
            .encoder_list()
            .is_ok_and(|list| list.split_whitespace().any(|w| w == backend.encoder_name()));
        if !listed {
            return Err("this FFmpeg build has no encoder for it".to_owned());
        }
        match (backend, node) {
            (Gpu::Vaapi, Some(node)) => {
                let before = vaapi_node();
                use_vaapi_node(node);
                let answer = self.trial_encode(backend, 18);
                use_vaapi_node(&before);
                answer
            }
            _ => self.preflight(backend, 18),
        }
    }

    fn trial_encode(&self, backend: Gpu, crf: u8) -> Result<(), String> {
        let mut cmd = Command::new(&self.ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .stdin(Stdio::null());
        for arg in backend.device_args() {
            cmd.arg(arg);
        }
        cmd.args(["-f", "lavfi", "-i", "color=c=black:s=256x256:r=30:d=1"])
            .arg("-vf");
        if backend.passes_pix_fmt() {
            cmd.arg("format=yuv420p");
        } else {
            cmd.arg("format=nv12,hwupload");
        }
        cmd.args(["-c:v", backend.encoder_name()]);
        let args = backend.quality_args(crf, "slow");
        for arg in &args {
            cmd.arg(arg);
        }
        cmd.args(["-f", "null", "-"]);
        crate::log::command(&cmd);
        if debug() {
            eprintln!("Trial encode with {}: {cmd:?}", backend.encoder_name());
        }
        let answer = match cmd.stderr(Stdio::piped()).spawn() {
            Ok(mut child) => {
                let mut pipe = child.stderr.take().unwrap();
                let mut text = String::new();
                let status = child.wait();
                let _ = pipe.read_to_string(&mut text);
                match status {
                    Ok(status) if status.success() => Ok(()),
                    Ok(status) => Err(trial_failure(&text, &status.to_string())),
                    Err(error) => Err(trial_failure(&text, &error.to_string())),
                }
            }
            Err(error) => Err(trial_failure("", &error.to_string())),
        };
        crate::log::note(format_args!("Trial encode: {answer:?}"));
        answer
    }

    pub(crate) fn select_encoder(&self, crf: u8, preset: &str) -> Result<Encoder> {
        if self.gpu == Gpu::Off {
            crate::details::runs_on_cpu();
            crate::details::show("Encoder", &format!("libx264, preset {preset}, CRF {crf}"));
            return Ok(Encoder::Cpu);
        }
        let forced = self.gpu != Gpu::Auto && self.gpu != Gpu::Off;
        let list = self.encoder_list()?;
        let candidates = if forced {
            vec![self.gpu]
        } else {
            let gpus = crate::diag::gpu_names();
            let ordered = Gpu::prioritized_candidates(&gpus);
            if ordered.first() != Gpu::candidates().first() && ordered.len() > 1 {
                eprintln!(
                    "Found GPU {}: trying {} first.",
                    crate::diag::gpu_names().join("; "),
                    ordered[0].encoder_name()
                );
            }
            if debug() {
                let names: Vec<&str> = ordered.iter().map(|g| g.encoder_name()).collect();
                eprintln!("GPU encoder order: {}.", names.join(", "));
            }
            ordered
        };
        for backend in candidates {
            let name = backend.encoder_name();
            if !list.split_whitespace().any(|word| word == name) {
                if forced {
                    bail!(
                        "{name} is not part of this FFmpeg build; pass --gpu off or install an FFmpeg with it"
                    );
                }
                eprintln!("GPU encoder {name} is not in this FFmpeg build; skipping.");
                continue;
            }
            match self.preflight(backend, crf) {
                Ok(()) => {
                    crate::details::runs_on_gpu(backend);
                    let mode = backend.mode_label(crf, preset);
                    crate::details::show("Encoder", &format!("{name}, {mode}"));
                    return Ok(Encoder::Gpu(backend));
                }
                Err(reason) if forced => bail!(
                    "{name} failed its trial encode: {reason}\nCheck your GPU driver, or pass --gpu off to encode on the CPU"
                ),
                Err(reason) => {
                    eprintln!(
                        "GPU encoder {name} failed its trial encode: {reason}; trying the next option."
                    );
                }
            }
        }
        if self.gpu == Gpu::Auto {
            eprintln!(
                "No usable GPU encoder found; falling back to CPU encoding (libx264).\nRun \"file2video drivers\" to check your GPU driver, or pass --gpu off to silence this."
            );
        }
        crate::details::runs_on_cpu();
        crate::details::show("Encoder", &format!("libx264, preset {preset}, CRF {crf}"));
        Ok(Encoder::Cpu)
    }

    pub fn decode(&self, input: &Path) -> Result<Process> {
        self.decode_with(input, None, Take::Every(1))
    }

    /// Gives the brightness of the frames of a video at another size.
    pub fn decode_scaled(
        &self,
        input: &Path,
        (width, height): (usize, usize),
        take: Take,
    ) -> Result<Process> {
        let every = match take {
            Take::First(_) => 1,
            Take::Every(every) | Take::Section(_, every) => every,
        };
        let skip = match every {
            0 | 1 => String::new(),
            _ => format!("select=not(mod(n\\,{every})),"),
        };
        let filter =
            format!("{skip}scale={width}:{height}:flags=bicubic,format=yuv420p,extractplanes=y");
        // FFmpeg gives every frame to another thread. Most of them only repeat
        // the previous one here, so few of the threads would have work.
        let mut tools = self.clone();
        if every > 1 && tools.threads == 0 {
            tools.threads = 32;
        }
        tools.decode_with(input, Some(&filter), take)
    }

    fn decode_with(&self, input: &Path, filter: Option<&str>, take: Take) -> Result<Process> {
        // Times are written with less precision than they have. This is less
        // than half a frame, also at 60 frames per second.
        const MARGIN: f64 = 0.004;
        let frame_sync = self.frame_sync_args()?;
        let mut cmd = self.command();
        if let Take::Section(section, _) = take {
            if let Some(start) = section.start {
                // Starts with the last keyframe that is not later.
                cmd.args(["-seek_timestamp", "1", "-noaccurate_seek", "-ss"]);
                cmd.arg(format!("{:.6}", start + MARGIN));
            }
            if let Some(length) = section.length {
                cmd.args(["-t", &format!("{:.6}", length - 2.0 * MARGIN)]);
            }
        }
        cmd.args([
            "-protocol_whitelist",
            "file",
            "-threads",
            &self.threads.to_string(),
            "-noautorotate",
            "-format_whitelist",
            FORMATS,
            "-i",
        ])
        .arg(local_path(input))
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-filter_threads",
            "1",
            frame_sync[0],
            frame_sync[1],
            "-threads:v",
            "1",
            "-f",
            "rawvideo",
        ]);
        match filter {
            Some(filter) => cmd.args(["-vf", filter]),
            None => cmd.args(["-pix_fmt", "yuv420p"]),
        };
        if let Take::First(frames) = take {
            cmd.args(["-frames:v", &frames.to_string()]);
        }
        cmd.arg("pipe:1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        self.spawn(cmd)
    }

    // FFmpeg added -fps_mode in 5.1 and removed -vsync in 9. Avoid
    // duplicating or dropping frames to match timestamps on either version.
    pub(crate) fn frame_sync_args(&self) -> Result<[&'static str; 2]> {
        let out = self.version_line()?;
        Ok(frame_sync_for(&out))
    }

    // Same version detect as frame_sync_args, but for a constant-frame-rate
    // output stream (stealth mode forces the looping background to the
    // output framerate).
    pub(crate) fn frame_sync_cfr_args(&self) -> Result<[&'static str; 2]> {
        Ok(
            if version_of(&self.version_line()?).is_some_and(|v| v < (5, 1)) {
                ["-vsync", "cfr"]
            } else {
                ["-fps_mode", "cfr"]
            },
        )
    }

    fn version_line(&self) -> Result<Arc<str>> {
        crate::download::query(&self.ffmpeg, "-version").with_context(|| {
            format!(
                "could not run {} (install FFmpeg or pass --ffmpeg)",
                self.ffmpeg.display()
            )
        })
    }

    pub(crate) fn command(&self) -> Command {
        let mut cmd = Command::new(&self.ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .stderr(Stdio::inherit());
        cmd
    }

    pub(crate) fn spawn(&self, mut cmd: Command) -> Result<Process> {
        // Capture the child's stderr in a draining thread; keeping only the
        // last lines means a mid-run failure reports the actual FFmpeg error
        // instead of a bare broken pipe, without risking a full pipe buffer.
        const TAIL_BYTES: usize = 8192;
        crate::log::command(&cmd);
        let tail_shared = Arc::new(Mutex::new(Vec::new()));
        let mut child = cmd.stderr(Stdio::piped()).spawn().with_context(|| {
            format!(
                "could not run {} (install FFmpeg with libx264 or pass --ffmpeg)",
                self.ffmpeg.display()
            )
        })?;
        let pipe = child.stderr.take().context("missing FFmpeg stderr")?;
        let shared = Arc::clone(&tail_shared);
        let reader = std::thread::spawn(move || {
            let mut pipe = pipe;
            let mut buffer = [0u8; 4096];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut tail = shared
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        tail.extend_from_slice(&buffer[..n]);
                        if tail.len() > TAIL_BYTES {
                            let excess = tail.len() - TAIL_BYTES;
                            tail.drain(..excess);
                        }
                    }
                }
            }
        });
        Ok(Process {
            child,
            waited: false,
            tail: Some((tail_shared, reader)),
        })
    }
}

pub(crate) enum Encoder {
    Cpu,
    Gpu(Gpu),
}

/// What a program writes, when it is ready in time and all went well.
fn answer(command: &mut Command, patience: Duration) -> Option<String> {
    let started = Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let pipe = child.stdout.take();
    // Stops it whatever happens next.
    let process = Process {
        child,
        waited: false,
        tail: None,
    };
    let mut pipe = pipe?;
    let reader = std::thread::Builder::new()
        .spawn(move || {
            let mut text = String::new();
            pipe.read_to_string(&mut text).map(|_| text)
        })
        .ok()?;
    while !reader.is_finished() {
        if started.elapsed() >= patience || crate::worker::cancelled() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let text = reader.join().ok()?.ok()?;
    let left = patience.saturating_sub(started.elapsed());
    process.done_within(left.min(Process::END)).ok()?;
    Some(text)
}

/// Waits until everything that a program reported was read. Something that it
/// started may still be running and could report more, but nobody waits long
/// for that.
fn join_tail(reader: JoinHandle<()>) {
    let started = Instant::now();
    while !reader.is_finished() {
        if started.elapsed() >= Duration::from_secs(2) {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let _ = reader.join();
}

impl Process {
    fn stderr_tail(&mut self) -> String {
        if let Some((shared, reader)) = self.tail.take() {
            join_tail(reader);
            let tail = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let text = String::from_utf8_lossy(tail.as_slice()).into_owned();
            if !text.trim().is_empty() {
                crate::log::note(format_args!("FFmpeg: {}", text.trim()));
            }
            let lines: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect();
            let start = lines.len().saturating_sub(4);
            return lines[start..].join("; ");
        }
        String::new()
    }

    /// Waits for the end, but stops as soon as `check` fails.
    fn wait(&mut self, check: impl Fn() -> io::Result<()>) -> io::Result<ExitStatus> {
        // FFmpeg may wait for the end of its input.
        drop(self.child.stdin.take());
        let status = loop {
            if let Some(status) = self.child.try_wait()? {
                break status;
            }
            check()?;
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        self.waited = true;
        Ok(status)
    }

    /// Waits until FFmpeg is ready, or stops it when the job is cancelled.
    pub fn finish(mut self) -> Result<()> {
        let status = self.wait(crate::worker::check)?;
        // Also collects the warnings of a successful run for the log.
        let tail = self.stderr_tail();
        if !status.success() {
            if tail.is_empty() {
                bail!("FFmpeg failed ({status})");
            }
            bail!("FFmpeg failed ({status}): {tail}");
        }
        Ok(())
    }

    /// Attaches the captured FFmpeg output to an error that happened while
    /// the process was still running (for example a broken pipe after FFmpeg
    /// exited), then stops the process.
    pub fn explain(mut self, error: anyhow::Error) -> anyhow::Error {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.waited = true;
        let tail = self.stderr_tail();
        if tail.is_empty() {
            error
        } else {
            error.context(format!("FFmpeg reported: {tail}"))
        }
    }
}

fn debug() -> bool {
    std::env::var_os("FILE2VIDEO_DEBUG").is_some_and(|value| value != "0" && !value.is_empty())
}

fn trial_failure(stderr: &str, fallback: &str) -> String {
    let generic = |line: &str| {
        line.starts_with("[out#") || line.contains("Nothing was written into output file")
    };
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !generic(line))
        .collect();
    if lines.is_empty() {
        return fallback.to_owned();
    }
    lines.join("; ")
}

fn amf_quality(preset: &str) -> &'static str {
    match preset {
        "ultrafast" | "superfast" | "veryfast" | "faster" => "speed",
        "fast" | "medium" => "balanced",
        _ => "quality",
    }
}

fn nvenc_preset(preset: &str) -> &'static str {
    match preset {
        "ultrafast" => "p1",
        "superfast" => "p2",
        "veryfast" => "p3",
        "faster" | "fast" => "p4",
        "medium" => "p5",
        "slow" | "slower" => "p6",
        _ => "p7",
    }
}

fn vt_quality(crf: u8) -> u8 {
    100u8.saturating_sub(crf)
}

fn version_of(version_line: &str) -> Option<(u32, u32)> {
    let version = version_line
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(2));
    version.and_then(|v| {
        let mut parts = v.trim_start_matches('n').split('.');
        let major: u32 = parts.next()?.parse().ok()?;
        let minor = parts
            .next()
            .and_then(|s| s.split('-').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        Some((major, minor))
    })
}

fn frame_sync_for(version_line: &str) -> [&'static str; 2] {
    if version_of(version_line).is_some_and(|v| v < (5, 1)) {
        ["-vsync", "0"]
    } else {
        ["-fps_mode", "passthrough"]
    }
}

#[derive(Clone)]
pub struct Settings {
    /// The cell grid: one cell per frame fed to FFmpeg. In compact mode a
    /// cell is one video pixel; otherwise a cell is a grid.block pixel square.
    pub grid: Grid,
    /// The nominal grid stored in the transport header.
    pub display: Grid,
    pub fps: u8,
    pub crf: u8,
    pub preset: String,
    /// Luma levels per cell: 4 (16 levels).
    pub cell_bits: u8,
    /// Store the video at cell resolution instead of full resolution.
    pub compact: bool,
    /// Store payload cells in the U and V chroma planes as well (+50% capacity).
    pub chroma: bool,
    /// Encode every frame as an all-intra keyframe.
    pub intra: bool,
}

type Tail = (Arc<Mutex<Vec<u8>>>, JoinHandle<()>);

pub struct Process {
    pub child: Child,
    waited: bool,
    tail: Option<Tail>,
}

impl Process {
    /// More than a program needs to end when it has nothing more to say.
    const END: Duration = Duration::from_secs(5);

    /// Waits for the end of a program that has nothing more to say, and tells
    /// whether all went well. It is stopped when it does not end by itself.
    pub fn done(self) -> io::Result<()> {
        self.done_within(Self::END)
    }

    fn done_within(mut self, patience: Duration) -> io::Result<()> {
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait()? {
                break status;
            }
            if started.elapsed() >= patience || crate::worker::cancelled() {
                return Err(io::Error::other("FFmpeg does not stop"));
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        self.waited = true;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("FFmpeg failed ({status})")))
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.waited {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some((_, reader)) = self.tail.take() {
            join_tail(reader);
        }
    }
}

/// The first video stream of a file.
#[derive(Debug, PartialEq)]
pub struct Stream {
    pub codec: String,
    pub width: usize,
    pub height: usize,
    /// Frames per second; zero when unknown.
    pub fps: f64,
    /// Only when the file tells.
    pub frames: Option<u64>,
    pub seconds: Option<f64>,
}

impl Stream {
    fn parse(text: &str) -> Option<Self> {
        let field = |name: &str| {
            text.lines()
                .filter_map(|line| line.trim().split_once('='))
                .find_map(|(key, value)| (key == name).then_some(value))
        };
        let fps = field("r_frame_rate").and_then(|rate| {
            let (frames, seconds) = rate.split_once('/')?;
            Some(frames.parse::<f64>().ok()? / seconds.parse::<f64>().ok()?)
        });
        Some(Self {
            codec: field("codec_name").unwrap_or("unknown").to_owned(),
            width: field("width")?.parse().ok()?,
            height: field("height")?.parse().ok()?,
            fps: fps.filter(|fps| fps.is_finite()).unwrap_or(0.0),
            frames: field("nb_frames").and_then(|count| count.parse().ok()),
            seconds: field("duration")
                .and_then(|seconds| seconds.parse().ok())
                .filter(|seconds: &f64| seconds.is_finite() && *seconds > 0.0),
        })
    }
}

/// The containers that may hold a video: those of file2video and of websites.
const FORMATS: &str = "mov,matroska,webm";

pub struct Progress {
    label: &'static str,
    interval: Instant,
    reported: Instant,
    enabled: bool,
    total: u64,
}

impl Progress {
    pub fn new(label: &'static str, total: u64) -> Self {
        use std::io::IsTerminal;
        Self {
            label,
            interval: Instant::now(),
            reported: Instant::now(),
            enabled: io::stderr().is_terminal(),
            total,
        }
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    /// Reports a finished frame; fails when the window cancelled the job.
    pub fn update(&mut self, n: u64, bytes: u64) -> io::Result<()> {
        crate::worker::check()?;
        let status = crate::details::advance(n, self.total, bytes);
        let crate::details::Status { seconds, bytes } = status;
        if crate::worker::active()
            && (n == self.total || self.reported.elapsed().as_millis() >= 200)
        {
            crate::worker::progress(n, self.total);
            crate::worker::ready(bytes);
            crate::worker::live(&crate::details::live(n, self.total, &status));
            self.reported = Instant::now();
        }
        if self.enabled && self.interval.elapsed().as_secs() >= 2 {
            let eta = if n > 0 && self.total > n {
                human_duration((seconds / n as f64 * (self.total - n) as f64).ceil() as u64)
            } else {
                "?".to_owned()
            };
            eprintln!(
                "{}: {n}/{} frames ({:.1}%) | {} | {} | elapsed {} | eta {}{}",
                self.label,
                self.total,
                (n as f64 / self.total as f64) * 100.0,
                crate::details::frame_rate(n, seconds),
                crate::details::rate(bytes, seconds),
                human_duration(seconds.ceil() as u64),
                eta,
                crate::details::written().map_or(String::new(), |size| format!(
                    " | video {}",
                    size_text(size)
                )),
            );
            self.interval = Instant::now();
        }
        Ok(())
    }
}

pub fn human_duration(seconds: u64) -> String {
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    if minutes >= 60 {
        format!("{}h{:02}m{:02}s", minutes / 60, minutes % 60, seconds)
    } else if minutes > 0 {
        format!("{minutes}m{seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

/// A file size in the units that Windows shows.
pub fn size_text(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "bytes";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit == "bytes" {
        format!("{bytes} bytes")
    } else {
        format!("{value:.1} {unit}")
    }
}

pub fn speed(bytes: u64, seconds: f64) -> String {
    let rate = bytes as f64 / seconds / (1024.0 * 1024.0);
    format!("{rate:.1} MB/s")
}

/// Rows of noise behind the last data cell: two macroblocks.
const FILLER_ROWS: usize = 32;

pub struct Sink<W> {
    pipe: W,
    width: usize,
    grid: Vec<u8>,
    pos: usize,
    sent: u64,
    bytes: u64,
    progress: Progress,
}

impl<W: Write> Sink<W> {
    // The frame buffer is a full Y plane followed, in chroma mode, by the U
    // and V planes; the payload nibbles flow through Y, U and V in that order.
    pub fn new(pipe: W, grid: Grid, chroma: bool, frames: u64) -> Self {
        let cells = grid.bits() + if chroma { grid.bits() / 2 } else { 0 };
        Self {
            pipe,
            width: grid.width,
            grid: vec![0; cells],
            pos: 0,
            sent: 0,
            bytes: 0,
            progress: Progress::new("Encode", frames),
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<()> {
        self.bytes += bytes.len() as u64;
        let mut bytes = bytes;
        while let Some((&first, rest)) = bytes.split_first() {
            let room = self.grid.len() - self.pos;
            if room == 1 {
                // An odd cell count splits this byte over two frames.
                self.grid[self.pos] = (first >> 4) * 17;
                self.flush_frame()?;
                self.grid[0] = (first & 0x0f) * 17;
                self.pos = 1;
                bytes = rest;
                continue;
            }
            let (now, later) = bytes.split_at(bytes.len().min(room / 2));
            let cells = &mut self.grid[self.pos..self.pos + 2 * now.len()];
            for (pair, &byte) in cells.as_chunks_mut::<2>().0.iter_mut().zip(now) {
                *pair = [(byte >> 4) * 17, (byte & 0x0f) * 17];
            }
            self.pos += 2 * now.len();
            if self.pos == self.grid.len() {
                self.flush_frame()?;
            }
            bytes = later;
        }
        Ok(())
    }

    fn flush_frame(&mut self) -> Result<()> {
        self.pipe
            .write_all(&self.grid)
            .context("could not send frame to FFmpeg")?;
        self.pos = 0;
        self.sent += 1;
        self.progress.update(self.sent, self.bytes)?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        if self.pos > 0 {
            // A border of noise keeps the flat rest away from the data.
            let border = FILLER_ROWS * self.width;
            let (noisy, flat) = {
                let rest = &mut self.grid[self.pos..];
                let border = border.min(rest.len());
                rest.split_at_mut(border)
            };
            for (cell, noise) in noisy.iter_mut().zip(filler()) {
                *cell = (noise >> 4) * 17;
            }
            flat.fill(0);
            self.flush_frame()?;
        }
        Ok(())
    }
}

type Sampler = fn(&[u8], Grid, &mut [u8]);

fn sampler(block: usize) -> Sampler {
    match block {
        8 => sample4::<8>,
        10 => sample4::<10>,
        12 => sample4::<12>,
        16 => sample4::<16>,
        20 => sample4::<20>,
        _ => unreachable!(),
    }
}

fn sample4<const B: usize>(frame: &[u8], grid: Grid, cells: &mut [u8]) {
    let quarter = B / 4;
    let center = B - 2 * quarter;
    let columns = grid.width / B;
    for (y, row) in cells.chunks_exact_mut(columns).enumerate() {
        let start = (y * B + quarter) * grid.width + quarter;
        for (x, cell) in row.iter_mut().enumerate() {
            let mut sum = 0u32;
            let origin = start + x * B;
            for dy in 0..center {
                let offset = origin + dy * grid.width;
                for &value in &frame[offset..offset + center] {
                    sum += u32::from(value);
                }
            }
            *cell = (((sum / (center * center) as u32) + 8) / 17) as u8;
        }
    }
}

fn pack_nibbles(cells: &[u8]) -> u8 {
    (cells[0] << 4) | cells[1]
}

// Maps limited studio range (16..235) back to full range; matches the
// grayscale conversion FFmpeg applies down to the exact rounding.
fn unmap_studio_range(plane: &mut [u8]) {
    for value in plane.iter_mut() {
        let expanded = (u32::from(*value).saturating_sub(16) * 255 + 109) / 219;
        *value = expanded.min(255) as u8;
    }
}

/// A full-range pixel's nearest of the 16 levels: exactly `(v + 8) / 17`.
fn full_range_nibble(value: u8) -> u8 {
    ((u16::from(value) * 15 + 135) >> 8) as u8
}

/// The same level for a limited-range pixel: exactly `unmap_studio_range`
/// followed by `(v + 8) / 17`, in one step that vectorizes well.
fn studio_range_nibble(value: u8) -> u8 {
    let scaled = u16::from(value.saturating_sub(16).min(219)) * 5 + 36;
    ((u32::from(scaled) * 898) >> 16) as u8
}

/// Packs one-pixel cells straight into payload bytes. In chroma mode the
/// planes follow each other just like the cells the encoder wrote.
fn pack_pixels(pixels: &[u8], studio: bool, out: &mut [u8]) {
    let pairs = pixels.as_chunks::<2>().0;
    if studio {
        for (byte, &[high, low]) in out.iter_mut().zip(pairs) {
            *byte = (studio_range_nibble(high) << 4) | studio_range_nibble(low);
        }
    } else {
        for (byte, &[high, low]) in out.iter_mut().zip(pairs) {
            *byte = (full_range_nibble(high) << 4) | full_range_nibble(low);
        }
    }
}

/// Reads a pipe ahead on its own thread, so FFmpeg keeps decoding while the
/// previous frames are corrected, decrypted and written. The thread ends when
/// the pipe closes or this reader is dropped.
pub struct Prefetch {
    chunks: mpsc::Receiver<io::Result<Vec<u8>>>,
    spare: mpsc::Sender<Vec<u8>>,
    current: Vec<u8>,
    pos: usize,
}

impl Prefetch {
    const CHUNK: usize = 1 << 20;
    /// Finished chunks that may wait for the consumer.
    const AHEAD: usize = 16;

    pub fn new(mut pipe: impl Read + Send + 'static) -> Self {
        let (ready, chunks) = mpsc::sync_channel(Self::AHEAD);
        let (spare, spares) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            loop {
                let mut chunk = spares.try_recv().unwrap_or_default();
                chunk.clear();
                chunk.reserve_exact(Self::CHUNK);
                let outcome = pipe
                    .by_ref()
                    .take(Self::CHUNK as u64)
                    .read_to_end(&mut chunk);
                let message = match outcome {
                    Ok(0) => return,
                    Ok(_) => Ok(chunk),
                    Err(error) => Err(error),
                };
                let failed = message.is_err();
                if ready.send(message).is_err() || failed {
                    return;
                }
            }
        });
        Self {
            chunks,
            spare,
            current: Vec::new(),
            pos: 0,
        }
    }
}

impl Read for Prefetch {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.pos == self.current.len() {
            // A closed channel is the end of the stream.
            let Ok(chunk) = self.chunks.recv() else {
                return Ok(0);
            };
            let _ = self
                .spare
                .send(std::mem::replace(&mut self.current, chunk?));
            self.pos = 0;
        }
        let n = out.len().min(self.current.len() - self.pos);
        out[..n].copy_from_slice(&self.current[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

pub struct Source<R> {
    pipe: R,
    image: Vec<u8>,
    /// The current frame: packed payload bytes in compact mode, otherwise
    /// one nibble per cell.
    units: Vec<u8>,
    pos: usize,
    grid: Grid,
    /// Averages block-scaled cells; compact videos have one pixel per cell.
    sampler: Option<Sampler>,
    cell_bits: u8,
    chroma: bool,
    read: u64,
    bytes: u64,
    progress: Progress,
}

impl<R: Read> Source<R> {
    pub fn open(
        mut pipe: R,
        width: usize,
        height: usize,
        block: Option<usize>,
    ) -> Result<(Self, usize, u64)> {
        // Always receive yuv420p frames; the Y plane carries the payload in
        // every mode, and the U and V planes carry more payload in chroma
        // mode. The Y-first plane order matches the pack order below.
        let luma_pixels = width * height;
        let quarter_plane = luma_pixels / 4;
        let mut image = vec![0; luma_pixels + 2 * quarter_plane];
        pipe.read_exact(&mut image)
            .context("no complete first frame from FFmpeg")?;
        // Non-chroma videos store a full-range gray frame, which FFmpeg maps
        // to the limited studio range when encoding. Recover it here so data
        // written by every released build keeps decoding correctly.
        let mut luma = image[..luma_pixels].to_vec();
        unmap_studio_range(&mut luma);
        let mut head = [0; TRANSPORT_SIZE];
        let blocks = block
            .as_ref()
            .map(std::slice::from_ref)
            .unwrap_or(&BLOCK_SIZES);
        for &block in blocks {
            let Ok(grid) = (Grid {
                width,
                height,
                block,
            })
            .validate() else {
                continue;
            };
            let sample = sampler(block);
            let mut cells = vec![0u8; grid.bits()];
            sample(&luma, grid, &mut cells);
            for (byte, unit) in head.iter_mut().zip(cells.as_chunks::<2>().0) {
                *byte = pack_nibbles(unit);
            }
            if let Ok(header) = parse_transport(&head)
                && !header.compact
                && header.width == width
                && header.height == height
                && header.block == block
                && header.cell_bits == 4
            {
                return Ok((
                    Self {
                        pipe,
                        image,
                        units: cells,
                        pos: TRANSPORT_SIZE * 2,
                        grid,
                        sampler: Some(sample),
                        cell_bits: 4,
                        chroma: false,
                        read: 1,
                        bytes: 0,
                        progress: Progress::new("Decode", 1),
                    },
                    header.parity,
                    header.protected,
                ));
            }
        }
        if width * height >= TRANSPORT_SIZE * 2 {
            let grid = Grid {
                width,
                height,
                block: 1,
            };
            for chroma in [false, true] {
                pack_pixels(&image[..TRANSPORT_SIZE * 2], !chroma, &mut head);
                let voted = parse_transport(&head)
                    .ok()
                    .filter(|header| header.compact && header.chroma == chroma);
                let mut found = voted.map(|header| (header.parity, header.protected));
                let first = TRANSPORT_SIZE * 2..(TRANSPORT_SIZE + crate::ecc::WORD) * 2;
                if (voted.is_some() || resembles_transport(&head))
                    && let Some(pixels) = image.get(first)
                {
                    let mut word = [0; crate::ecc::WORD];
                    pack_pixels(pixels, !chroma, &mut word);
                    let expected = voted.map(|header| header.parity);
                    if let Some((parity, layout)) = crate::ecc::first_layout(&word, expected) {
                        found = Some((parity, layout.protected));
                    }
                }
                if let Some((parity, protected)) = found {
                    let pixels = if chroma { image.len() } else { luma_pixels };
                    let mut units = vec![0; pixels / 2];
                    pack_pixels(&image[..pixels], !chroma, &mut units);
                    return Ok((
                        Self {
                            pipe,
                            image,
                            units,
                            pos: TRANSPORT_SIZE,
                            grid,
                            sampler: None,
                            cell_bits: 4,
                            chroma,
                            read: 1,
                            bytes: 0,
                            progress: Progress::new("Decode", 1),
                        },
                        parity,
                        protected,
                    ));
                }
            }
        }
        anyhow::bail!("not a file2video video; wrong layout or damaged first frame")
    }

    pub fn set_frames(&mut self, expected: u64) {
        self.progress.total = expected;
    }

    pub fn grid(&self) -> Grid {
        self.grid
    }

    pub fn cell_bits(&self) -> u8 {
        self.cell_bits
    }

    pub fn chroma(&self) -> bool {
        self.chroma
    }

    pub fn compact(&self) -> bool {
        self.sampler.is_none()
    }

    fn next_frame(&mut self) -> io::Result<()> {
        self.pipe.read_exact(&mut self.image)?;
        if let Some(sample) = self.sampler {
            let luma = &mut self.image[..self.grid.width * self.grid.height];
            unmap_studio_range(luma);
            sample(luma, self.grid, &mut self.units);
            self.bytes += self.units.len() as u64 / 2;
        } else {
            pack_pixels(&self.image, !self.chroma, &mut self.units);
            self.bytes += self.units.len() as u64;
        }
        self.read += 1;
        self.progress.update(self.read, self.bytes)?;
        self.pos = 0;
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        let mut extra = [0; 1];
        ensure!(
            self.pipe.read(&mut extra)? == 0,
            "unexpected extra video frames"
        );
        Ok(())
    }
}

impl<R: Read> crate::ecc::Reread for Source<R> {}

impl<R: Read> Read for Source<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.pos == self.units.len() {
            self.next_frame()?;
        }
        if self.sampler.is_none() {
            let n = out.len().min(self.units.len() - self.pos);
            out[..n].copy_from_slice(&self.units[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        let units = usize::from(8 / self.cell_bits);
        let n = out.len().min((self.units.len() - self.pos) / units);
        if n != 0 {
            let end = self.pos + n * units;
            for (byte, chunk) in out
                .iter_mut()
                .zip(self.units[self.pos..end].chunks_exact(units))
            {
                *byte = pack_nibbles(chunk);
            }
            self.pos = end;
            return Ok(n);
        }
        let mut chunk = [0; 8];
        let tail = self.units.len() - self.pos;
        chunk[..tail].copy_from_slice(&self.units[self.pos..]);
        self.next_frame()?;
        chunk[tail..units].copy_from_slice(&self.units[..units - tail]);
        self.pos = units - tail;
        out[0] = pack_nibbles(&chunk[..units]);
        Ok(1)
    }
}

pub fn default_ffmpeg() -> &'static OsStr {
    OsStr::new(if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    })
}

#[cfg(test)]
mod tests {
    use super::{
        Gpu, Prefetch, Settings, Sink, Source, Stream, amf_quality, frame_sync_for,
        full_range_nibble, human_duration, noise_params, nvenc_preset, pack_nibbles, sampler,
        speed, studio_range_nibble, trial_failure, unmap_studio_range, vt_quality,
    };
    use crate::format::{self, Grid};
    use std::io::{Cursor, Read};

    #[cfg(unix)]
    #[test]
    fn an_answer_does_not_wait_for_a_program_that_stays() {
        use super::{Command, Duration, Instant, answer};
        let ask = |script: &str, seconds| {
            let started = Instant::now();
            let mut command = Command::new("sh");
            let text = answer(command.args(["-c", script]), Duration::from_secs(seconds));
            (text, started.elapsed().as_secs())
        };
        assert_eq!(ask("echo yes", 60).0.as_deref(), Some("yes\n"));
        assert_eq!(ask("echo no; exit 1", 60).0, None);
        // It said everything, but does not end.
        let (text, took) = ask("echo no; exec >&-; exec sleep 100", 60);
        assert_eq!(text, None);
        assert!(took < 40, "{took} s");
        // It says nothing.
        let (text, took) = ask("exec sleep 100", 1);
        assert_eq!(text, None);
        assert!(took < 40, "{took} s");
    }

    #[test]
    fn fast_nibble_conversion_matches_the_reference_for_every_pixel() {
        for value in 0..=255u8 {
            assert_eq!(
                full_range_nibble(value),
                ((u16::from(value) + 8) / 17) as u8
            );
            let mut plane = [value];
            unmap_studio_range(&mut plane);
            assert_eq!(
                studio_range_nibble(value),
                ((u16::from(plane[0]) + 8) / 17) as u8,
                "pixel {value}"
            );
        }
    }

    #[test]
    fn prefetch_keeps_the_stream_intact() {
        let data: Vec<u8> = (0..Prefetch::CHUNK * 3 + 17)
            .map(|i| (i * 31 + i / 251) as u8)
            .collect();
        let mut out = Vec::new();
        Prefetch::new(Cursor::new(data.clone()))
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, data);
        // Dropping it early must not hang on the waiting thread.
        drop(Prefetch::new(std::io::repeat(1)));
    }

    #[test]
    fn only_motion_searching_cell_encodes_get_the_noise_parameters() {
        let grid = Grid {
            width: 256,
            height: 256,
            block: 1,
        };
        let settings = |preset: &str, intra| Settings {
            grid,
            display: grid,
            fps: 30,
            crf: 8,
            preset: preset.to_owned(),
            cell_bits: 4,
            compact: true,
            chroma: false,
            intra,
        };
        assert!(noise_params(&settings("faster", false)).is_some());
        assert!(noise_params(&settings("veryslow", false)).is_some());
        assert!(noise_params(&settings("ultrafast", false)).is_none());
        assert!(noise_params(&settings("faster", true)).is_none());
    }

    #[test]
    fn packs_nibbles() {
        assert_eq!(pack_nibbles(&[12, 5]), 0xc5);
        assert_eq!(pack_nibbles(&[0, 15]), 0x0f);
    }

    // Emulates what FFmpeg does to a gray input frame: maps the full range
    // to the limited studio range and scales it up with nearest neighbor.
    fn emulate_ffmpeg_scale(raw: &[u8], grid: Grid) -> Vec<u8> {
        let frame_cells = grid.bits();
        let frame_pixels = grid.width * grid.height;
        let columns = grid.width / grid.block;
        let mut out = vec![0u8; raw.len() / frame_cells * frame_pixels];
        for (frame, small) in out
            .chunks_exact_mut(frame_pixels)
            .zip(raw.chunks_exact(frame_cells))
        {
            for (y, row) in frame.chunks_exact_mut(grid.width).enumerate() {
                for (x, pixel) in row.iter_mut().enumerate() {
                    *pixel = to_studio_range(small[(y / grid.block) * columns + x / grid.block]);
                }
            }
        }
        out
    }

    fn to_studio_range(value: u8) -> u8 {
        16 + ((u32::from(value) * 219 + 127) / 255) as u8
    }

    #[test]
    fn round_trips_16_level_full_resolution_frames() {
        let grid = Grid {
            width: 648,
            height: 360,
            block: 8,
        }
        .validate()
        .unwrap();
        let mut seed = 0x1234_abcdu32;
        let data: Vec<u8> = (0..4096)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        let mut raw = Vec::new();
        {
            let mut sink = Sink::new(&mut raw, grid, false, 1);
            sink.push(&format::transport(grid, 64, 285, 4, false, false))
                .unwrap();
            sink.push(&[7u8; format::ECC_SIZE]).unwrap();
            sink.push(&data).unwrap();
            sink.finish().unwrap();
        }
        let frame_pixels = grid.width * grid.height;
        let mut expanded = Vec::new();
        for frame in emulate_ffmpeg_scale(&raw, grid).chunks(frame_pixels) {
            expanded.extend_from_slice(frame);
            expanded.extend(std::iter::repeat_n(128u8, frame_pixels / 2));
        }
        let (mut source, parity, protected) =
            Source::open(Cursor::new(&expanded), 648, 360, None).unwrap();
        assert_eq!(parity, 64);
        assert_eq!(protected, 285);
        assert_eq!(source.cell_bits(), 4);
        let mut ecc = [0; 30];
        source.read_exact(&mut ecc).unwrap();
        let mut out = vec![0; data.len()];
        source.read_exact(&mut out).unwrap();
        assert_eq!(out, data);
        source.finish().unwrap();
    }

    #[test]
    fn round_trips_compact_one_pixel_cells() {
        let grid = Grid {
            width: 256,
            height: 256,
            block: 1,
        };
        let display = Grid {
            width: 648,
            height: 360,
            block: 8,
        };
        let mut seed = 0x9e37_79b9u32;
        let data: Vec<u8> = (0..4096)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        let mut raw = Vec::new();
        {
            let mut sink = Sink::new(&mut raw, grid, false, 1);
            sink.push(&format::transport(display, 64, 285, 4, true, false))
                .unwrap();
            sink.push(&[7u8; format::ECC_SIZE]).unwrap();
            sink.push(&data).unwrap();
            sink.finish().unwrap();
        }
        raw.extend(std::iter::repeat_n(128u8, 256 * 256 / 2));
        for pixel in &mut raw[..256 * 256] {
            *pixel = to_studio_range(*pixel);
        }
        let (mut source, parity, protected) =
            Source::open(Cursor::new(&raw), 256, 256, None).unwrap();
        assert_eq!(parity, 64);
        assert_eq!(protected, 285);
        assert_eq!(source.cell_bits(), 4);
        assert!(!source.chroma());
        let mut ecc = [0; format::ECC_SIZE];
        source.read_exact(&mut ecc).unwrap();
        let mut out = vec![0; data.len()];
        source.read_exact(&mut out).unwrap();
        assert_eq!(out, data);
        source.finish().unwrap();
    }

    #[test]
    fn round_trips_compact_chroma_cells() {
        let grid = Grid {
            width: 256,
            height: 256,
            block: 1,
        };
        let display = Grid {
            width: 648,
            height: 360,
            block: 8,
        };
        let mut seed = 0x1f2e_3d4cu32;
        let data: Vec<u8> = (0..4096)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        let mut raw = Vec::new();
        {
            let mut sink = Sink::new(&mut raw, grid, true, 1);
            sink.push(&format::transport(display, 64, 285, 4, true, true))
                .unwrap();
            sink.push(&[7u8; format::ECC_SIZE]).unwrap();
            sink.push(&data).unwrap();
            sink.finish().unwrap();
        }
        let (mut source, parity, protected) =
            Source::open(Cursor::new(&raw), 256, 256, None).unwrap();
        assert_eq!(parity, 64);
        assert_eq!(protected, 285);
        assert_eq!(source.cell_bits(), 4);
        assert!(source.chroma());
        let mut ecc = [0; format::ECC_SIZE];
        source.read_exact(&mut ecc).unwrap();
        let mut out = vec![0; data.len()];
        source.read_exact(&mut out).unwrap();
        assert_eq!(out, data);
        source.finish().unwrap();
    }

    #[test]
    fn samples_luma_levels_back_to_nibbles() {
        let grid = Grid {
            width: 648,
            height: 360,
            block: 8,
        }
        .validate()
        .unwrap();
        let frame = vec![17u8; grid.width * grid.height];
        let mut cells = vec![0u8; grid.bits()];
        sampler(8)(&frame, grid, &mut cells);
        assert_eq!(cells[0], 1);
        assert!(cells[..grid.bits()].iter().all(|&cell| cell == 1));
    }

    #[test]
    fn chooses_supported_frame_sync_option() {
        for version in ["4.4.2-0ubuntu0.22.04.1", "5.0-static"] {
            assert_eq!(
                frame_sync_for(&format!("ffmpeg version {version} Copyright")),
                ["-vsync", "0"]
            );
        }
        for version in ["5.1.6", "9.0.2", "n8.0.1", "N-123456-g12345"] {
            assert_eq!(
                frame_sync_for(&format!("ffmpeg version {version} Copyright")),
                ["-fps_mode", "passthrough"]
            );
        }
    }

    #[test]
    fn hybrid_laptops_prefer_the_discrete_gpu() {
        if cfg!(target_os = "macos") {
            return;
        }
        let hybrid = vec![
            "AMD Radeon(TM) 760M Graphics".to_owned(),
            "NVIDIA GeForce RTX 4060 Laptop GPU".to_owned(),
        ];
        assert_eq!(Gpu::prioritized_candidates(&hybrid)[0], Gpu::Nvenc);
        let arc = Gpu::prioritized_candidates(&["Intel(R) Arc(TM) Graphics".to_owned()])[0];
        if cfg!(target_os = "linux") {
            assert_eq!(arc, Gpu::Vaapi);
        } else {
            assert_eq!(arc, Gpu::Qsv);
        }
        let integrated = vec!["AMD Radeon(TM) Graphics".to_owned()];
        assert_eq!(
            Gpu::prioritized_candidates(&integrated),
            Gpu::candidates().to_vec()
        );
        assert_eq!(Gpu::prioritized_candidates(&[]), Gpu::candidates().to_vec());
    }

    #[test]
    fn virtual_only_adapters_keep_the_default_order() {
        // A mirrored USB display must never steer the encoder choice.
        let names = vec!["USB Mobile Monitor Virtual Display (driver 2.0.0.1)".to_owned()];
        assert_eq!(
            Gpu::prioritized_candidates(&names),
            Gpu::candidates().to_vec()
        );
    }

    #[test]
    fn the_real_igpu_is_picked_beside_a_virtual_display() {
        if cfg!(target_os = "macos") {
            return;
        }
        // The reported machine: a mirrored display plus an AMD 760M iGPU.
        let mixed = vec![
            "USB Mobile Monitor Virtual Display (driver 2.0.0.1)".to_owned(),
            "AMD Radeon (TM) Graphics (driver 32.0.31033.3)".to_owned(),
        ];
        let first = Gpu::prioritized_candidates(&mixed)[0];
        if cfg!(windows) {
            assert_eq!(first, Gpu::Amf);
        } else {
            assert_eq!(first, Gpu::Vaapi);
        }
    }

    #[test]
    fn integrated_graphics_prefer_the_vendor_backend() {
        if cfg!(target_os = "macos") {
            return;
        }
        let intel = vec!["Intel(R) UHD Graphics 770".to_owned()];
        let first = Gpu::prioritized_candidates(&intel)[0];
        if cfg!(target_os = "linux") {
            assert_eq!(first, Gpu::Vaapi);
        } else {
            assert_eq!(first, Gpu::Qsv);
        }
    }

    #[test]
    fn stream_properties_are_understood() {
        let text = "codec_name=h264\nwidth=1280\r\nheight=720\nr_frame_rate=30000/1001";
        let stream = Stream::parse(text).unwrap();
        assert_eq!(
            (&*stream.codec, stream.width, stream.height),
            ("h264", 1280, 720)
        );
        assert!((stream.fps - 29.97).abs() < 0.01);
        let stream = Stream::parse("width=2\nheight=4\nr_frame_rate=0/0").unwrap();
        assert_eq!(stream.fps, 0.0);
        assert_eq!(Stream::parse("codec_name=h264"), None);
    }

    #[test]
    fn formats_durations_and_speeds() {
        assert_eq!(human_duration(45), "45s");
        assert_eq!(human_duration(65), "1m05s");
        assert_eq!(human_duration(3615), "1h00m15s");
        assert_eq!(speed(150 * 1024 * 1024, 1.5), "100.0 MB/s");
        assert_eq!(speed(0, 1.5), "0.0 MB/s");
    }

    #[test]
    fn maps_presets_and_quality_to_gpu_encoders() {
        assert_eq!(nvenc_preset("slow"), "p6");
        assert_eq!(nvenc_preset("veryfast"), "p3");
        assert_eq!(nvenc_preset("veryslow"), "p7");
        assert_eq!(amf_quality("slow"), "quality");
        assert_eq!(amf_quality("medium"), "balanced");
        assert_eq!(amf_quality("ultrafast"), "speed");
        assert_eq!(vt_quality(18), 82);
        assert_eq!(vt_quality(0), 100);
        // The progress log must name the exact mode an encoder runs at so
        // the quality/speed heuristics stay visible.
        assert_eq!(
            Gpu::Amf.mode_label(18, "faster"),
            "AMF quality mode speed, CQP qp 18"
        );
        assert_eq!(
            Gpu::Nvenc.mode_label(18, "slow"),
            "NVENC preset p6, VBR cq 18"
        );
        assert_eq!(
            Gpu::Qsv.mode_label(22, "fast"),
            "QSV preset fast, global quality 22"
        );
        assert_eq!(Gpu::Vaapi.mode_label(18, "anything"), "VAAPI CQP qp 18");
    }

    #[test]
    fn gpu_backends_have_expected_encoders() {
        assert_eq!(Gpu::Nvenc.encoder_name(), "h264_nvenc");
        assert_eq!(Gpu::Vaapi.encoder_name(), "h264_vaapi");
    }

    #[cfg(unix)]
    #[test]
    fn a_cancelled_job_does_not_wait_for_ffmpeg() {
        use super::{Command, Instant, Process, io};
        let start = |name: &str, argument: &str| Process {
            child: Command::new(name).arg(argument).spawn().unwrap(),
            waited: false,
            tail: None,
        };
        assert!(start("sleep", "0.05").wait(|| Ok(())).unwrap().success());
        let started = Instant::now();
        let mut process = start("sleep", "60");
        let stopped = process.wait(|| Err(io::Error::other("cancelled")));
        assert_eq!(stopped.unwrap_err().to_string(), "cancelled");
        drop(process);
        assert!(started.elapsed().as_secs() < 30);
    }

    #[test]
    fn trial_failures_show_the_meaningful_error_line() {
        for stderr in ["", "  \n"] {
            assert_eq!(trial_failure(stderr, "exit status 1"), "exit status 1");
        }
        assert_eq!(
            trial_failure(
                "Warning: x\nError: amf init failed: AMF_NO_DLL\n",
                "exit status 1"
            ),
            "Warning: x; Error: amf init failed: AMF_NO_DLL"
        );
        assert_eq!(
            trial_failure(
                "[h264_amf @ 0x1] AMF_NO_DLL\n\
                 [out#0/null @ 0x2] Nothing was written into output file, because at least one of its streams received no packets.\n",
                "exit status 1"
            ),
            "[h264_amf @ 0x1] AMF_NO_DLL"
        );
        assert_eq!(
            trial_failure(
                "[out#0/null @ 0x2] Nothing was written into output file, because at least one of its streams received no packets.\n",
                "exit status 1"
            ),
            "exit status 1"
        );
    }
}
