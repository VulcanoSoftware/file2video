//! Runs one encode or decode in a separate process and follows its progress.
//! See `worker.rs` for the other side.

use super::graph::Graph;
use crate::look::Match;
use crate::sites::Site;
use crate::worker;
use crate::worker::{Phase, Sent, unescape};
use clap::ValueEnum;
use eframe::egui;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// How long a cancelled worker may take to clean up before it is killed.
const PATIENCE: Duration = Duration::from_secs(15);

/// Something the worker may only do with permission.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub title: String,
    pub detail: String,
}

/// Which of several videos the job is busy with.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Counts from one.
    pub number: u32,
    pub count: u32,
    pub path: PathBuf,
}

/// How far the job is.
#[derive(Clone, Debug, PartialEq)]
struct Frames {
    done: u64,
    total: u64,
}

/// Names and values.
pub type Rows = Vec<(String, String)>;

/// What one part of a job did so far.
#[derive(Default)]
pub struct Work {
    /// Numbers that change all the time.
    pub rows: Rows,
    pub graph: Graph,
}

/// An upload, which can run next to the rest.
#[derive(Default)]
pub struct Tube {
    pub work: Work,
    /// How much of the video is sent, as soon as that is clear.
    pub fraction: Option<f32>,
}

#[derive(Debug, PartialEq)]
enum Event {
    Frames(Frames),
    Detail(Detail),
    /// The numbers of the running job.
    Live(Rows),
    /// How many bytes are ready.
    Bytes(u64),
    Step(String),
    Waiting(Wait),
    Measuring {
        step: u32,
        steps: u32,
    },
    Downloading {
        bytes: u64,
    },
    Ask(Question),
    Installing(bool),
    /// One of several videos of this job.
    Item(Item),
    Done(PathBuf),
    /// A video of an earlier job is ready, but not here any more.
    Moved,
    /// A video is on YouTube, with this link.
    Link(Site, PathBuf, String),
    /// A video is on a website, which gave no link.
    There(Site, PathBuf),
    /// From now on, this website may have this video.
    Maybe(Site, PathBuf),
    /// It certainly does not have it after all.
    Absent(Site, PathBuf),
    /// Something else starts.
    Phase(Phase),
    /// How far the upload is, with its numbers.
    Tube(Site, Sent, Rows),
    /// A page that somebody has to visit.
    Page(String),
    /// Where the files of a video are for now.
    Open(PathBuf),
    /// A file in a video, and its size.
    File(String, u64),
    /// The only file in a video.
    Single(String, u64),
    /// A place with the text that somebody looks for.
    Found(Match),
    Log(String),
    Closed,
}

/// Understands a line as it was read. Its last field can be empty, so only the
/// end of the line goes away.
fn understand(line: &[u8]) -> Event {
    parse(String::from_utf8_lossy(line).trim_end_matches(['\r', '\n']))
}

