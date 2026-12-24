//! Runs one encode or decode in a separate process and follows its progress.
//! See `worker.rs` for the other side.

use crate::worker;
use crate::worker::unescape;
use eframe::egui;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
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

#[derive(Debug, PartialEq)]
enum Event {
    Frames(Frames),
    Detail(Detail),
    /// The numbers of the running job.
    Live(Vec<(String, String)>),
    Step(String),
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
    Log(String),
    Closed,
}

fn parse(line: &str) -> Event {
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
            "live" => {
                let mut rows = Vec::new();
                while let Some(name) = fields.next() {
                    rows.push((unescape(name), unescape(fields.next()?)));
                }
                Event::Live(rows)
            }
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
                path: PathBuf::from(unescape(fields.next()?)),
            }),
            "done" => Event::Done(PathBuf::from(unescape(fields.next()?))),
            _ => return None,
        })
    };
    known().unwrap_or_else(|| Event::Log(line.to_owned()))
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
    Installing,
    Finishing,
    Cancelling,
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
    child: Child,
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
    done: Vec<PathBuf>,
    details: Details,
    live: Vec<(String, String)>,
    started: Instant,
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
        password: &str,
        ctx: &egui::Context,
    ) -> io::Result<Job> {
        let mut child = hidden(&mut Command::new(program))
            .args(arguments)
            .env(worker::VARIABLE, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        // A worker that already stopped reports why on stderr.
        let _ = stdin
            .write_all(password.as_bytes())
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
                    Ok(_) => parse(String::from_utf8_lossy(&line).trim_end()),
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
            child,
            stdin: Some(stdin),
            events,
            stage: Stage::Preparing("Preparing".to_owned()),
            question: None,
            installing: false,
            first_frame: None,
            item: None,
            slowed: false,
            done: Vec::new(),
            details: Vec::new(),
            live: Vec::new(),
            started: Instant::now(),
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

    /// Numbers that change all the time.
    pub fn live(&self) -> &[(String, String)] {
        &self.live
    }

    pub fn running(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn question(&self) -> Option<&Question> {
        self.question.as_ref()
    }

    pub fn answer(&mut self, yes: bool) {
        self.question = None;
        if let Some(stdin) = &mut self.stdin {
            let line: &[u8] = if yes { b"yes\n" } else { b"no\n" };
            // A worker that stopped is noticed by `poll`.
            let _ = stdin.write_all(line).and_then(|()| stdin.flush());
        }
    }

    pub fn cancel(&mut self) {
        if self.cancelled.is_none() {
            self.stdin = None;
            self.question = None;
            self.cancelled = Some(Instant::now());
            self.stage = Stage::Cancelling;
        }
    }

    /// Handles everything the worker reported; returns the outcome once.
    pub fn poll(&mut self) -> Option<Outcome> {
        if self.installing && self.cancelled.is_some() {
            self.cancelled = Some(Instant::now());
        }
        if self
            .cancelled
            .is_some_and(|since| since.elapsed() > PATIENCE)
        {
            let _ = self.child.kill();
        }
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Closed => return Some(self.finish()),
                Event::Done(path) => self.done.push(path),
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
                Event::Detail(detail) => {
                    let same = |known: &&mut Detail| {
                        known.group == detail.group && known.name == detail.name
                    };
                    match self.details.iter_mut().find(same) {
                        Some(known) => *known = detail,
                        None => self.details.push(detail),
                    }
                }
                Event::Live(rows) => self.live = rows,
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
        let succeeded = self.child.wait().is_ok_and(|status| status.success());
        let paths = std::mem::take(&mut self.done);
        if succeeded && !paths.is_empty() {
            return Outcome::Done { paths, details };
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

#[cfg(test)]
mod tests {
    use super::{Detail, Event, Frames, Item, Question, parse};
    use std::path::PathBuf;

    #[test]
    fn worker_lines_are_understood() {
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
        for other in ["GPU: unknown", "@progress\tx", "@future\t1", ""] {
            assert_eq!(parse(other), Event::Log(other.to_owned()));
        }
    }
}
