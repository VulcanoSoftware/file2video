//! Reads a long video in sections, several at the same time.
//!
//! One FFmpeg cannot keep a modern processor busy with a video in which most
//! frames only repeat the previous one, as in videos for websites. A video can
//! be read from every keyframe, so several of them each take a section. The
//! results come out in the order of the video.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A part of a video that starts with a keyframe, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    /// `None` for the start of the video, whatever time that has.
    pub start: Option<f64>,
    /// `None` until the end of the video.
    pub length: Option<f64>,
}

impl Section {
    /// How long a section should be. Starting FFmpeg takes time, and longer
    /// sections take more memory.
    pub const SECONDS: f64 = 15.0;
    /// With fewer keyframes than one per this many seconds, reading the video
    /// from start to end is better.
    const LONGEST: f64 = 45.0;

    /// Sections from the times of the keyframes, in order. `None` when these
    /// do not divide the video well.
    pub fn divide(mut keyframes: Vec<f64>, end: f64) -> Option<Vec<Self>> {
        keyframes.dedup();
        let ends = keyframes.iter().skip(1).copied().chain([end]);
        let lengths: Vec<f64> = keyframes.iter().zip(ends).map(|(a, b)| b - a).collect();
        // The last one may be anything: the end is not exact.
        let (_, whole) = lengths.split_last()?;
        if whole.is_empty()
            || !whole.iter().all(|&length| length > 0.0)
            // Also false for times that are not numbers.
            || !lengths.iter().all(|&length| length <= Self::LONGEST)
        {
            return None;
        }
        let last = keyframes.len() - 1;
        let sections = keyframes.iter().zip(&lengths).enumerate();
        Some(
            sections
                .map(|(at, (&start, &length))| Self {
                    start: (at > 0).then_some(start),
                    length: (at < last).then_some(length),
                })
                .collect(),
        )
    }
}

struct State<T> {
    /// The next section to start with, and the next one to hand out.
    next: usize,
    wanted: usize,
    done: BTreeMap<usize, io::Result<T>>,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
    signals: Signals,
}

/// How the work and the one who waits for it tell each other something.
#[derive(Default)]
pub struct Signals {
    stop: AtomicBool,
    steps: AtomicU64,
}

impl Signals {
    /// Whether nobody needs the work any more.
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Says that the work goes on.
    pub fn step(&self) {
        self.steps.fetch_add(1, Ordering::Relaxed);
    }
}

impl<T> Shared<T> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State<T>>) -> MutexGuard<'a, State<T>> {
        self.changed
            .wait(state)
            .unwrap_or_else(|error| error.into_inner())
    }
}

/// How often somebody who waits looks whether the work goes on.
const TICK: Duration = Duration::from_millis(100);

/// Does `count` pieces of work with several threads and gives the results in
/// order. Dropping it stops the work, and waits a moment for the threads.
pub struct Ordered<T> {
    shared: Arc<Shared<T>>,
    threads: Vec<JoinHandle<()>>,
    count: usize,
    /// How many times in a row nothing may happen before this gives up.
    patience: u32,
}

impl<T: Send + 'static> Ordered<T> {
    /// `work` gets the number of the piece, and something that says when to
    /// stop early.
    pub fn new(
        count: usize,
        jobs: usize,
        work: impl Fn(usize, &Signals) -> io::Result<T> + Send + Sync + 'static,
    ) -> Self {
        Self::with(count, jobs, work, |run| {
            std::thread::Builder::new().spawn(run)
        })
    }

    /// `start` starts a thread.
    fn with(
        count: usize,
        jobs: usize,
        work: impl Fn(usize, &Signals) -> io::Result<T> + Send + Sync + 'static,
        mut start: impl FnMut(Box<dyn FnOnce() + Send>) -> io::Result<JoinHandle<()>>,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                next: 0,
                wanted: 0,
                done: BTreeMap::new(),
            }),
            changed: Condvar::new(),
            signals: Signals::default(),
        });
        let work = Arc::new(work);
        // When the system refuses a thread, those that did start do the work.
        let threads = (0..jobs)
            .map_while(|_| {
                let (shared, work) = (Arc::clone(&shared), Arc::clone(&work));
                let run = move || {
                    loop {
                        let mut state = shared.state();
                        // Finished pieces that wait take memory too.
                        while !shared.signals.stopped()
                            && state.next < count
                            && state.next > state.wanted + jobs
                        {
                            state = shared.wait(state);
                        }
                        if shared.signals.stopped() || state.next >= count {
                            return;
                        }
                        let piece = state.next;
                        state.next += 1;
                        drop(state);
                        // The other side would wait forever for a piece that
                        // is missing.
                        let work = std::panic::AssertUnwindSafe(|| work(piece, &shared.signals));
                        let result = std::panic::catch_unwind(work)
                            .unwrap_or_else(|_| Err(io::Error::other("reading a section failed")));
                        shared.state().done.insert(piece, result);
                        shared.changed.notify_all();
                    }
                };
                start(Box::new(run)).ok()
            })
            .collect();
        Self {
            shared,
            threads,
            count,
            patience: (Duration::from_secs(30).as_millis() / TICK.as_millis()) as u32,
        }
    }
}

