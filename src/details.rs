//! What people see about a running and a finished job: the speed, the
//! hardware and driver it runs on, and the properties of the video.

use crate::space::{self, Processor};
use crate::video::{Gpu, Stream, human_duration, size_text};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What a detail is about. The window has a card for every group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Group {
    Result,
    YouTube,
    Restored,
    Output,
    Input,
    Background,
    Source,
    Contents,
    Protection,
    Repairs,
    Computer,
}

impl Group {
    /// In the order in which the window shows them.
    pub const ALL: [Self; 11] = [
        Self::Result,
        Self::YouTube,
        Self::Restored,
        Self::Output,
        Self::Input,
        Self::Background,
        Self::Source,
        Self::Contents,
        Self::Protection,
        Self::Repairs,
        Self::Computer,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Result => "Result",
            Self::YouTube => "YouTube",
            Self::Restored => "Restored file",
            Self::Output => "New video",
            Self::Input => "Your file",
            Self::Background => "Background video",
            Self::Source => "Video to restore",
            Self::Contents => "Inside the video",
            Self::Protection => "Protection",
            Self::Repairs => "Damage and repairs",
            Self::Computer => "Computer",
        }
    }
}

struct Run {
    started: Instant,
    /// Size of the file itself, without error correction and padding.
    bytes: Option<u64>,
    frames: u64,
    /// Which part of all frames that is.
    part: f64,
    /// The video that is being written.
    output: Option<PathBuf>,
    /// Frames that were ready at some moments in the last few seconds.
    recent: VecDeque<(Instant, u64)>,
}

impl Run {
    /// Forgets the frames, but not when the job began.
    fn restart(&mut self) {
        self.frames = 0;
        self.part = 0.0;
        self.recent.clear();
    }

    /// Seconds and frames of the last few seconds.
    fn recent(&self) -> Option<(f64, u64)> {
        let ((from, first), (to, last)) = (self.recent.front()?, self.recent.back()?);
        let seconds = to.duration_since(*from).as_secs_f64();
        (seconds >= 0.5).then_some((seconds, last - first))
    }
}

/// What Reed-Solomon had to do while restoring.
struct Repairs {
    /// Codewords, and those that had wrong bytes.
    checked: u64,
    damaged: u64,
    /// Wrong bytes in all codewords together, and in the worst one.
    wrong: u64,
    worst: usize,
    /// Wrong bytes that a codeword can have.
    most: usize,
    /// Codewords that were repaired by reading them another way.
    again: u64,
    /// Codewords that could not be repaired.
    lost: u64,
    /// The damage before the first error correction of an online video.
    bits: Option<String>,
}

const NO_REPAIRS: Repairs = Repairs {
    checked: 0,
    damaged: 0,
    wrong: 0,
    worst: 0,
    most: 0,
    again: 0,
    lost: 0,
    bits: None,
};

static REPAIRS: Mutex<Repairs> = Mutex::new(NO_REPAIRS);

fn repairs() -> MutexGuard<'static, Repairs> {
    REPAIRS.lock().unwrap_or_else(|error| error.into_inner())
}

/// Counts checked codewords. `wrong` has the wrong bytes of every damaged one,
/// and `most` is what one codeword can have.
pub fn checked(words: usize, wrong: &[usize], again: usize, most: usize) {
    let mut repairs = repairs();
    repairs.checked += words as u64;
    repairs.damaged += (wrong.len() + again) as u64;
    repairs.wrong += wrong.iter().sum::<usize>() as u64;
    repairs.worst = wrong.iter().copied().fold(repairs.worst, usize::max);
    repairs.again += again as u64;
    repairs.most = most;
}

/// Counts a codeword that could not be repaired.
pub fn lost() {
    repairs().lost += 1;
}

/// Tells how much of an online video is damaged so far.
pub fn damage(text: String) {
    repairs().bits = Some(text);
}

