//! Sending videos to YouTube, also while they are still being made.
//!
//! YouTube accepts a video in pieces, without knowing how long it will be. A
//! thread reads the file behind the one that writes it. YouTube only makes a
//! video of it after the last piece, and that one waits until the video is
//! ready (and was read back, with `--verify`): a job that fails leaves no video
//! on YouTube. YouTube Studio can show the name of one that never came, because
//! it keeps that when an upload is taken back. A connection that breaks continues where it was.

use super::account::{self, Account};
use super::meter::{Doing, Meter, Reporter};
use super::{Privacy, link, setup, web};
use crate::mp4::read_at;
use crate::sites::Site;
use crate::video::size_text;
use crate::{details, report, worker};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// YouTube wants whole numbers of these.
const UNIT: usize = 256 << 10;
/// The size of all pieces but the last, which YouTube wants to be the same.
const PIECE: usize = 64 * UNIT;
/// How long the internet may be gone.
const PATIENCE: Duration = Duration::from_secs(3600);
/// How long checking an account may take. It works without an answer too.
const CHECK: Duration = Duration::from_secs(15);
/// How often YouTube may lose what it had, before this gives up.
const TRIES: u32 = 3;

/// How long YouTube may be too busy, before that is something else.
const BUSY: Duration = Duration::from_secs(120);
/// How long the making of a video waits for the first answer of YouTube.
const FIRST: Duration = Duration::from_secs(20);

/// How long somebody may take to make a channel, and how often this looks
/// whether it is there. Every look can count for the limit of the day.
const CHANNEL_TIME: Duration = Duration::from_secs(600);
const CHANNEL_PAUSE: Duration = Duration::from_secs(20);

/// Looks like a video on YouTube, but is not one.
const NO_VIDEO: &str = "-----------";

/// The window looks for these. The first two are for the user to solve.
pub const NO_CHANNEL: &str = "this Google account has no YouTube channel yet";
pub const API_OFF: &str = "YouTube is not turned on for your project at Google";
pub const NOT_THERE: &str = "is ready, but is not on YouTube";

/// Whether an upload can only work after somebody does something.
fn needs_user(problem: &str) -> bool {
    [NO_CHANNEL, API_OFF, super::account::NOT_CONNECTED]
        .iter()
        .any(|text| problem.contains(text))
}

/// The video that is being made now, if somebody wants to upload it.
static CURRENT: Mutex<Option<Arc<Feed>>> = Mutex::new(None);

fn current() -> MutexGuard<'static, Option<Arc<Feed>>> {
    CURRENT.lock().unwrap_or_else(|error| error.into_inner())
}

/// Called by everything that starts to write a video, with the file. When this
/// says yes, the video is read while it grows: then it must be written from
/// start to end, and what was written may not change any more.
pub fn follows(path: &Path) -> Result<bool> {
    let Some(feed) = &*current() else {
        return Ok(false);
    };
    let file = File::open(path).with_context(|| format!("could not read {}", path.display()))?;
    feed.change(|state| {
        state.file = Some(Arc::new(file));
        state.turn += 1;
    });
    Ok(true)
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Making,
    Ready,
    /// There will be no video.
    Gone,
}

struct State {
    file: Option<Arc<File>>,
    /// Goes up when the video starts from the beginning again.
    turn: u32,
    phase: Phase,
    /// It has its final size, but may still be checked.
    whole: bool,
}

/// Tells the thread that uploads about a video that is being made.
pub struct Feed {
    pub path: PathBuf,
    state: Mutex<State>,
    changed: Condvar,
}

/// What the thread can do.
enum Next {
    /// This much is there, and more will come.
    More,
    /// The video is ready and this long.
    Last(u64),
    /// Another file takes the place of the one so far.
    Again,
    Gone,
}

impl Feed {
    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap_or_else(|error| error.into_inner()));
        self.changed.notify_all();
    }

    /// Waits until there are more than `bytes`, or until nothing will come.
    fn wait(&self, turn: u32, bytes: u64) -> Result<Next> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            worker::check()?;
            if state.phase == Phase::Gone {
                return Ok(Next::Gone);
            }
            if state.turn != turn {
                return Ok(Next::Again);
            }
            if let Some(file) = &state.file {
                let length = file.metadata()?.len();
                if state.phase == Phase::Ready {
                    return Ok(Next::Last(length));
                }
                // Not the last piece: only a video that is ready has one.
                if length > bytes {
                    return Ok(Next::More);
                }
            }
            let wait = Duration::from_millis(250);
            let waited = self.changed.wait_timeout(state, wait);
            state = waited.unwrap_or_else(|error| error.into_inner()).0;
        }
    }

    /// How large the video is so far, and whether that is all of it.
    pub fn size(&self) -> Option<(u64, bool)> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let length = state.file.as_ref()?.metadata().ok()?.len();
        Some((length, state.whole || state.phase == Phase::Ready))
    }

    /// The file, and which one it is.
    fn file(&self) -> Option<(Arc<File>, u32)> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        Some((state.file.clone()?, state.turn))
    }
}

