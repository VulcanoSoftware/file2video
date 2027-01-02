//! What people see about an upload while it runs, for the window.
//!
//! The thread that uploads tells what it does, and another thread turns that
//! into numbers a few times per second. That goes on while the upload itself
//! waits for the internet.

use super::upload::Feed;
use crate::details::{self, Group};
use crate::sites::Site;
use crate::video::{human_duration, size_text};
use crate::worker::{self, Sent};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often the window gets new numbers.
const STEP: Duration = Duration::from_millis(250);
/// The time of which the speed is shown.
const RECENT: Duration = Duration::from_secs(5);

/// What the upload is busy with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Doing {
    #[default]
    Asking,
    /// The user is making a channel.
    Channel,
    /// The next piece is not there yet.
    Waiting,
    Sending,
    /// A piece is sent, and YouTube did not answer yet.
    Answer,
    /// Something went wrong, so it will try again.
    Trouble,
    /// Nothing to do for now, or not any more.
    Ready,
}

#[derive(Default)]
struct Numbers {
    doing: Doing,
    /// The video, its number, and how much of it YouTube has.
    feed: Option<Arc<Feed>>,
    number: u32,
    at: u64,
    /// The size of all pieces but the last.
    piece: u64,
    /// The bytes that went over the internet, those that YouTube has, and those
    /// of the piece that is on its way.
    traffic: u64,
    confirmed: u64,
    coming: u64,
    /// How often something went wrong, and what was last.
    problems: u32,
    problem: String,
    /// Since when YouTube has a whole piece, and how long its last answer took.
    asked: Option<Instant>,
    answer: Option<Duration>,
    /// Until when the time is counted; nothing before the thread that reports
    /// runs.
    counted: Option<Instant>,
    /// Without pauses: how long this runs, sends, and waits for the video.
    clock: Duration,
    sending: Duration,
    waiting: Duration,
    /// How long it was sending when this video began.
    earlier: Duration,
    /// The traffic at some moments in the last few seconds.
    recent: VecDeque<(Duration, u64)>,
    privacy: &'static str,
}

impl Numbers {
    /// Counts the time until now for what it was busy with.
    fn count(&mut self) {
        let Some(before) = self.counted else { return };
        let now = Instant::now();
        self.counted = Some(now);
        if !worker::paused() {
            self.spend(now - before);
        }
    }

    /// Something else starts. A piece can take less time than there is between
    /// two reports.
    fn turn_to(&mut self, doing: Doing) {
        self.count();
        self.doing = doing;
    }

    fn spend(&mut self, time: Duration) {
        self.clock += time;
        match self.doing {
            Doing::Sending | Doing::Answer | Doing::Trouble => self.sending += time,
            Doing::Waiting => self.waiting += time,
            Doing::Asking | Doing::Channel | Doing::Ready => {}
        }
    }

    /// Remembers the traffic, for the speed of this moment.
    fn mark(&mut self) {
        self.recent.push_back((self.clock, self.traffic));
        while self.recent.len() > 2 && self.clock - self.recent[0].0 > RECENT {
            self.recent.pop_front();
        }
    }

    /// What went over the internet for nothing.
    fn again(&self) -> u64 {
        self.traffic.saturating_sub(self.confirmed + self.coming)
    }

    fn connection(&self) -> String {
        let again = match self.again() {
            0 => String::new(),
            again => format!(", {} sent again", size_text(again)),
        };
        match self.problems {
            0 => format!("no problems{again}"),
            1 => format!("1 problem{again}; that was: {}", self.problem),
            many => format!("{many} problems{again}; the last: {}", self.problem),
        }
    }

    fn average(&self) -> String {
        details::rate(self.confirmed + self.coming, self.sending.as_secs_f64())
    }