impl Repairs {
    fn text(&self) -> String {
        if self.damaged == 0 && self.lost == 0 {
            return format!("no errors in {} blocks", count(self.checked));
        }
        let mut text = format!(
            "{} wrong bytes in {} of {} blocks repaired",
            count(self.wrong),
            count(self.damaged),
            count(self.checked)
        );
        if self.again > 0 {
            text.push_str(&format!(", {} by reading again", count(self.again)));
        }
        if self.lost > 0 {
            text.push_str(", then one was damaged too much");
        }
        text
    }
}

/// Shows how damaged the video was, also when it could not be restored.
pub fn repaired() {
    let repairs = repairs();
    if let Some(bits) = &repairs.bits {
        fact(Group::Repairs, "Damage", bits);
    }
    if repairs.checked == 0 {
        return;
    }
    fact(Group::Repairs, "Repairs", &repairs.text());
    if repairs.damaged > 0 {
        fact(
            Group::Repairs,
            "Worst block",
            &format!(
                "{} wrong bytes, up to {} can be repaired",
                repairs.worst, repairs.most
            ),
        );
    }
}

/// The frame rate of the video of this job; zero when it is unknown.
static FPS: Mutex<f64> = Mutex::new(0.0);

pub fn plays(fps: f64) {
    *FPS.lock().unwrap_or_else(|error| error.into_inner()) = fps;
}

fn fps() -> f64 {
    *FPS.lock().unwrap_or_else(|error| error.into_inner())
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
        part: 0.0,
        output: None,
        recent: VecDeque::new(),
    });
    *repairs() = NO_REPAIRS;
}

/// The same job starts again from the first frame. The time goes on.
pub fn again() {
    if let Some(run) = &mut *run() {
        run.restart();
    }
    *repairs() = NO_REPAIRS;
}

/// The file whose size shows how large the video is so far.
pub fn writes(path: &Path) {
    if let Some(run) = &mut *run() {
        run.output = Some(path.to_owned());
    }
}

pub fn set_bytes(bytes: u64) {
    if let Some(run) = &mut *run() {
        run.bytes = Some(bytes);
    }
}