/// A video that is being made and uploaded at the same time. Dropping it means
/// that there will be no video.
pub struct Following(Arc<Feed>);

impl Following {
    /// The video is made, but may still be checked. A refusal of YouTube does
    /// not stop that any more: the video can be uploaded later.
    pub fn made(&self) {
        let mut current = current();
        *current = None;
        self.0.change(|state| state.whole = true);
        worker::go_on();
    }

    /// The video is ready, and nothing will change any more.
    pub fn ready(self) -> Result<()> {
        // Another file can only be there when the video did not come from a
        // writer that called `follows`.
        let file = File::open(&self.0.path)
            .with_context(|| format!("could not read {}", self.0.path.display()))?;
        self.0.change(|state| {
            state.file = Some(Arc::new(file));
            state.turn = state.turn.max(1);
            state.phase = Phase::Ready;
        });
        Ok(())
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        self.0.change(|state| {
            if state.phase == Phase::Making {
                state.phase = Phase::Gone;
            }
        });
        *current() = None;
    }
}

/// Whether YouTube takes videos from this user.
#[derive(Clone, Default)]
enum Answer {
    #[default]
    Unknown,
    /// The user is making a channel, which takes longer than an answer.
    Helping,
    /// Also when the limit of today is reached: that goes away by itself.
    Good,
    /// Not before the user does this.
    Refused(String),
}

/// What the thread tells.
#[derive(Default)]
struct Counts {
    /// Bytes of videos that are ready to upload, and of what was sent.
    ready: AtomicU64,
    sent: AtomicU64,
    stop: AtomicBool,
    meter: Arc<Meter>,
    answer: Mutex<Answer>,
    /// The video also goes to other websites, so it is never useless.
    others: bool,
    answered: Condvar,
}

impl Counts {
    fn answer(&self) -> MutexGuard<'_, Answer> {
        self.answer
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn tell(&self, mut answer: Answer) {
        if self.others && matches!(answer, Answer::Refused(_)) {
            answer = Answer::Good;
        }
        if let Answer::Refused(problem) = &answer {
            // Before `current`, because `follow` looks in the other order.
            *self.answer() = answer.clone();
            // Held, so that `made` comes before or after both.
            let current = current();
            if current.is_some() {
                worker::give_up(problem);
            }
        }
        *self.answer() = answer;
        self.answered.notify_all();
    }

    /// Fails when making a video to upload is useless.
    fn allowed(&self) -> Result<()> {
        match &*self.answer() {
            Answer::Refused(problem) => bail!("{problem}"),
            _ => Ok(()),
        }
    }

    /// Waits for the first answer of YouTube, but not for long: without a
    /// connection the video can be made already.
    fn wait_for_answer(&self) -> Result<()> {
        let since = Instant::now();
        let patience = if web::is_test() { FIRST / 10 } else { FIRST };
        let mut answer = self.answer();
        while match &*answer {
            Answer::Unknown => since.elapsed() < patience,
            Answer::Helping => true,
            _ => false,
        } {
            worker::check()?;
            let wait = Duration::from_millis(250);
            let waited = self.answered.wait_timeout(answer, wait);
            answer = waited.unwrap_or_else(|error| error.into_inner()).0;
        }
        drop(answer);
        self.allowed()
    }
}

/// Uploads videos one after the other, on its own thread.
pub struct Uploads {
    privacy: Privacy,
    /// Of the account, which is on the thread.
    connection: Option<String>,
    videos: Option<Sender<Arc<Feed>>>,
    thread: Option<JoinHandle<Vec<(PathBuf, anyhow::Error)>>>,
    counts: Arc<Counts>,
    reporter: Option<Reporter>,
}