fn parse(line: &str) -> Event {
    fn rows<'a>(mut fields: impl Iterator<Item = &'a str>) -> Option<Rows> {
        let mut rows = Vec::new();
        while let Some(name) = fields.next() {
            rows.push((unescape(name), unescape(fields.next()?)));
        }
        Some(rows)
    }
    let known = || {
        let mut fields = line.strip_prefix('@')?.split('\t');
        Some(match fields.next()? {
            "progress" => Event::Frames(Frames {
                done: fields.next()?.parse().ok()?,
                total: fields.next()?.parse().ok()?,
            }),
            "detail" => Event::Detail(Detail {
                group: unescape(fields.next()?),
                name: unescape(fields.next()?),
                value: unescape(fields.next()?),
            }),
            "live" => Event::Live(rows(fields)?),
            "wait" => {
                let mut number = || fields.next()?.parse().ok().map(Duration::from_secs);
                let (passed, usual) = (number()?, number()?);
                Event::Waiting(Wait {
                    passed,
                    usual: Some(usual).filter(|usual| !usual.is_zero()),
                    rows: rows(fields)?,
                })
            }
            "phase" => Event::Phase(Phase::named(fields.next()?)?),
            "tube" => {
                let site = site(fields.next()?)?;
                let sent = Sent {
                    traffic: fields.next()?.parse().ok()?,
                    sent: fields.next()?.parse().ok()?,
                    size: fields.next()?.parse().ok()?,
                };
                Event::Tube(site, sent, rows(fields)?)
            }
            "bytes" => Event::Bytes(fields.next()?.parse().ok()?),
            "step" => Event::Step(unescape(fields.next()?)),
            "measure" => Event::Measuring {
                step: fields.next()?.parse().ok()?,
                steps: fields.next()?.parse().ok()?,
            },
            "download" => Event::Downloading {
                bytes: fields.next()?.parse().ok()?,
            },
            "ask" => Event::Ask(Question {
                title: unescape(fields.next()?),
                detail: unescape(fields.next()?),
            }),
            "install" => Event::Installing(true),
            "installed" => Event::Installing(false),
            "item" => Event::Item(Item {
                number: fields.next()?.parse().ok()?,
                count: fields.next()?.parse().ok()?,
                path: worker::path(&unescape(fields.next()?)),
            }),
            "file" => Event::File(unescape(fields.next()?), fields.next()?.parse().ok()?),
            "single" => Event::Single(unescape(fields.next()?), fields.next()?.parse().ok()?),
            "found" => Event::Found(Match {
                path: unescape(fields.next()?),
                line: fields.next()?.parse().ok()?,
                text: unescape(fields.next()?),
            }),
            "open" => Event::Open(worker::path(&unescape(fields.next()?))),
            "link" => Event::Link(
                site(fields.next()?)?,
                worker::path(&unescape(fields.next()?)),
                unescape(fields.next()?),
            ),
            "there" => Event::There(
                site(fields.next()?)?,
                worker::path(&unescape(fields.next()?)),
            ),
            "maybe" => Event::Maybe(
                site(fields.next()?)?,
                worker::path(&unescape(fields.next()?)),
            ),
            "absent" => Event::Absent(
                site(fields.next()?)?,
                worker::path(&unescape(fields.next()?)),
            ),
            "page" => Event::Page(unescape(fields.next()?)),
            "moved" => Event::Moved,
            "done" => Event::Done(worker::path(&unescape(fields.next()?))),
            _ => return None,
        })
    };
    known().unwrap_or_else(|| Event::Log(line.to_owned()))
}

fn site(text: &str) -> Option<Site> {
    Site::from_str(text, false).ok()
}

pub enum Stage {
    /// With what it is doing.
    Preparing(String),
    Downloading {
        bytes: u64,
    },
    Measuring {
        step: u32,
        steps: u32,
    },
    Working {
        fraction: f32,
        left: Option<Duration>,
    },
    /// For a website.
    Waiting(Wait),
    Installing,
    Finishing,
    Cancelling,
}

/// How long a website is busy with a video.
#[derive(Clone, Debug, PartialEq)]
pub struct Wait {
    /// Since the upload.
    pub passed: Duration,
    /// How long it takes in all, if somebody can say that.
    pub usual: Option<Duration>,
    pub rows: Vec<(String, String)>,
}

/// A property of the job, such as the hardware it runs on.
#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    /// The title of a `details::Group`.
    pub group: String,
    pub name: String,
    pub value: String,
}

pub type Details = Vec<Detail>;

pub enum Outcome {
    Done {
        /// The new files; videos when nothing was made.
        paths: Vec<PathBuf>,
        details: Details,
        /// The files in a video with several files.
        files: Vec<(String, u64)>,
    },
    Cancelled,
    Failed {
        message: String,
        /// What was ready before it failed.
        paths: Vec<PathBuf>,
        log: String,
        details: Details,
    },
}

pub struct Job {
    /// Gone when it stopped.
    child: Option<Child>,
    /// Closing this pipe tells the worker to stop and clean up.
    stdin: Option<ChildStdin>,
    events: Receiver<Event>,
    stage: Stage,
    question: Option<Question>,
    /// Stopping a package manager halfway can damage the system.
    installing: bool,
    first_frame: Option<(Instant, u64)>,
    item: Option<Item>,
    /// Spent time on something else than the video itself.
    slowed: bool,
    open: Option<PathBuf>,
    /// Somebody saw it.
    shown: bool,
    done: Vec<PathBuf>,
    links: Vec<(Site, PathBuf, String)>,
    /// Videos that are on a website without a link.
    there: Vec<(Site, PathBuf)>,
    maybe: Vec<(Site, PathBuf)>,
    page: Option<String>,
    moved: bool,
    details: Details,
    phase: Phase,
    /// What the job is for, such as making a video.
    main: Work,
    /// Reading the new video back.
    check: Work,
    tubes: BTreeMap<Site, Tube>,
    files: Vec<(String, u64)>,
    single: Option<(String, u64)>,
    found: Vec<Match>,
    started: Instant,
    paused: Option<Instant>,
    /// How long the pauses were that are over.
    rested: Duration,
    log: Vec<String>,
    cancelled: Option<Instant>,
}