/// Leaves out the time that somebody spent typing a password, or during which
/// the job stood still.
pub fn pause(since: Instant) {
    if let Some(run) = &mut *run() {
        // The run may have begun during the pause.
        run.started += since.max(run.started).elapsed();
        run.recent.clear();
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
    let now = Instant::now();
    let last = run.recent.back().map(|(time, _)| *time);
    if last.is_none_or(|last| now - last >= Duration::from_millis(200)) {
        run.recent.push_back((now, frame));
        while run.recent.len() > 2 && now - run.recent[0].0 > Duration::from_secs(5) {
            run.recent.pop_front();
        }
    }
    let part = (frame as f64 / frames.max(1) as f64).min(1.0);
    run.part = part;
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

/// The end of the names of numbers that only say something about this moment.
pub const NOW: &str = " now";

/// How busy the computer is, and the memory that it still has.
fn computer() -> Option<String> {
    struct Last {
        at: Instant,
        processor: Option<Processor>,
        text: Option<String>,
    }
    static LAST: Mutex<Option<Last>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|error| error.into_inner());
    // A shorter time says little.
    if let Some(last) = &*last
        && last.at.elapsed() < Duration::from_secs(1)
    {
        return last.text.clone();
    }
    let processor = Processor::now();
    let before = last.as_ref().and_then(|last| last.processor);
    let busy = processor
        .zip(before)
        .and_then(|(now, before)| now.since(before))
        .map(|part| format!("{:.0}% of the processor in use", 100.0 * part));
    let memory = space::memory().map(|free| format!("{} memory free", size_text(free)));
    let parts: Vec<String> = busy.into_iter().chain(memory).collect();
    let text = (!parts.is_empty()).then(|| parts.join(", "));
    *last = Some(Last {
        at: Instant::now(),
        processor,
        text: text.clone(),
    });
    text
}

/// The numbers of a running job, as names and values.
pub fn live(frame: u64, frames: u64, status: &Status) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    let run = run();
    let Some(run) = &*run else { return rows };
    rows.push((
        "Data",
        match run.bytes {
            Some(bytes) => format!("{} of {}", size_text(status.bytes), size_text(bytes)),
            None => size_text(status.bytes),
        },
    ));
    rows.push(("Frames", format!("{} of {}", count(frame), count(frames))));
    let fps = fps();
    if fps > 0.0 {
        let time = |frames: u64| human_duration((frames as f64 / fps).round() as u64);
        rows.push((
            "Playing time",
            format!("{} of {}", time(frame), time(frames)),
        ));
    }
    if let Some((seconds, done)) = run.recent() {
        // The bytes come at the same rate as the frames.
        let bytes = status.bytes as f64 / frame.max(1) as f64 * done as f64;
        rows.push(("Speed now", speeds(bytes as u64, done, seconds, fps)));
    }
    rows.push((
        "Average speed",
        speeds(status.bytes, frame, status.seconds, fps),
    ));
    rows.push(("Busy for", human_duration(status.seconds as u64)));
    let each = |bytes: u64| size_text(bytes / frame.max(1));
    let mut frame_size = format!("{} of data", each(status.bytes));
    if let Some(written) = run.written() {
        rows.push((
            "Video so far",
            match run.expected(written) {
                Some(whole) => format!(
                    "{}, about {} when ready",
                    size_text(written),
                    size_text(whole)
                ),
                None => size_text(written),
            },
        ));
        if status.bytes > 0 {
            let times = written as f64 / status.bytes as f64;
            rows.push(("Compared", format!("{times:.2}x the size of the data")));
        }
        if fps > 0.0 && frame > 0 {
            rows.push(("Bit rate", bit_rate(written, frame as f64 / fps)));
        }
        frame_size.push_str(&format!(", {} of video", each(written)));
    }
    if frame > 0 {
        rows.push(("Every frame", frame_size));
    }
    if let Some(text) = computer() {
        rows.push(("Computer now", text));
    }
    if let Some(free) = run
        .output
        .as_deref()
        .and_then(Path::parent)
        .and_then(space::free)
    {
        rows.push(("Disk now", format!("{} free", size_text(free))));
    }
    let repairs = repairs();
    if let Some(bits) = &repairs.bits {
        rows.push(("Damage", bits.clone()));
    }
    if repairs.checked > 0 {
        rows.push(("Repairs", repairs.text()));
    }
    rows
}

/// How large the video will be that is being made, as soon as that is clear.
pub fn expected() -> Option<u64> {
    let run = run();
    let run = run.as_ref()?;
    run.expected(run.written()?)
}

/// The size of the video that is being written, for the terminal.
pub fn written() -> Option<u64> {
    run().as_ref()?.written()
}

impl Run {
    /// The size of the whole video, when this much is there.
    fn expected(&self, written: u64) -> Option<u64> {
        (self.part > 0.05).then(|| (written as f64 / self.part) as u64)
    }

    fn written(&self) -> Option<u64> {
        let length = std::fs::metadata(self.output.as_ref()?).ok()?.len();
        (length > 0).then_some(length)
    }
}

/// Tells what happens before the first frame.
pub fn step(text: &str) {
    crate::log::note(format_args!("{text}..."));
    if !crate::worker::measuring() {
        crate::worker::send("step", &[&text]);
    }
}

static TO_STDOUT: AtomicBool = AtomicBool::new(false);

/// The properties are what somebody asked for, so they go to the output.
pub fn to_stdout() {
    TO_STDOUT.store(true, Ordering::Relaxed);
}