impl Uploads {
    /// Fails when no account is connected, before any other work is done.
    /// With `others`, the video is also for other websites.
    pub fn start(privacy: Privacy, others: bool) -> Result<Self> {
        let account = Account::open()?;
        let connection = account.connection.clone();
        let (videos, waiting) = channel();
        let counts = Arc::new(Counts {
            others,
            ..Counts::default()
        });
        let reporter = Reporter::start(counts.meter.clone())?;
        let sender = Uploader {
            account,
            privacy,
            counts: counts.clone(),
            helped: false,
        };
        let thread = std::thread::Builder::new()
            .name("upload".into())
            .spawn(move || sender.run(waiting))?;
        Ok(Self {
            privacy,
            connection,
            videos: Some(videos),
            thread: Some(thread),
            counts,
            reporter: Some(reporter),
        })
    }

    fn add(&self, path: &Path) -> Arc<Feed> {
        let feed = Arc::new(Feed {
            path: path.to_owned(),
            state: Mutex::new(State {
                file: None,
                turn: 0,
                phase: Phase::Making,
                whole: false,
            }),
            changed: Condvar::new(),
        });
        // The thread only stops when nothing can be uploaded any more, and
        // `finish` tells why.
        let videos = self.videos.as_ref().expect("this is not over yet");
        let _ = videos.send(feed.clone());
        feed
    }

    /// Uploads the video that will be made now. It gets this name. Fails when
    /// YouTube will not accept it before the user does something.
    pub fn follow(&self, path: &Path) -> Result<Following> {
        let following = Following(self.add(path));
        details::step("Asking YouTube");
        self.counts.wait_for_answer()?;
        *current() = Some(following.0.clone());
        // It can come late. From here on, that stops the work.
        self.counts.allowed()?;
        Ok(following)
    }

    /// Why a video that was being made is not needed any more.
    pub fn refused(&self) -> Option<anyhow::Error> {
        self.counts.allowed().err()
    }

    /// Uploads a video that is ready, unless an earlier job did that.
    pub fn catch_up(&self, path: &Path) -> Result<()> {
        if let Some(link) = Uploaded::find(path, self.privacy, self.connection.as_deref()) {
            tell(path, &link, self.privacy);
            return Ok(());
        }
        self.upload(path)
    }

    /// Uploads a video that is ready.
    pub fn upload(&self, path: &Path) -> Result<()> {
        Following(self.add(path)).ready()?;
        Ok(())
    }

    /// Waits until everything is on YouTube. Only an upload that is `alone` is
    /// the progress of the whole job.
    pub fn finish(mut self, alone: bool) -> Result<()> {
        self.videos = None;
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        if !thread.is_finished() {
            worker::phase(worker::Phase::Upload);
            details::step("Uploading to YouTube");
            eprintln!("The rest of the upload to YouTube...");
        }
        let started = Instant::now();
        let already = self.counts.sent.load(Ordering::Relaxed);
        let mut told = Instant::now();
        while !thread.is_finished() {
            std::thread::sleep(Duration::from_millis(200));
            let count = |count: &AtomicU64| count.load(Ordering::Relaxed);
            let (sent, all) = (count(&self.counts.sent), count(&self.counts.ready));
            if all > sent && alone {
                worker::progress(sent, all);
            }
            if told.elapsed() > Duration::from_secs(5) && all > 0 {
                told = Instant::now();
                let speed = sent.saturating_sub(already) as f64 / started.elapsed().as_secs_f64();
                eprintln!(
                    "Upload to YouTube: {} of {} ({:.1}%), {}/s",
                    size_text(sent),
                    size_text(all),
                    100.0 * sent as f64 / all as f64,
                    size_text(speed as u64)
                );
            }
        }
        let problems = thread.join().expect("the upload does not panic");
        self.reporter = None;
        worker::check()?;
        if self.counts.sent.load(Ordering::Relaxed) > 0 {
            eprintln!("{}", crate::uploads::afterwards(Site::YouTube));
        }
        if problems.is_empty() {
            self.counts.meter.finish();
            return Ok(());
        }
        let problems = problems
            .iter()
            .map(|(path, error)| format!("{} {NOT_THERE}: {error:#}", path.display()));
        bail!(
            "{}. Upload it later with \"file2video upload\"",
            problems.collect::<Vec<_>>().join("; ")
        )
    }
}