    /// `made` is how large the video is now, and `size` how large it will be if
    /// that is clear. With `whole` it is ready, or only still being checked.
    fn rows(&self, made: u64, size: Option<u64>, whole: bool) -> Vec<(&'static str, String)> {
        let sent = self.at + self.coming;
        // YouTube can also take a part of a piece.
        let pieces = match self.piece {
            0 => 0,
            piece if whole && self.at >= made => made.div_ceil(piece),
            piece => self.at / piece,
        };
        let mut rows = vec![(
            "Busy with",
            match self.doing {
                Doing::Asking => "asking YouTube for a place for the video".to_owned(),
                Doing::Channel => "waiting until you made a channel".to_owned(),
                Doing::Waiting if whole => {
                    "waiting for the check of the video, before the last piece goes".to_owned()
                }
                Doing::Waiting => "waiting for the next piece of the video".to_owned(),
                Doing::Sending => format!("sending piece {}", pieces + 1),
                Doing::Answer => format!("waiting for the answer to piece {}", pieces + 1),
                Doing::Trouble => "trying again after a problem".to_owned(),
                Doing::Ready => "ready".to_owned(),
            },
        )];
        if let Some(feed) = &self.feed {
            let name = feed.path.file_name().unwrap_or_default().to_string_lossy();
            rows.push((
                "Video",
                match self.number {
                    0 | 1 => name.into_owned(),
                    number => format!("{name} (number {number} of this job)"),
                },
            ));
        }
        if made > 0 {
            let percent = |size: u64| 100.0 * sent as f64 / size.max(1) as f64;
            rows.push((
                "Sent",
                match size {
                    Some(size) if whole => format!(
                        "{} of {} ({:.1}%)",
                        size_text(sent),
                        size_text(size),
                        percent(size)
                    ),
                    Some(size) => format!(
                        "{} of about {} ({:.1}%)",
                        size_text(sent),
                        size_text(size),
                        percent(size)
                    ),
                    None => size_text(sent),
                },
            ));
            rows.push(("YouTube has", details::exact_size(self.at)));
            rows.push((
                "Still to send",
                match made.saturating_sub(sent) {
                    left if whole => size_text(left),
                    left => format!("{} of what is made so far", size_text(left)),
                },
            ));
        }
        if self.piece > 0 {
            let all = size.map(|size| size.div_ceil(self.piece));
            let all = all.map_or(String::new(), |all| {
                format!(" of {}{all}", if whole { "" } else { "about " })
            });
            let size = size_text(self.piece);
            rows.push(("Pieces", format!("{pieces}{all}, up to {size} each")));
        }
        if let Some(((from, before), (to, now))) = self.recent.front().zip(self.recent.back())
            && *to > *from
        {
            let speed = details::rate(now - before, (*to - *from).as_secs_f64());
            rows.push(("Speed now", speed));
        }
        if self.traffic > 0 {
            rows.push(("Average speed", format!("{} while sending", self.average())));
        }
        if let Some(size) = size
            && sent > 0
            && size > sent
        {
            let time = self.sending - self.earlier;
            let left = (size - sent) as f64 / sent as f64 * time.as_secs_f64();
            let left = human_duration(left.ceil() as u64);
            rows.push(("Time left", format!("about {left} at this speed")));
        }
        rows.push((
            "Time",
            format!(
                "{} sending, {} waiting for the video",
                human_duration(self.sending.as_secs()),
                human_duration(self.waiting.as_secs())
            ),
        ));
        if let Some(answer) = self.answer {
            let text = format!("{:.2} s after the last piece", answer.as_secs_f64());
            rows.push(("Answer", text));
        }
        rows.push(("Connection", self.connection()));
        rows.push(("Who can see it", self.privacy.to_owned()));
        rows
    }
}

/// The numbers of all uploads of a job.
#[derive(Default)]
pub struct Meter(Mutex<Numbers>);