/// Shows one property of the job, but not of trial encodes.
pub fn fact(group: Group, name: &str, value: &str) {
    static LAST: Mutex<Option<Group>> = Mutex::new(None);
    let title = group.title();
    if crate::worker::measuring() {
        crate::log::note(format_args!("{title}: {name}: {value}"));
    } else if crate::worker::active() {
        crate::log::note(format_args!("{title}: {name}: {value}"));
        crate::worker::send("detail", &[&title, &name, &value]);
    } else {
        let mut last = LAST.lock().unwrap_or_else(|error| error.into_inner());
        let title = (last.replace(group) != Some(group)).then_some(title);
        if TO_STDOUT.load(Ordering::Relaxed) {
            if let Some(title) = title {
                println!("{title}:");
            }
            println!("  {name}: {value}");
        } else {
            if let Some(title) = title {
                eprintln!("{title}:");
            }
            eprintln!("  {name}: {value}");
        }
    }
}

/// Shows on what the job runs.
pub fn show(name: &str, value: &str) {
    fact(Group::Computer, name, value);
}

/// Shows what only the window does not have yet.
pub fn window(group: Group, name: &str, value: &str) {
    if !crate::worker::measuring() {
        crate::worker::send("detail", &[&group.title(), &name, &value]);
    }
}

/// The name, place, size and age of a file.
pub fn file(group: Group, path: &Path) {
    let name = path.file_name().unwrap_or(path.as_os_str());
    fact(group, "Name", &name.to_string_lossy());
    if let Some(folder) = std::path::absolute(path)
        .ok()
        .as_deref()
        .and_then(Path::parent)
    {
        fact(group, "Folder", &folder.display().to_string());
    }
    let Ok(metadata) = std::fs::metadata(path) else {
        return;
    };
    fact(group, "Size", &exact_size(metadata.len()));
    let changed = metadata.modified().ok().filter(|_| group == Group::Input);
    if let Some(age) = changed.and_then(|time: SystemTime| time.duration_since(UNIX_EPOCH).ok()) {
        fact(group, "Last changed", &crate::log::utc(age.as_secs()));
    }
}

/// A size as people read it, and in bytes.
pub fn exact_size(bytes: u64) -> String {
    if bytes < 1024 {
        size_text(bytes)
    } else {
        format!("{} ({} bytes)", size_text(bytes), count(bytes))
    }
}