impl Drop for Uploads {
    fn drop(&mut self) {
        self.counts.stop.store(true, Ordering::Relaxed);
        self.videos = None;
        // It tells YouTube that the rest does not come, but an answer can take
        // long.
        let since = Instant::now();
        while self
            .thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
            && since.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn tell(path: &Path, link: &str, privacy: Privacy) {
    eprintln!("{} is on YouTube ({privacy}): {link}", path.display());
    worker::send("link", &[&Site::YouTube, &worker::exact(path), &link]);
    report::add(
        "uploads",
        vec![
            ("path", path.into()),
            ("website", Site::YouTube.to_string().into()),
            ("link", link.into()),
            ("privacy", privacy.name().into()),
        ],
    );
}

/// The thread that uploads.
struct Uploader {
    account: Account,
    privacy: Privacy,
    counts: Arc<Counts>,
    /// Whether the user already got the time to make a channel.
    helped: bool,
}

/// How YouTube reacted to a piece.
enum Reaction {
    /// It has this many bytes, and wants more.
    Has(u64),
    Done(Value),
    /// It does not know this upload any more.
    Lost,
}

impl Uploader {
    fn run(mut self, videos: Receiver<Arc<Feed>>) -> Vec<(PathBuf, anyhow::Error)> {
        let mut problems = Vec::new();
        for feed in videos {
            let before = self.counts.sent.load(Ordering::Relaxed);
            self.counts.meter.video(&feed, self.privacy.name());
            let sent = self.video(&feed);
            self.counts.meter.doing(Doing::Ready);
            match sent {
                Ok(None) => {}
                Ok(Some((link, privacy))) => {
                    let connection = self.account.connection.as_deref();
                    Uploaded::remember(&feed.path, &link, privacy, connection);
                    tell(&feed.path, &link, privacy);
                }
                Err(_) if self.stopped() => break,
                Err(error) => {
                    eprintln!(
                        "Warning: uploading {} did not work: {error:#}",
                        feed.path.display()
                    );
                    self.counts.sent.store(before, Ordering::Relaxed);
                    problems.push((feed.path.clone(), error));
                }
            }
        }
        problems
    }

    fn stopped(&self) -> bool {
        worker::cancelled() || self.counts.stop.load(Ordering::Relaxed)
    }

    fn check(&self) -> Result<()> {
        worker::check()?;
        ensure!(!self.stopped(), "stopped");
        Ok(())
    }

    /// Waits before another attempt.
    fn rest(&self, pause: Duration) -> Result<()> {
        let until = Instant::now() + pause;
        while Instant::now() < until {
            self.check()?;
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    /// Uploads one video, and gives its link. `None` when there was no video.
    fn video(&mut self, feed: &Feed) -> Result<Option<(String, Privacy)>> {
        let before = self.counts.sent.load(Ordering::Relaxed);
        // First, because the user may have to do something before this works.
        let first = self.with_channel(|sender| sender.begin(&feed.path));
        let problem = first.as_ref().err().map(|error| format!("{error:#}"));
        let refused = problem.filter(|text| needs_user(text));
        self.counts
            .tell(refused.map_or(Answer::Good, Answer::Refused));
        let mut session = Some(first?);
        let mut lost = 0;
        loop {
            self.counts.sent.store(before, Ordering::Relaxed);
            self.counts.meter.restart();
            let session = match session.take() {
                Some(session) => session,
                None => {
                    self.counts.meter.doing(Doing::Asking);
                    self.begin(&feed.path)?
                }
            };
            let sent = match self.start_of(feed) {
                Ok(Some((file, turn))) => self.send(feed, file, turn, &session, before),
                Ok(None) => Ok(Sent::Gone),
                Err(error) => Err(error),
            };
            if !matches!(sent, Ok(Sent::Done(_) | Sent::Lost)) {
                forget(&session);
            }
            match sent? {
                Sent::Done(video) => return self.done(&video).map(Some),
                Sent::Gone => return Ok(None),
                Sent::Again => {}
                Sent::Lost => {
                    lost += 1;
                    ensure!(lost < TRIES, "YouTube lost the upload several times");
                    eprintln!("YouTube lost the upload; it starts again.");
                }
            }
        }
    }

    /// Waits for the first piece of a video. `None` when it does not come.
    fn start_of(&self, feed: &Feed) -> Result<Option<(Arc<File>, u32)>> {
        self.counts.meter.doing(Doing::Waiting);
        let (file, turn) = loop {
            if let Some(found) = feed.file() {
                break found;
            }
            if let Next::Gone = feed.wait(0, 0)? {
                return Ok(None);
            }
            self.check()?;
        };
        let next = feed.wait(turn, PIECE as u64)?;
        Ok((!matches!(next, Next::Gone)).then_some((file, turn)))
    }

    fn done(&self, video: &Value) -> Result<(String, Privacy)> {
        let id = video["id"]
            .as_str()
            .context("YouTube did not give a link")?;
        let status = &video["status"];
        if let Some(reason) = status["rejectionReason"]
            .as_str()
            .or(status["failureReason"].as_str())
        {
            bail!("YouTube refused the video ({reason})");
        }
        let given = [Privacy::Unlisted, Privacy::Private, Privacy::Public]
            .into_iter()
            .find(|privacy| status["privacyStatus"] == privacy.name());
        let privacy = given.unwrap_or(self.privacy);
        self.counts.meter.visible_for(privacy.name());
        if privacy != self.privacy {
            eprintln!(
                "Warning: YouTube made this video {privacy} instead of {}. You can try to change that in YouTube Studio.",
                self.privacy
            );
        }
        Ok((link(id), privacy))
    }

    /// Does a request, again and again while the internet or YouTube is not
    /// there. A refusal that will not change is an answer too.
    fn ask(
        &mut self,
        mut request: impl FnMut(&str) -> Result<web::Answer>,
        mut again: impl FnMut() -> bool,
    ) -> Result<Option<web::Answer>> {
        let started = Instant::now();
        let mut pause = Duration::from_secs(1);
        let mut renewed = false;
        loop {
            self.check()?;
            let answer = self.account.login().and_then(|login| request(&login));
            let problem = match answer {
                Ok(answer) if answer.status == 401 && !renewed => {
                    renewed = true;
                    self.account.renew();
                    continue;
                }
                Ok(answer) if answer.status < 500 && !matches!(answer.status, 408 | 429) => {
                    return Ok(Some(answer));
                }
                // Google also says this when the limit of the day is reached.
                Ok(answer) if answer.status == 429 && started.elapsed() > BUSY => {
                    return Ok(Some(answer));
                }
                Ok(answer) => anyhow::anyhow!(answer.problem()),
                // Somebody took the permission away.
                Err(error) if error.to_string().contains(super::account::NOT_CONNECTED) => {
                    return Err(error);
                }
                Err(error) => error,
            };
            self.check()?;
            let late = |end: Instant| Instant::now() + pause >= end;
            if started.elapsed() > PATIENCE || self.account.deadline.is_some_and(late) {
                return Err(problem.context("the connection with YouTube does not come back"));
            }
            crate::log::note(format_args!("Upload: {problem:#}; trying again"));
            self.counts.meter.trouble(format!("{problem:#}"));
            self.rest(pause)?;
            pause = (2 * pause).min(Duration::from_secs(60));
            if !again() {
                return Ok(None);
            }
        }
    }

    /// Does something that needs a channel, and helps somebody without one. No
    /// program can make it for them, so this opens the page, and goes on when
    /// it is there.
    fn with_channel<T>(&mut self, begin: impl Fn(&mut Self) -> Result<T>) -> Result<T> {
        let missing = |begun: &Result<T>| {
            let error = begun.as_ref().err();
            error.is_some_and(|error| format!("{error:#}").contains(NO_CHANNEL))
        };
        let mut begun = begin(self);
        // A script has nobody who can do it, and nobody wants to be asked again
        // for every video.
        let somebody = worker::active() || io::stderr().is_terminal();
        if !missing(&begun) || !somebody || self.helped {
            return begun;
        }
        self.helped = true;
        self.counts.tell(Answer::Helping);
        self.counts.meter.doing(Doing::Channel);
        details::step(if crate::web::is_by_hand() {
            "Open the link in the same browser, and press \"Create channel\"; file2video then goes on by itself"
        } else {
            "Press \"Create channel\" in the browser that opens; file2video then goes on by itself"
        });
        worker::send("page", &[&setup::CHANNEL]);
        crate::web::show_page(setup::CHANNEL);
        eprintln!(
            "Your Google account has no YouTube channel yet. Make one at {}, with the same Google account; any name is good. file2video goes on when it is there.",
            setup::CHANNEL
        );
        let (time, pause) = if web::is_test() {
            (CHANNEL_TIME / 100, CHANNEL_PAUSE / 200)
        } else {
            (CHANNEL_TIME, CHANNEL_PAUSE)
        };
        let started = Instant::now();
        while missing(&begun) && started.elapsed() < time {
            self.rest(pause)?;
            begun = begin(self);
        }
        worker::send("page", &[&""]);
        if begun.is_ok() {
            eprintln!("The channel is there.");
            details::step("The channel is there");
        }
        begun
    }

    /// Asks for something that YouTube only does for an account that can upload,
    /// but that never makes a video: a picture for a video that is not there.
    /// Beginning an upload and taking it back would leave its name in YouTube
    /// Studio, as a video that waits forever.
    fn probe(&mut self) -> Result<()> {
        let address = format!("{}?uploadType=media&videoId={NO_VIDEO}", web::thumbnail());
        // For the login, every attempt and the pauses together.
        let time = if web::is_test() { CHECK / 3 } else { CHECK };
        let end = Instant::now() + time;
        self.account.deadline = Some(end);
        let answer = self.ask(
            |login| {
                let left = end.saturating_duration_since(Instant::now());
                let answer = web::api()
                    .post(&address)
                    .config()
                    .timeout_global(Some(left.max(Duration::from_millis(1))))
                    .build()
                    .header("Authorization", format!("Bearer {login}"))
                    .content_type("image/png")
                    .send(&b"\x89PNG\r\n\x1a\n"[..])
                    .context("could not reach YouTube")?;
                web::Answer::read(answer)
            },
            || true,
        )?;
        let answer = answer.context("no answer")?;
        // That the video is not there is the good answer.
        ensure!(answer.status == 404, "{}", refusal(&answer));
        Ok(())
    }

    /// Tells YouTube about the video; gives the address for the pieces.
    fn begin(&mut self, path: &Path) -> Result<String> {
        let about = json!({
            "snippet": {"title": title(path), "categoryId": "22"},
            "status": {
                "privacyStatus": self.privacy.name(),
                "selfDeclaredMadeForKids": false,
            },
        })
        .to_string();
        let address = format!(
            "{}?uploadType=resumable&part=snippet,status&notifySubscribers=false",
            web::upload()
        );
        let answer = self.ask(
            |login| {
                let answer = web::api()
                    .post(&address)
                    .header("Authorization", format!("Bearer {login}"))
                    .header("X-Upload-Content-Type", "video/mp4")
                    .content_type("application/json; charset=UTF-8")
                    .send(&about)
                    .context("could not reach YouTube")?;
                web::Answer::read(answer)
            },
            || true,
        )?;
        let answer = answer.context("no answer")?;
        ensure!(answer.status == 200, "{}", refusal(&answer));
        let address = answer.location.unwrap_or_default();
        ensure!(
            web::is_google(&address),
            "YouTube did not say where to send the video"
        );
        Ok(address)
    }

    fn send(
        &mut self,
        feed: &Feed,
        mut file: Arc<File>,
        turn: u32,
        session: &str,
        before: u64,
    ) -> Result<Sent> {
        let mut buffer = Vec::new();
        let mut at = 0u64;
        // What was sent must be what is in the video in the end.
        let mut hash = Sha256::new();
        let mut checked = false;
        let mut moved = Instant::now();
        let mut pause = Duration::from_secs(1);
        loop {
            self.check()?;
            self.counts.meter.doing(Doing::Waiting);
            let total = match feed.wait(turn, at + PIECE as u64)? {
                Next::More => None,
                Next::Last(length) => Some(length),
                Next::Again => return Ok(Sent::Again),
                Next::Gone => return Ok(Sent::Gone),
            };
            if let Some(length) = total {
                if !std::mem::replace(&mut checked, true) {
                    self.counts.ready.store(before + length, Ordering::Relaxed);
                    // The one with the final name is what counts.
                    if let Some((ready, _)) = feed.file() {
                        file = ready;
                    }
                    if length < at || hash_of(&file, at)? != hash.clone().finalize()[..] {
                        crate::log::note(format_args!(
                            "The video changed while it was uploaded, so that starts again"
                        ));
                        return Ok(Sent::Again);
                    }
                }
                ensure!(length > 0, "the video is empty");
                if length <= at {
                    return Ok(Sent::Lost);
                }
            }
            let left = total.map_or(u64::MAX, |length| length - at);
            buffer.resize(left.min(PIECE as u64) as usize, 0);
            read_at(&file, &mut buffer, at).context("could not read the video")?;
            let has = match self.piece(session, &buffer, at, total, before)? {
                Reaction::Done(video) => {
                    ensure!(
                        total == Some(at + buffer.len() as u64),
                        "YouTube stopped before the end of the video"
                    );
                    self.counts
                        .sent
                        .store(before + total.unwrap_or(0), Ordering::Relaxed);
                    self.counts.meter.has(total.unwrap_or(0));
                    return Ok(Sent::Done(video));
                }
                Reaction::Lost => return Ok(Sent::Lost),
                Reaction::Has(has) => has,
            };
            // It may have less, but never less than what it had.
            let Some(new) = has
                .checked_sub(at)
                .filter(|&new| new <= buffer.len() as u64)
            else {
                return Ok(Sent::Lost);
            };
            if new == 0 {
                ensure!(
                    moved.elapsed() < PATIENCE,
                    "YouTube does not take the video any more"
                );
                self.rest(pause)?;
                pause = (2 * pause).min(Duration::from_secs(60));
            } else {
                moved = Instant::now();
                pause = Duration::from_secs(1);
            }
            hash.update(&buffer[..new as usize]);
            at = has;
            self.counts.sent.store(before + at, Ordering::Relaxed);
            self.counts.meter.has(at);
        }
    }

    /// Sends one piece, from `at`.
    fn piece(
        &mut self,
        session: &str,
        data: &[u8],
        at: u64,
        total: Option<u64>,
        before: u64,
    ) -> Result<Reaction> {
        let whole = total.map_or("*".to_owned(), |total| total.to_string());
        let range = format!("bytes {at}-{}/{whole}", at + data.len() as u64 - 1);
        let counts = self.counts.clone();
        let failed = AtomicBool::new(false);
        loop {
            // After a problem, YouTube first has to say what it has.
            let asking = failed.load(Ordering::Relaxed);
            let answer = self.ask(
                |login| {
                    let request = web::api()
                        .put(session)
                        .header("Authorization", format!("Bearer {login}"));
                    let answer = if asking {
                        request
                            .header("Content-Range", format!("bytes */{whole}"))
                            .send_empty()
                    } else {
                        counts.meter.piece(data.len() as u64);
                        let mut body = Body {
                            data,
                            sent: 0,
                            counts: &counts,
                            before: before + at,
                        };
                        request
                            .content_type("video/mp4")
                            .header("Content-Length", data.len().to_string())
                            .header("Content-Range", &range)
                            .send(ureq::SendBody::from_reader(&mut body))
                    };
                    web::Answer::read(answer.context("the connection with YouTube broke")?)
                },
                || {
                    failed.store(true, Ordering::Relaxed);
                    // The next request is another one, unless this was that.
                    asking
                },
            )?;
            let Some(answer) = answer else { continue };
            return match answer.status {
                200 | 201 => Ok(Reaction::Done(answer.json())),
                308 => {
                    let range = answer.range.as_deref();
                    let last = range.and_then(|range| range.rsplit_once('-'));
                    let last = last.and_then(|(_, last)| last.parse::<u64>().ok());
                    let has = last.map_or(0, |last| last + 1);
                    Ok(Reaction::Has(has))
                }
                404 | 410 => Ok(Reaction::Lost),
                _ => bail!("{}", refusal(&answer)),
            };
        }
    }
}

/// Tells YouTube that the rest does not come.
fn forget(session: &str) {
    let _ = web::api().delete(session).call();
}

/// Checks right after connecting what the user still has to do, instead of when
/// somebody made a video. What this does not notice, the first upload does,
/// before the video is made.
pub fn check(account: Account) -> Result<()> {
    let mut sender = Uploader {
        account,
        privacy: Privacy::Private,
        counts: Arc::default(),
        helped: false,
    };
    match sender.with_channel(Uploader::probe) {
        Ok(()) => {}
        Err(error) if needs_user(&format!("{error:#}")) => return Err(error),
        // Nothing that somebody can solve, such as the limit of today.
        Err(error) => {
            worker::check()?;
            crate::log::note(format_args!("The check of the account: {error:#}"));
            eprintln!(
                "YouTube did not say whether your account is ready ({error:#}). That is no problem: the first upload checks it again."
            );
        }
    }
    Ok(())
}

/// How an upload ended.
enum Sent {
    Done(Value),
    Gone,
    /// The video is another one now.
    Again,
    Lost,
}

/// A piece that can stop halfway, and that tells how far it is.
struct Body<'a> {
    data: &'a [u8],
    sent: usize,
    counts: &'a Counts,
    before: u64,
}

impl Read for Body<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        worker::check()?;
        if self.counts.stop.load(Ordering::Relaxed) {
            return Err(io::Error::other("stopped"));
        }
        let left = &self.data[self.sent..];
        let count = left.len().min(buffer.len()).min(1 << 16);
        buffer[..count].copy_from_slice(&left[..count]);
        self.sent += count;
        let whole = self.sent == self.data.len();
        self.counts.meter.left(count as u64, whole);
        let sent = self.before + self.sent as u64;
        self.counts.sent.store(sent, Ordering::Relaxed);
        Ok(count)
    }
}

fn hash_of(file: &File, length: u64) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    let mut at = 0;
    while at < length {
        worker::check()?;
        let count = (length - at).min(buffer.len() as u64) as usize;
        read_at(file, &mut buffer[..count], at).context("could not read the video")?;
        hash.update(&buffer[..count]);
        at += count as u64;
    }
    Ok(hash.finalize().into())
}