impl<T> Ordered<T> {
    /// Tells the work to stop, without waiting for it.
    pub fn stop(&self) {
        {
            // With the lock, so that nobody starts to wait right after this.
            let _state = self.shared.state();
            self.shared.signals.stop.store(true, Ordering::SeqCst);
        }
        self.shared.changed.notify_all();
    }
}

impl<T> Iterator for Ordered<T> {
    type Item = io::Result<T>;

    fn next(&mut self) -> Option<io::Result<T>> {
        let mut state = self.shared.state();
        if state.wanted == self.count {
            return None;
        }
        // Counting instead of a clock, because a computer may have slept.
        let (mut steps, mut quiet) = (0, 0);
        loop {
            let wanted = state.wanted;
            let result = if self.threads.is_empty() {
                Some(Err(io::Error::other("no thread could start")))
            } else {
                state.done.remove(&wanted)
            };
            if let Some(result) = result {
                state.wanted += 1;
                self.shared.changed.notify_all();
                return Some(result);
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, TICK)
                .unwrap_or_else(|error| error.into_inner())
                .0;
            drop(state);
            // Also waits here during a pause.
            if let Err(error) = crate::worker::check() {
                return Some(Err(error));
            }
            let now = self.shared.signals.steps.load(Ordering::Relaxed);
            quiet = if now == steps { quiet + 1 } else { 0 };
            steps = now;
            if quiet > self.patience {
                return Some(Err(io::Error::other("reading a section takes too long")));
            }
            state = self.shared.state();
        }
    }
}

impl<T> Drop for Ordered<T> {
    fn drop(&mut self) {
        /// Longer than the work needs to notice that it has to stop. What
        /// hangs may not keep a file waiting that is ready.
        const PATIENCE: Duration = Duration::from_secs(10);
        self.stop();
        let started = Instant::now();
        while !self.threads.iter().all(JoinHandle::is_finished) && started.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_video_is_divided_at_its_keyframes() {
        let section = |start, length| Section { start, length };
        let divide = |times: &[f64], end| Section::divide(times.to_vec(), end);
        assert_eq!(
            divide(&[0.5, 0.5, 14.0, 29.0], 40.0),
            Some(vec![
                section(None, Some(13.5)),
                section(Some(14.0), Some(15.0)),
                section(Some(29.0), None),
            ])
        );
        // One keyframe, far too few of them, or times that make no sense.
        assert_eq!(divide(&[], 40.0), None);
        assert_eq!(divide(&[0.0, 0.0], 40.0), None);
        assert_eq!(divide(&[0.0, 15.0], 90.0), None);
        assert_eq!(divide(&[0.0, 60.0, 75.0], 90.0), None);
        assert_eq!(divide(&[0.0, 30.0, 15.0], 45.0), None);
        assert_eq!(divide(&[0.0, f64::NAN, 15.0], 45.0), None);
    }

    #[test]
    fn pieces_come_in_order_and_do_not_pile_up() {
        let running = Arc::new(AtomicUsize::new(0));
        let started = Arc::clone(&running);
        let mut pieces = Ordered::new(40, 3, move |piece, _| {
            started.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(piece as u64 * 7 % 5));
            Ok(piece)
        });
        assert_eq!(pieces.next().unwrap().unwrap(), 0);
        std::thread::sleep(Duration::from_millis(100));
        assert!(running.load(Ordering::SeqCst) <= 5);
        let rest: Vec<usize> = pieces.by_ref().map(Result::unwrap).collect();
        assert_eq!(rest, (1..40).collect::<Vec<_>>());
        assert!(pieces.next().is_none());
    }

    #[test]
    fn refused_threads_are_not_needed() {
        for most in [0, 1, 2] {
            let mut started = 0;
            let mut pieces = Ordered::with(
                5,
                4,
                |piece, _| Ok(piece),
                |run| {
                    if started == most {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                    started += 1;
                    std::thread::Builder::new().spawn(run)
                },
            );
            if most == 0 {
                assert!(pieces.next().unwrap().is_err());
            } else {
                let pieces: Vec<_> = pieces.map(Result::unwrap).collect();
                assert_eq!(pieces, [0, 1, 2, 3, 4]);
            }
        }
    }

    #[test]
    fn nobody_waits_for_work_that_hangs() {
        // The second piece takes longer than the patience, but says that it
        // goes on. A busy computer can stand still for more than half a second.
        let mut pieces = Ordered::new(3, 1, |piece, signals| {
            for _ in 0..if piece == 1 { 300 } else { 0 } {
                std::thread::sleep(TICK / 10);
                signals.step();
            }
            while piece == 2 && !signals.stopped() {
                std::thread::sleep(TICK / 10);
            }
            Ok(piece)
        });
        pieces.patience = 20;
        assert_eq!(pieces.next().unwrap().unwrap(), 0);
        assert_eq!(pieces.next().unwrap().unwrap(), 1);
        assert!(pieces.next().unwrap().is_err());
    }

    #[test]
    fn errors_are_passed_on_and_the_work_can_stop() {
        let mut pieces = Ordered::new(100, 2, |piece, signals| match piece {
            0 => Err(io::Error::other("no")),
            1 => panic!("this is part of the test"),
            _ => {
                while !signals.stopped() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(())
            }
        });
        assert!(pieces.next().unwrap().is_err());
        assert!(pieces.next().unwrap().is_err());
        // This waits for the threads, so without `stop` it takes longer.
        let started = Instant::now();
        drop(pieces);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