/// Keeps console windows of helper programs from flashing up on Windows.
pub fn hidden(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

impl Job {
    pub fn start(
        program: &Path,
        arguments: &[OsString],
        password: Option<&str>,
        ctx: &egui::Context,
    ) -> io::Result<Job> {
        Self::run(program, arguments, password, ctx, Stdio::null())
    }

    /// Also gives what the worker writes on its standard output. Somebody has
    /// to read that, or the worker waits.
    pub fn start_reading(
        program: &Path,
        arguments: &[OsString],
        password: Option<&str>,
        ctx: &egui::Context,
    ) -> io::Result<(Job, ChildStdout)> {
        let mut job = Self::run(program, arguments, password, ctx, Stdio::piped())?;
        let child = job.child.as_mut().expect("the worker just started");
        let output = child.stdout.take().expect("stdout is piped");
        Ok((job, output))
    }

    fn run(
        program: &Path,
        arguments: &[OsString],
        password: Option<&str>,
        ctx: &egui::Context,
        output: Stdio,
    ) -> io::Result<Job> {
        let mut child = hidden(&mut Command::new(program))
            .args(arguments)
            .env(worker::VARIABLE, "1")
            .stdin(Stdio::piped())
            .stdout(output)
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        // A worker that already stopped reports why on stderr.
        let _ = stdin
            .write_all(password.unwrap_or_default().as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush());
        let stderr = child.stderr.take().expect("stderr is piped");
        let (sender, events) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut line = Vec::new();
            loop {
                line.clear();
                let event = match reader.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => Event::Closed,
                    Ok(_) => understand(&line),
                };
                let closed = event == Event::Closed;
                if sender.send(event).is_err() || closed {
                    ctx.request_repaint();
                    break;
                }
                ctx.request_repaint();
            }
        });
        Ok(Job {
            child: Some(child),
            stdin: Some(stdin),
            events,
            stage: Stage::Preparing("Preparing".to_owned()),
            question: None,
            installing: false,
            first_frame: None,
            item: None,
            slowed: false,
            open: None,
            shown: false,
            done: Vec::new(),
            links: Vec::new(),
            there: Vec::new(),
            maybe: Vec::new(),
            page: None,
            moved: false,
            details: Vec::new(),
            phase: Phase::Make,
            main: Work::default(),
            check: Work::default(),
            tubes: BTreeMap::new(),
            files: Vec::new(),
            single: None,
            found: Vec::new(),
            started: Instant::now(),
            paused: None,
            rested: Duration::ZERO,
            log: Vec::new(),
            cancelled: None,
        })
    }

    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    pub fn item(&self) -> Option<&Item> {
        self.item.as_ref()
    }

    /// How long the work took, if that says something about the next time.
    pub fn typical(&self) -> Option<Duration> {
        (!self.slowed).then(|| self.running())
    }

    pub fn details(&self) -> &Details {
        &self.details
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// What the job is for, such as making a video.
    pub fn main(&self) -> &Work {
        &self.main
    }

    /// Reading the new video back.
    pub fn check(&self) -> &Work {
        &self.check
    }

    /// The uploads that are busy or ready.
    pub fn tubes(&self) -> &BTreeMap<Site, Tube> {
        &self.tubes
    }

    /// The numbers of what is busy now; the upload has its own.
    fn current(&mut self) -> Option<&mut Work> {
        match self.phase {
            Phase::Make => Some(&mut self.main),
            Phase::Check => Some(&mut self.check),
            Phase::Upload => None,
        }
    }

    /// The name and the size, when there is one file in the video.
    pub fn single(&self) -> Option<&(String, u64)> {
        self.single.as_ref()
    }

    pub fn take_found(&mut self) -> Vec<Match> {
        std::mem::take(&mut self.found)
    }

    /// The videos that are on a website.
    pub fn take_there(&mut self) -> Vec<(Site, PathBuf)> {
        std::mem::take(&mut self.there)
    }

    pub fn take_maybe(&mut self) -> Vec<(Site, PathBuf)> {
        std::mem::take(&mut self.maybe)
    }

    pub fn take_links(&mut self) -> Vec<(Site, PathBuf, String)> {
        std::mem::take(&mut self.links)
    }

    /// The page that should be open in the browser now.
    pub fn page(&self) -> Option<&str> {
        self.page.as_deref()
    }

    /// Where the files of a video can be seen until this job is cancelled.
    pub fn open(&self) -> Option<&Path> {
        let stops = self.cancelled.is_some();
        self.open.as_deref().filter(|_| !stops)
    }

    /// The same, but only once.
    pub fn newly_open(&mut self) -> Option<PathBuf> {
        let new = !std::mem::replace(&mut self.shown, true);
        self.open().filter(|_| new).map(Path::to_owned)
    }

    /// The speed graphs of everything that this job did, with a title.
    pub fn take_graphs(&mut self) -> Vec<(String, Graph)> {
        let tubes = std::mem::take(&mut self.tubes).into_iter();
        let tubes = tubes.map(|(site, tube)| {
            let title = format!("Speed of the upload to {}", site.name());
            (title, tube.work.graph)
        });
        let all = [
            ("Speed".to_owned(), std::mem::take(&mut self.main.graph)),
            (
                "Speed of reading it back".to_owned(),
                std::mem::take(&mut self.check.graph),
            ),
        ];
        let ready = all
            .into_iter()
            .chain(tubes)
            .filter(|(_, graph)| graph.is_ready());
        ready.collect()
    }

    /// Without the pauses.
    pub fn running(&self) -> Duration {
        let now = self.paused.unwrap_or_else(Instant::now);
        (now - self.started).saturating_sub(self.rested)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    pub fn pause(&mut self, pause: bool) {
        if pause == self.is_paused() {
            return;
        }
        self.tell(if pause { "pause\n" } else { "continue\n" });
        match self.paused.take() {
            Some(since) => {
                self.rested += since.elapsed();
                // A pause says nothing about the time that is left.
                self.first_frame = None;
            }
            None => self.paused = Some(Instant::now()),
        }
    }

    fn tell(&mut self, line: &str) {
        if let Some(stdin) = &mut self.stdin {
            // A worker that stopped is noticed by `poll`.
            let _ = stdin
                .write_all(line.as_bytes())
                .and_then(|()| stdin.flush());
        }
    }

    /// Goes on without waiting for a website.
    pub fn hurry(&mut self) {
        self.tell("now\n");
    }

    pub fn question(&self) -> Option<&Question> {
        self.question.as_ref()
    }

    pub fn answer(&mut self, yes: bool) {
        self.question = None;
        self.tell(if yes { "yes\n" } else { "no\n" });
    }

    pub fn cancel(&mut self) {
        if self.cancelled.is_none() {
            self.stdin = None;
            self.question = None;
            self.cancelled = Some(Instant::now());
            self.stage = Stage::Cancelling;
        }
    }

    /// Whether the worker told that a video is ready.
    pub fn is_ready(&self) -> bool {
        !self.done.is_empty()
    }

    /// Handles everything the worker reported; returns the outcome once.
    pub fn poll(&mut self) -> Option<Outcome> {
        if self.installing && self.cancelled.is_some() {
            self.cancelled = Some(Instant::now());
        }
        let late = |since: Instant| since.elapsed() > PATIENCE;
        if self.cancelled.is_some_and(late)
            && let Some(child) = &mut self.child
        {
            let _ = child.kill();
        }
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Closed => return Some(self.finish()),
                Event::Done(path) => self.done.push(path),
                Event::Moved => self.moved = true,
                Event::Link(site, path, link) => self.links.push((site, path, link)),
                Event::There(site, path) => self.there.push((site, path)),
                Event::Maybe(site, path) => self.maybe.push((site, path)),
                Event::Absent(site, path) => {
                    let video = (site, path);
                    self.maybe.retain(|maybe| *maybe != video);
                }
                Event::Tube(site, sent, rows) => {
                    let at = self.running().as_secs_f64();
                    let tube = self.tubes.entry(site).or_insert_with(|| {
                        let mut tube = Tube::default();
                        tube.work.graph.resume(at);
                        tube
                    });
                    tube.work.graph.add(at, sent.traffic);
                    tube.work.rows = rows;
                    tube.fraction =
                        (sent.size > 0).then(|| (sent.sent as f32 / sent.size as f32).min(1.0));
                }
                // An empty one: that is done.
                Event::Page(page) => self.page = (!page.is_empty()).then_some(page),
                Event::Open(path) => {
                    // Nothing stays afterwards.
                    self.done.clear();
                    self.open = Some(path);
                    self.shown = false;
                }
                Event::File(name, size) => self.files.push((name, size)),
                Event::Single(name, size) => self.single = Some((name, size)),
                Event::Found(found) => self.found.push(found),
                Event::Log(line) => self.log.push(line),
                Event::Installing(active) => {
                    self.slowed = true;
                    self.installing = active;
                    if self.cancelled.is_none() {
                        self.stage = if active {
                            Stage::Installing
                        } else {
                            Stage::Preparing("Preparing".to_owned())
                        };
                    }
                }
                _ if self.cancelled.is_some() => {}
                Event::Item(item) => {
                    // What is known is about the video before this one.
                    for work in [&mut self.main, &mut self.check] {
                        work.rows.clear();
                        work.graph.next();
                    }
                    // The next video takes its own time.
                    self.first_frame = None;
                    self.stage = Stage::Preparing("Preparing".to_owned());
                    self.item = Some(item);
                }
                Event::Ask(question) => {
                    self.slowed = true;
                    self.question = Some(question);
                }
                Event::Downloading { bytes } => {
                    self.slowed = true;
                    self.stage = Stage::Downloading { bytes };
                }
                Event::Measuring { step, steps } => {
                    self.slowed = true;
                    self.stage = Stage::Measuring { step, steps };
                }
                Event::Waiting(wait) => {
                    self.slowed = true;
                    self.stage = Stage::Waiting(wait);
                }
                Event::Detail(detail) => {
                    let same = |known: &&mut Detail| {
                        known.group == detail.group && known.name == detail.name
                    };
                    match self.details.iter_mut().find(same) {
                        Some(known) => *known = detail,
                        None => self.details.push(detail),
                    }
                }
                Event::Bytes(bytes) => {
                    let at = self.running().as_secs_f64();
                    if let Some(work) = self.current() {
                        work.graph.add(at, bytes);
                    }
                }
                Event::Live(rows) => {
                    if let Some(work) = self.current() {
                        work.rows = rows;
                    }
                }
                Event::Phase(phase) => {
                    self.phase = phase;
                    self.first_frame = None;
                    let step = match phase {
                        Phase::Make => "Preparing",
                        Phase::Check => "Opening the video",
                        Phase::Upload => "Uploading",
                    };
                    self.stage = Stage::Preparing(step.to_owned());
                    let at = self.running().as_secs_f64();
                    if let Some(work) = self.current() {
                        work.rows.clear();
                        work.graph.resume(at);
                    }
                }
                Event::Step(text) => {
                    self.first_frame = None;
                    self.stage = Stage::Preparing(text);
                }
                Event::Frames(frames) => self.frames(frames),
            }
        }
        None
    }

    fn frames(&mut self, frames: Frames) {
        let Frames { done, total } = frames;
        // A decoder that does not know the length yet reports one frame.
        if total <= 1 {
            return;
        }
        if done >= total {
            self.stage = Stage::Finishing;
            return;
        }
        let (since, first) = *self.first_frame.get_or_insert((Instant::now(), done));
        let elapsed = since.elapsed();
        let left = (done > first && elapsed > Duration::from_secs(2))
            .then(|| elapsed.mul_f64((total - done) as f64 / (done - first) as f64));
        self.stage = Stage::Working {
            fraction: done as f32 / total as f32,
            left,
        };
    }

    fn finish(&mut self) -> Outcome {
        self.stdin = None;
        let details = std::mem::take(&mut self.details);
        let status = self.child.take().map(|mut child| child.wait());
        let succeeded = matches!(status, Some(Ok(status)) if status.success());
        let paths = std::mem::take(&mut self.done);
        if succeeded && (!paths.is_empty() || self.moved && self.cancelled.is_none()) {
            let files = std::mem::take(&mut self.files);
            return Outcome::Done {
                paths,
                details,
                files,
            };
        }
        if self.cancelled.is_some() {
            return Outcome::Cancelled;
        }
        let message = self
            .log
            .iter()
            .rev()
            .find_map(|line| line.strip_prefix("Error: "))
            .unwrap_or("file2video stopped unexpectedly")
            .to_owned();
        Outcome::Failed {
            message,
            paths,
            log: self.log.join("\n"),
            details,
        }
    }
}

