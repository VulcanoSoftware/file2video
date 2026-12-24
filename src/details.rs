//! What people see about a running and a finished job: the speed, the
//! hardware and driver it runs on, and the properties of the video.

use crate::video::{Gpu, Stream, size_text};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

struct Run {
    started: Instant,
    /// Size of the file itself, without error correction and padding.
    bytes: Option<u64>,
    frames: u64,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);

fn run() -> MutexGuard<'static, Option<Run>> {
    RUN.lock().unwrap_or_else(|error| error.into_inner())
}

/// Starts the clock. A decoder learns the size of the file later.
pub fn begin(bytes: Option<u64>) {
    *run() = Some(Run {
        started: Instant::now(),
        bytes,
        frames: 0,
    });
}

pub fn set_bytes(bytes: u64) {
    if let Some(run) = &mut *run() {
        run.bytes = Some(bytes);
    }
}

/// Leaves out the time that somebody spent typing a password.
pub fn pause(waited: Duration) {
    if let Some(run) = &mut *run() {
        run.started += waited;
    }
}

/// How far a job is.
pub struct Status {
    pub seconds: f64,
    pub bytes: u64,
}

/// Records that `frame` of `frames` is ready. `coded` is what the frames so
/// far can hold, for as long as the size of the file is unknown.
pub fn advance(frame: u64, frames: u64, coded: u64) -> Status {
    let mut run = run();
    let Some(run) = &mut *run else {
        return Status {
            seconds: 0.0,
            bytes: coded,
        };
    };
    run.frames = frame;
    let part = (frame as f64 / frames.max(1) as f64).min(1.0);
    Status {
        seconds: run.started.elapsed().as_secs_f64(),
        bytes: run
            .bytes
            .map_or(coded, |bytes| (bytes as f64 * part) as u64),
    }
}

/// Adds up the time that one step of a job takes.
#[derive(Default)]
pub struct Watch(Duration);

impl Watch {
    pub fn time<T>(&mut self, work: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let result = work();
        self.0 += started.elapsed();
        result
    }

    pub fn seconds(&self) -> f64 {
        self.0.as_secs_f64()
    }
}

/// Shows one property of the job, but not of trial encodes.
pub fn show(name: &str, value: &str) {
    if crate::worker::measuring() {
        crate::log::note(format_args!("{name}: {value}"));
    } else if crate::worker::active() {
        crate::log::note(format_args!("{name}: {value}"));
        crate::worker::send("detail", &[&name, &value]);
    } else {
        eprintln!("{name}: {value}");
    }
}

/// Megabytes and megabits per second.
pub fn rate(bytes: u64, seconds: f64) -> String {
    let megabits = bytes as f64 * 8.0 / 1e6 / seconds.max(1e-3);
    format!(
        "{} ({megabits:.1} Mbit/s)",
        crate::video::speed(bytes, seconds.max(1e-3))
    )
}

pub fn frame_rate(frames: u64, seconds: f64) -> String {
    let rate = frames as f64 / seconds.max(1e-3);
    if rate < 10.0 {
        format!("{rate:.1} fps")
    } else {
        format!("{rate:.0} fps")
    }
}

pub fn runs_on_cpu() {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let name = crate::diag::cpu_name().unwrap_or_else(|| "unknown model".to_owned());
    show(
        "Runs on",
        &format!("CPU, {name}, {threads} threads (needs no GPU driver)"),
    );
}

pub fn runs_on_gpu(gpu: Gpu) {
    let card = crate::driver::card_for(gpu);
    let name = card.as_ref().map(|card| card.name.clone()).or_else(|| {
        let names = crate::diag::gpu_names();
        names.into_iter().next()
    });
    show(
        "Runs on",
        &format!("GPU, {}", name.as_deref().unwrap_or("unknown model")),
    );
    let driver = if cfg!(target_os = "macos") {
        Some("part of macOS".to_owned())
    } else {
        card.and_then(|card| card.driver_text())
    };
    show("Driver", driver.as_deref().unwrap_or("unknown version"));
}

/// The average speed of the finished job; `fps` is the speed of the video.
pub fn finish(fps: f64) {
    let Some(run) = run().take() else { return };
    let seconds = run.started.elapsed().as_secs_f64();
    let mut text = format!(
        "{}, {}",
        rate(run.bytes.unwrap_or(0), seconds),
        frame_rate(run.frames, seconds)
    );
    if fps > 0.0 {
        let factor = run.frames as f64 / fps / seconds.max(1e-3);
        text.push_str(&format!(", {factor:.1}x real time"));
    }
    show("Average speed", &text);
}

fn round(fps: f64) -> f64 {
    (fps * 100.0).round() / 100.0
}

/// Describes the finished video.
pub fn video(video: &Stream, frames: u64, bytes: u64) {
    let seconds = frames as f64 / video.fps.max(1e-3);
    show(
        "Video",
        &format!(
            "{}x{}, {} fps, {frames} frames, {seconds:.1} s, {:.1} Mbit/s",
            video.width,
            video.height,
            round(video.fps),
            bytes as f64 * 8.0 / 1e6 / seconds.max(1e-3)
        ),
    );
}

/// Describes the video that is being restored.
pub fn source(video: &Stream, bytes: u64, alone: bool) {
    if alone {
        show("Decoder", "none needed, the pixels are the bytes");
    } else {
        show("Decoder", &format!("FFmpeg, {} in software", video.codec));
    }
    show(
        "Video",
        &format!(
            "{}x{}, {} fps, {}",
            video.width,
            video.height,
            round(video.fps),
            size_text(bytes)
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_have_both_units() {
        assert_eq!(rate(10 * 1024 * 1024, 2.0), "5.0 MB/s (41.9 Mbit/s)");
        assert_eq!(frame_rate(30, 4.0), "7.5 fps");
        assert_eq!(frame_rate(900, 3.0), "300 fps");
        // A job that takes no time at all must not show "inf".
        assert!(!rate(5, 0.0).contains("inf"));
    }
}