/// The name of the file, as YouTube accepts it.
fn title(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = name.replace(['<', '>'], " ").replace(char::is_control, " ");
    let short: String = name.trim().chars().take(100).collect();
    match short.trim() {
        "" => "Video".to_owned(),
        title => title.to_owned(),
    }
}

/// Why YouTube refuses a video, for people.
fn refusal(answer: &web::Answer) -> String {
    let advice = match answer.reason().as_str() {
        "quotaExceeded" | "dailyLimitExceeded" | "rateLimitExceeded" | "RESOURCE_EXHAUSTED" => {
            "you uploaded as many videos today as Google allows for your project; try again tomorrow, or upload the video yourself at https://www.youtube.com/upload".to_owned()
        }
        "uploadLimitExceeded" => {
            "you uploaded as many videos as YouTube allows for your channel today; try again tomorrow".to_owned()
        }
        "youtubeSignupRequired" => format!("{NO_CHANNEL}; make one at {}", setup::CHANNEL),
        "accessNotConfigured" => format!(
            "{API_OFF}; press \"Enable\" at {} and wait a few minutes",
            setup::page_of(setup::API, super::account::project(None).as_deref())
        ),
        _ => return format!("YouTube refused the video: {}", answer.problem()),
    };
    format!("{advice} ({})", answer.problem())
}