impl Meter {
    fn numbers(&self) -> MutexGuard<'_, Numbers> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn doing(&self, doing: Doing) {
        self.numbers().turn_to(doing);
    }

    /// Another video is next.
    pub fn video(&self, feed: &Arc<Feed>, privacy: &'static str) {
        let mut numbers = self.numbers();
        numbers.feed = Some(feed.clone());
        numbers.privacy = privacy;
        numbers.number += 1;
        (numbers.at, numbers.coming) = (0, 0);
        numbers.turn_to(Doing::Asking);
        numbers.earlier = numbers.sending;
    }

    /// What YouTube made of the choice who can see the video.
    pub fn visible_for(&self, privacy: &'static str) {
        self.numbers().privacy = privacy;
    }

    /// The video starts again: what YouTube has is worth nothing.
    pub fn restart(&self) {
        let mut numbers = self.numbers();
        numbers.count();
        numbers.confirmed -= numbers.at;
        (numbers.at, numbers.coming) = (0, 0);
        numbers.earlier = numbers.sending;
    }

    /// A piece goes on its way, maybe not for the first time.
    pub fn piece(&self, size: u64) {
        let mut numbers = self.numbers();
        numbers.piece = numbers.piece.max(size);
        numbers.coming = 0;
        numbers.asked = None;
        numbers.turn_to(Doing::Sending);
    }

    /// This much of the piece left. With `whole` that was all of it.
    pub fn left(&self, bytes: u64, whole: bool) {
        let mut numbers = self.numbers();
        numbers.traffic += bytes;
        numbers.coming += bytes;
        if whole && numbers.doing == Doing::Sending {
            numbers.asked = Some(Instant::now());
            numbers.turn_to(Doing::Answer);
        }
    }

    /// YouTube has this much of the video now.
    pub fn has(&self, at: u64) {
        let mut numbers = self.numbers();
        numbers.answer = numbers.asked.take().map(|asked| asked.elapsed());
        numbers.confirmed += at.saturating_sub(numbers.at);
        numbers.at = at;
        numbers.coming = 0;
    }

    pub fn trouble(&self, problem: String) {
        let mut numbers = self.numbers();
        numbers.problems += 1;
        numbers.problem = problem;
        numbers.coming = 0;
        // Somebody who makes a channel still does that.
        if numbers.doing != Doing::Channel {
            numbers.turn_to(Doing::Trouble);
        }
    }

    fn report(&self) {
        let numbers = self.numbers();
        // Everything may be on YouTube already.
        let Some(feed) = &numbers.feed else { return };
        let (made, whole) = feed.size().unwrap_or((numbers.at, false));
        let size = match whole {
            true => Some(made),
            false => details::expected(),
        };
        let sent = Sent {
            traffic: numbers.traffic,
            sent: numbers.at + numbers.coming,
            size: size.unwrap_or(0),
        };
        let rows = numbers.rows(made, size, whole);
        // The upload does not wait for a window that is slow to read this.
        drop(numbers);
        worker::tube(Site::YouTube, &sent, &rows);
    }

    /// Tells how it went, when everything is on YouTube.
    pub fn finish(&self) {
        let numbers = self.numbers();
        // An earlier job did it all.
        if numbers.confirmed == 0 {
            return;
        }
        let fact = |name: &str, value: &str| details::fact(Group::YouTube, name, value);
        fact("Uploaded", &details::exact_size(numbers.confirmed));
        fact("Average speed", &numbers.average());
        let time = |time: Duration| human_duration(time.as_secs());
        let (sending, waiting) = (time(numbers.sending), time(numbers.waiting));
        fact(
            "Time",
            &format!("{sending} sending, {waiting} waiting for the video"),
        );
        fact("Connection", &numbers.connection());
        fact("Who can see it", numbers.privacy);
    }
}