/// A number with a comma after every three digits.
pub fn count(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn speeds(bytes: u64, frames: u64, seconds: f64, fps: f64) -> String {
    let mut text = format!("{}, {}", rate(bytes, seconds), frame_rate(frames, seconds));
    if fps > 0.0 {
        let factor = frames as f64 / fps / seconds.max(1e-3);
        text.push_str(&format!(", {factor:.1}x real time"));
    }
    text
}

/// Megabytes and megabits per second.
pub fn rate(bytes: u64, seconds: f64) -> String {
    let seconds = seconds.max(1e-3);
    let megabits = bytes as f64 * 8.0 / 1e6 / seconds;
    let kilobytes = bytes as f64 / 1024.0 / seconds;
    if kilobytes < 1024.0 {
        return format!("{kilobytes:.1} KB/s ({megabits:.1} Mbit/s)");
    }
    format!(
        "{} ({megabits:.1} Mbit/s)",
        crate::video::speed(bytes, seconds)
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

/// The time and the average speed of the finished job.
pub fn finish(total: Duration) {
    let Some(run) = run().take() else { return };
    let seconds = run.started.elapsed().as_secs_f64();
    fact(
        Group::Result,
        "Time",
        &format!("{:.1} s", total.as_secs_f64()),
    );
    let text = speeds(run.bytes.unwrap_or(0), run.frames, seconds, fps());
    fact(Group::Result, "Average speed", &text);
}

fn round(fps: f64) -> f64 {
    (fps * 100.0).round() / 100.0
}

/// The properties that every video has.
pub fn video(group: Group, video: &Stream, bytes: u64) {
    fact(group, "Codec", &video.codec);
    fact(
        group,
        "Picture",
        &format!("{}x{}, {} fps", video.width, video.height, round(video.fps)),
    );
    let frames = video.frames.or_else(|| {
        let frames = video.seconds? * video.fps;
        (frames >= 1.0).then_some(frames.round() as u64)
    });
    let seconds = video.seconds.or_else(|| {
        let seconds = video.frames? as f64 / video.fps;
        seconds.is_finite().then_some(seconds)
    });
    if let Some(frames) = frames {
        fact(group, "Frames", &count(frames));
    }
    if let Some(seconds) = seconds {
        fact(group, "Length", &length(seconds));
        fact(group, "Bit rate", &bit_rate(bytes, seconds));
    }
}

pub fn bit_rate(bytes: u64, seconds: f64) -> String {
    format!("{:.1} Mbit/s", bytes as f64 * 8.0 / 1e6 / seconds.max(1e-3))
}

/// How long a video plays.
pub fn length(seconds: f64) -> String {
    if seconds < 60.0 {
        format!("{seconds:.1}s")
    } else {
        human_duration(seconds.round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_have_both_units() {
        assert_eq!(rate(10 * 1024 * 1024, 2.0), "5.0 MB/s (41.9 Mbit/s)");
        assert_eq!(rate(100 * 1024, 2.0), "50.0 KB/s (0.4 Mbit/s)");
        assert_eq!(frame_rate(30, 4.0), "7.5 fps");
        assert_eq!(frame_rate(900, 3.0), "300 fps");
        assert_eq!(
            speeds(10 << 20, 60, 2.0, 30.0),
            "5.0 MB/s (41.9 Mbit/s), 30 fps, 1.0x real time"
        );
        // A job that takes no time at all must not show "inf".
        assert!(!rate(5, 0.0).contains("inf"));
    }

    #[test]
    fn a_second_attempt_does_not_show_the_first() {
        let start = Instant::now();
        let mut run = Run {
            started: start,
            bytes: None,
            frames: 900,
            part: 0.5,
            output: None,
            recent: VecDeque::from([(start, 900)]),
        };
        run.restart();
        run.recent.push_back((start, 8));
        run.recent.push_back((start + Duration::from_secs(1), 38));
        assert_eq!(run.recent(), Some((1.0, 30)));
        assert_eq!(run.started, start);
        assert_eq!(run.expected(100), None);
        run.part = 0.25;
        assert_eq!(run.expected(100), Some(400));
    }

    #[test]
    fn a_pause_from_before_a_run_does_not_count() {
        let hour = Duration::from_secs(3600);
        let Some(before) = Instant::now().checked_sub(hour) else {
            return;
        };
        begin(None);
        pause(before);
        // Other tests may have replaced the run, but never one from the future.
        let started = run().as_ref().map(|run| run.started);
        assert!(started.is_none_or(|started| started <= Instant::now()));
    }

    #[test]
    fn numbers_are_easy_to_read() {
        for (number, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (1234567, "1,234,567"),
        ] {
            assert_eq!(count(number), text);
        }
        assert_eq!(exact_size(12), "12 bytes");
        assert_eq!(exact_size(1536), "1.5 KB (1,536 bytes)");
        assert_eq!(length(37.33), "37.3s");
        assert_eq!(length(3725.0), "1h02m05s");
    }

    #[test]
    fn repairs_are_described() {
        let mut repairs = NO_REPAIRS;
        repairs.checked = 1200;
        assert_eq!(repairs.text(), "no errors in 1,200 blocks");
        repairs.damaged = 3;
        repairs.wrong = 7;
        repairs.again = 1;
        assert_eq!(
            repairs.text(),
            "7 wrong bytes in 3 of 1,200 blocks repaired, 1 by reading again"
        );
        let mut repairs = NO_REPAIRS;
        repairs.checked = 9;
        repairs.lost = 1;
        assert_eq!(
            repairs.text(),
            "0 wrong bytes in 0 of 9 blocks repaired, then one was damaged too much"
        );
    }
}