impl Drop for Job {
    /// Lets a worker that is no longer needed clean up, and waits for it on
    /// another thread. Without that, it would stay in the list of processes.
    fn drop(&mut self) {
        self.stdin = None;
        let Some(mut child) = self.child.take() else {
            return;
        };
        std::thread::spawn(move || {
            let since = Instant::now();
            while matches!(child.try_wait(), Ok(None)) {
                if since.elapsed() > PATIENCE {
                    let _ = child.kill();
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Detail, Event, Frames, Item, Phase, Question, Sent, parse, understand};
    use crate::sites::Site;
    use std::path::PathBuf;

    #[test]
    fn a_line_can_end_with_an_empty_field() {
        for end in ["\n", "\r\n", ""] {
            let line = format!("@page\t{end}");
            assert_eq!(understand(line.as_bytes()), Event::Page(String::new()));
        }
    }

    #[test]
    fn worker_lines_are_understood() {
        assert_eq!(parse("@bytes\t12"), Event::Bytes(12));
        assert_eq!(
            parse("@progress\t12\t96"),
            Event::Frames(Frames {
                done: 12,
                total: 96
            })
        );
        assert_eq!(
            parse("@detail\tComputer\tRuns on\tGPU, Radeon"),
            Event::Detail(Detail {
                group: "Computer".into(),
                name: "Runs on".into(),
                value: "GPU, Radeon".into()
            })
        );
        assert_eq!(
            parse("@live\tData\t1 MB\tFrames\t2 of 5"),
            Event::Live(vec![
                ("Data".into(), "1 MB".into()),
                ("Frames".into(), "2 of 5".into())
            ])
        );
        assert_eq!(
            parse("@step\tCompressing the file"),
            Event::Step("Compressing the file".into())
        );
        assert_eq!(
            parse("@measure\t2\t5"),
            Event::Measuring { step: 2, steps: 5 }
        );
        assert_eq!(parse("@download\t1024"), Event::Downloading { bytes: 1024 });
        assert_eq!(
            parse("@ask\tInstall it?\tone\\ntwo"),
            Event::Ask(Question {
                title: "Install it?".into(),
                detail: "one\ntwo".into()
            })
        );
        assert_eq!(
            parse("@item\t2\t5\t/tmp/b.mp4"),
            Event::Item(Item {
                number: 2,
                count: 5,
                path: "/tmp/b.mp4".into()
            })
        );
        assert_eq!(
            parse("@done\t/tmp/my video.mp4"),
            Event::Done(PathBuf::from("/tmp/my video.mp4"))
        );
        assert_eq!(parse("@moved\t/tmp/my video.mp4"), Event::Moved);
        assert_eq!(
            parse("@link\todysee\t/tmp/a.mp4\thttps://youtu.be/x"),
            Event::Link(
                Site::Odysee,
                "/tmp/a.mp4".into(),
                "https://youtu.be/x".into()
            )
        );
        assert_eq!(parse("@phase\tcheck"), Event::Phase(Phase::Check));
        assert_eq!(
            parse("@tube\tvk\t9\t7\t0\tSent\t7 bytes"),
            Event::Tube(
                Site::Vk,
                Sent {
                    traffic: 9,
                    sent: 7,
                    size: 0
                },
                vec![("Sent".into(), "7 bytes".into())]
            )
        );
        assert_eq!(parse("@file\ta/b.txt\t5"), Event::File("a/b.txt".into(), 5));
        for other in [
            "GPU: unknown",
            "@progress\tx",
            "@future\t1",
            "@phase\tx",
            "",
        ] {
            assert_eq!(parse(other), Event::Log(other.to_owned()));
        }
    }
}