/// Keeps the window up to date until it is dropped.
pub struct Reporter {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Reporter {
    pub fn start(meter: Arc<Meter>) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("upload numbers".into())
            .spawn(move || {
                meter.numbers().counted = Some(Instant::now());
                loop {
                    let over = stopped.load(Ordering::Relaxed);
                    let mut numbers = meter.numbers();
                    numbers.count();
                    numbers.mark();
                    drop(numbers);
                    if worker::active() {
                        meter.report();
                    }
                    if over {
                        break;
                    }
                    std::thread::park_timeout(STEP);
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Reporter {
    /// The last numbers still go to the window.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(meter: &Meter, name: &str, made: u64, size: Option<u64>, whole: bool) -> String {
        let rows = meter.numbers().rows(made, size, whole);
        let row = rows.into_iter().find(|(own, _)| *own == name);
        row.unwrap_or_else(|| panic!("no {name}")).1
    }

    #[test]
    fn pieces_and_problems_are_counted() {
        const MB: u64 = 1 << 20;
        let meter = Meter::default();
        let second = |doing| {
            meter.doing(doing);
            meter.numbers().spend(Duration::from_secs(1));
        };
        second(Doing::Waiting);
        meter.piece(16 * MB);
        meter.left(8 * MB, false);
        second(Doing::Sending);
        assert_eq!(
            row(&meter, "Sent", 40 * MB, Some(80 * MB), false),
            "8.0 MB of about 80.0 MB (10.0%)"
        );
        assert_eq!(row(&meter, "Busy with", 1, None, false), "sending piece 1");
        assert_eq!(row(&meter, "Connection", 1, None, false), "no problems");
        // The connection breaks, and the piece goes again.
        meter.trouble("it broke".to_owned());
        assert_eq!(
            row(&meter, "Connection", 1, None, false),
            "1 problem, 8.0 MB sent again; that was: it broke"
        );
        meter.piece(16 * MB);
        meter.left(16 * MB, true);
        assert_eq!(meter.numbers().doing, Doing::Answer);
        meter.has(16 * MB);
        second(Doing::Sending);
        let numbers = meter.numbers();
        assert_eq!(numbers.again(), 8 * MB);
        assert_eq!(numbers.traffic, 24 * MB);
        drop(numbers);
        assert_eq!(
            row(&meter, "Pieces", 1, Some(33 * MB), true),
            "1 of 3, up to 16.0 MB each"
        );
        assert_eq!(
            row(&meter, "Average speed", 1, None, false),
            "8.0 MB/s (67.1 Mbit/s) while sending"
        );
        assert_eq!(
            row(&meter, "Time left", 1, Some(24 * MB), true),
            "about 1s at this speed"
        );
        assert_eq!(
            row(&meter, "Time", 1, None, false),
            "2s sending, 1s waiting for the video"
        );
        meter.doing(Doing::Waiting);
        assert!(row(&meter, "Busy with", 1, None, true).contains("check"));
        // YouTube lost it: all of it went for nothing.
        meter.restart();
        assert_eq!(meter.numbers().again(), 24 * MB);
        assert_eq!(meter.numbers().confirmed, 0);
        // The time of before says nothing about what is left.
        meter.left(8 * MB, false);
        second(Doing::Sending);
        assert_eq!(
            row(&meter, "Time left", 1, Some(24 * MB), true),
            "about 2s at this speed"
        );
    }

    #[test]
    fn the_time_between_two_reports_counts() {
        let meter = Meter::default();
        meter.numbers().counted = Some(Instant::now());
        let wait = Duration::from_millis(20);
        meter.piece(5);
        std::thread::sleep(wait);
        meter.left(5, true);
        meter.has(5);
        meter.doing(Doing::Waiting);
        std::thread::sleep(wait);
        meter.doing(Doing::Ready);
        let numbers = meter.numbers();
        assert!(numbers.sending >= wait && numbers.waiting >= wait);
        assert!(numbers.clock >= numbers.sending + numbers.waiting);
    }

    #[test]
    fn a_piece_that_comes_in_parts_is_one_piece() {
        const MB: u64 = 1 << 20;
        let meter = Meter::default();
        for (from, at, count) in [(0, 8, 0), (8, 24, 1), (24, 32, 2)] {
            meter.piece(MB * 16.min(32 - from));
            meter.has(at * MB);
            assert_eq!(
                row(&meter, "Pieces", 32 * MB, Some(32 * MB), true),
                format!("{count} of 2, up to 16.0 MB each")
            );
        }
        // The last piece can be shorter.
        meter.has(33 * MB);
        let pieces = row(&meter, "Pieces", 33 * MB, Some(33 * MB), true);
        assert_eq!(pieces, "3 of 3, up to 16.0 MB each");
    }
}