/// Forgets which videos are on YouTube.
pub fn forget_all() -> Result<()> {
    let file = Uploaded::file();
    match fs::remove_file(&file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("could not remove {}", file.display()))
        }
        _ => Ok(()),
    }
}

/// Remembers which videos are on YouTube, so that a job in several parts that
/// continues does not upload them twice.
struct Uploaded;

impl Uploaded {
    const MOST: usize = 1000;

    fn file() -> PathBuf {
        crate::download::settings_dir().join("uploads.json")
    }

    fn load() -> Vec<Value> {
        let text = fs::read_to_string(Self::file()).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// What makes this video different from another one with the same name.
    fn about(path: &Path) -> Option<Value> {
        let path = path.canonicalize().ok()?;
        let file = fs::metadata(&path).ok()?;
        let time = file.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(json!([
            path.to_str()?,
            file.len(),
            time.as_nanos().to_string()
        ]))
    }

    /// Only what the same connection uploaded: another account does not have it.
    fn find(path: &Path, privacy: Privacy, connection: Option<&str>) -> Option<String> {
        let about = Self::about(path)?;
        let videos = Self::load();
        let same = |video: &&Value| {
            video["file"] == about
                && video["privacy"] == privacy.name()
                && video["connection"].as_str() == connection
        };
        let video = videos.iter().rfind(same)?;
        Some(video["link"].as_str()?.to_owned())
    }

    /// Only costs another upload when this fails.
    fn remember(path: &Path, link: &str, privacy: Privacy, connection: Option<&str>) {
        // The list of the next account is not for this one.
        if !account::is_current(connection) {
            return;
        }
        let Some(about) = Self::about(path) else {
            return;
        };
        let mut videos = Self::load();
        videos.push(json!({"file": about, "link": link, "privacy": privacy.name(), "connection": connection}));
        videos.drain(..videos.len().saturating_sub(Self::MOST));
        let save = || -> Result<()> {
            let mut file = tempfile::NamedTempFile::new_in(crate::download::settings_dir())?;
            serde_json::to_writer(&mut file, &videos)?;
            file.persist(Self::file())?;
            // Disconnecting first removes the account and then this file. When
            // the account is still there now, the file is removed later; when
            // it is not, that may have happened already.
            if !account::is_current(connection) {
                forget_all()?;
            }
            Ok(())
        };
        if let Err(error) = save() {
            crate::log::note(format_args!("Could not remember the upload: {error:#}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_what_youtube_accepts() {
        let title = |name: &str| title(Path::new(name));
        assert_eq!(title("/tmp/My holiday.part1.mp4"), "My holiday.part1");
        assert_eq!(title("a<b>\n.mp4"), "a b");
        assert_eq!(title("  .mp4"), "Video");
        assert_eq!(
            title(&format!("{}.mp4", "é".repeat(200))).chars().count(),
            100
        );
    }
}
