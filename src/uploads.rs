//! Sending videos that are ready to a website, with the account of the user.
//!
//! What every website needs is here: remembering an account, sending several
//! videos, numbers for the user, and trying again. YouTube has its own way
//! (`youtube/upload.rs`), because it gets a video that is still being made.
//!
//! For another website: write a module with a `Place` and an account, add it
//! to `open` and `is_connected`, and set `uploads` in `sites.rs`.

use crate::mp4::read_at;
use crate::sites::{Site, Visible};
use crate::video::{human_duration, size_text};
use crate::web::{self, Answer};
use crate::{details, odysee, report, rumble, vk, worker, youtube};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::VecDeque;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, ErrorKind, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// How often a video starts again from the beginning.
pub const TRIES: u32 = 3;

/// An account at a website, which videos can go to.
pub trait Place {
    /// Sends and publishes one video; gives its link.
    fn send(&self, path: &Path, file: &File, visible: Visible, rows: &mut Rows) -> Result<String>;
}

/// Fails when somebody still has to do something before a video can go there.
fn open(site: Site) -> Result<Box<dyn Place>> {
    Ok(match site {
        Site::Odysee => Box::new(odysee::open()?),
        Site::Rumble => Box::new(rumble::Account::open()?),
        Site::Vk => Box::new(vk::open()?),
        _ => anyhow::bail!(
            "file2video cannot upload to {} by itself; do that at {}",
            site.name(),
            site.about().page
        ),
    })
}

/// Whether an account was connected. It may have ended in the meantime.
pub fn is_connected(site: Site) -> bool {
    match site {
        Site::Odysee => odysee::account::is_connected(),
        Site::Rumble => rumble::Account::open().is_ok(),
        Site::Vk => vk::Account::open().is_ok(),
        _ => false,
    }
}

/// What is known about a video that did not simply get its link.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fate {
    NotThere,
    /// The connection broke at the end, for example.
    Unknown,
    /// Only something after that went wrong.
    There,
}

/// Part of an error: the website may have published the video.
#[derive(Debug)]
pub struct MayBeThere(pub String);

/// Part of an error: the website did publish the video.
#[derive(Debug)]
pub struct IsThere {
    pub link: Option<String>,
    pub problem: String,
}

impl fmt::Display for MayBeThere {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        out.write_str(&self.0)
    }
}

impl fmt::Display for IsThere {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        out.write_str(&self.problem)
    }
}

impl std::error::Error for MayBeThere {}
impl std::error::Error for IsThere {}

impl Fate {
    fn of(error: &anyhow::Error) -> Self {
        if error.downcast_ref::<IsThere>().is_some() {
            Self::There
        } else if error.downcast_ref::<MayBeThere>().is_some() {
            Self::Unknown
        } else {
            Self::NotThere
        }
    }

    /// Part of messages, which the window looks for.
    pub fn text(self, site: Site) -> String {
        let name = site.name();
        match self {
            Self::NotThere => format!("is ready, but is not on {name}"),
            Self::Unknown => {
                format!("is ready, but it is not certain whether it is on {name}")
            }
            Self::There => format!("is on {name}, but not everything went well"),
        }
    }
}

/// Why videos that are ready did not simply get to a website, when this
/// message is about that. With several videos, one that may be there counts
/// most, because sending it again could make a second one.
pub fn why_not(site: Site, message: &str) -> Option<(&str, Fate)> {
    problems(message).find_map(|problem| reason(site, problem))
}

fn reason(site: Site, message: &str) -> Option<(&str, Fate)> {
    let find = |fate: Fate| {
        let text = fate.text(site);
        message.find(&text).map(|at| (at, at + text.len(), fate))
    };
    let found = [Fate::Unknown, Fate::NotThere, Fate::There].map(find);
    let (.., fate) = *found.iter().flatten().next()?;
    let (_, start, _) = *found.iter().flatten().min_by_key(|(at, ..)| *at)?;
    let reason = message[start..].trim_start_matches(": ");
    let end = reason.find(ADVICE).unwrap_or(reason.len());
    Some((&reason[..end], fate))
}

/// About videos that were moved before they could go to a website.
pub const NOT_SENT: &str = "are somewhere else, so they were not sent to";

const ADVICE: &str = ". Upload it later with ";
/// Between the problems at several websites.
const ALSO: &str = ". Another website: ";

/// The problem at every website, when there are several in a message.
pub fn problems(message: &str) -> impl Iterator<Item = &str> {
    message.split(ALSO)
}

pub fn not_connected(site: Site) -> String {
    format!("file2video is not connected to {}", site.name())
}

/// Whether trying again does not help.
fn is_final(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains("file2video is not connected to ") || text.contains(vk::NO_RIGHT)
}

/// Whether everybody would see the video while the user did not say so.
pub fn check_visible(site: Site, visible: Visible) -> Result<()> {
    ensure!(
        site != Site::Rumble || visible == Visible::Public,
        "a program can only put videos on Rumble that everybody can see; choose \"public\" when that is good, or upload it yourself at {}",
        site.about().page
    );
    Ok(())
}

/// Before work that would be for nothing.
pub fn check(site: Site, visible: Visible) -> Result<()> {
    check_visible(site, visible)?;
    details::step(&format!("Asking {}", site.name()));
    open(site).map(drop)
}

/// Sends videos that are ready to several websites at the same time, next to
/// what still has to go to YouTube. A problem at one does not stop the others.
pub fn together(
    youtube: Option<youtube::Uploads>,
    others: &[(Site, Visible)],
    videos: &[PathBuf],
) -> Result<()> {
    let alone = others.len() + usize::from(youtube.is_some()) < 2;
    let results: Vec<Result<()>> = std::thread::scope(|scope| {
        let send = |&(site, visible)| scope.spawn(move || upload(site, videos, visible, alone));
        let threads: Vec<_> = others.iter().map(send).collect();
        let first = youtube.map(|uploads| uploads.finish(alone));
        let rest = threads.into_iter().map(|thread| {
            let result = thread.join();
            result.unwrap_or_else(|_| Err(anyhow::anyhow!("an upload stopped unexpectedly")))
        });
        first.into_iter().chain(rest).collect()
    });
    let mut problems: Vec<_> = results.into_iter().filter_map(Result::err).collect();
    if problems.len() < 2 {
        return problems.pop().map_or(Ok(()), Err);
    }
    worker::check()?;
    let problems: Vec<String> = problems.iter().map(|error| format!("{error:#}")).collect();
    anyhow::bail!("{}", problems.join(ALSO))
}

/// Sends videos that are ready, one after the other. Only an upload that is
/// `alone` is the progress of the whole job.
fn upload(site: Site, videos: &[PathBuf], visible: Visible, alone: bool) -> Result<()> {
    check_visible(site, visible)?;
    let place = open(site)?;
    let name = site.name();
    worker::phase(worker::Phase::Upload);
    let mut problems = Vec::new();
    let mut fates = Vec::new();
    let mut rows = Rows::new(site, visible, videos.len(), alone);
    let mut rest = videos.iter();
    for path in rest.by_ref() {
        worker::check()?;
        details::step(&format!("Uploading to {name}"));
        eprintln!("Uploading {} to {name}...", path.display());
        rows.next(path);
        // The window stops a worker that waits too long for an answer, and then
        // nobody else says that the video may be there.
        worker::send("maybe", &[&site, &worker::exact(path)]);
        let sent = one(place.as_ref(), site, path, visible, &mut rows);
        rows.end(sent.is_ok());
        match sent {
            Ok(link) => tell(site, path, &link, visible),
            Err(error) => {
                // Also when somebody stopped it, because the video is there.
                match error.downcast_ref() {
                    Some(IsThere {
                        link: Some(link), ..
                    }) => tell(site, path, link, visible),
                    Some(IsThere { link: None, .. }) => {
                        worker::send("there", &[&site, &worker::exact(path)])
                    }
                    None => {}
                }
                let fate = Fate::of(&error);
                if fate == Fate::NotThere {
                    worker::send("absent", &[&site, &worker::exact(path)]);
                }
                worker::check()?;
                let last = is_final(&error);
                let state = fate.text(site);
                problems.push(format!("{} {state}: {error:#}", path.display()));
                fates.push(fate);
                if last {
                    break;
                }
            }
        }
    }
    for path in rest {
        let fate = Fate::NotThere;
        let state = fate.text(site);
        problems.push(format!(
            "{} {state}: it was not its turn yet",
            path.display()
        ));
        fates.push(fate);
    }
    let problems = problems.join("; ");
    // Nothing is left to send.
    ensure!(
        fates.is_empty() || fates.iter().any(|&fate| fate != Fate::There),
        "{problems}"
    );
    ensure!(
        problems.is_empty(),
        "{problems}{ADVICE}\"file2video upload --to {site}{}\"{}",
        match visible {
            Visible::Public => " --privacy public",
            Visible::Unlisted => "",
        },
        if fates.contains(&Fate::Unknown) {
            ", but only when it is not there"
        } else {
            ""
        }
    );
    eprintln!("{}", afterwards(site));
    Ok(())
}

fn one(
    place: &dyn Place,
    site: Site,
    path: &Path,
    visible: Visible,
    rows: &mut Rows,
) -> Result<String> {
    let file = File::open(path).with_context(|| format!("could not read {}", path.display()))?;
    let size = file.metadata()?.len();
    let most = site.about().largest;
    ensure!(
        size <= most,
        "it has {}, and {} accepts {}; spread the file over several videos with --split {site}",
        size_text(size),
        site.name(),
        size_text(most)
    );
    place.send(path, &file, visible, rows)
}

/// What a website still does after an upload, and when the file can come back.
pub fn afterwards(site: Site) -> String {
    let name = site.name();
    if site.keeps() {
        return format!("It can take some time before a new video on {name} can be downloaded.");
    }
    format!(
        "The upload is ready, but {name} is still working on the video. That happens at {name}, also without this computer, and can take hours for a long video. The file can be restored from the link when the quality of the original can be chosen on {name}."
    )
}

fn tell(site: Site, path: &Path, link: &str, visible: Visible) {
    eprintln!(
        "{} is on {} ({visible}): {link}",
        path.display(),
        site.name()
    );
    worker::send("link", &[&site, &worker::exact(path), &link]);
    report::add(
        "uploads",
        vec![
            ("path", path.into()),
            ("website", site.to_string().into()),
            ("link", link.into()),
            ("privacy", visible.to_string().into()),
        ],
    );
}

/// The name of a video for everybody.
pub fn title(path: &Path, visible: Visible) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let title = stem.replace(char::is_control, " ");
    match title.trim() {
        // The name of the file is nobody's business then.
        _ if visible == Visible::Unlisted => "Video".to_owned(),
        "" => "Video".to_owned(),
        title => title.chars().take(100).collect(),
    }
}

/// Random letters and digits, two for every byte.
pub fn random(bytes: usize) -> Result<String> {
    let mut random = vec![0; bytes];
    getrandom::fill(&mut random).map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Where the account at a website is.
pub fn account_file(site: Site) -> PathBuf {
    crate::download::settings_dir().join(format!("{site}.json"))
}

pub fn load(site: Site) -> Option<Value> {
    let text = Zeroizing::new(fs::read_to_string(account_file(site)).ok()?);
    serde_json::from_str(&text).ok()
}

pub fn save(site: Site, account: &Value) -> Result<()> {
    let folder = crate::download::settings_dir();
    let save = || -> Result<()> {
        crate::download::make_folder(&folder)?;
        // On Linux and macOS nobody else can read a temporary file, and on
        // Windows nobody else can read this folder.
        let mut file = tempfile::NamedTempFile::new_in(&folder)?;
        file.write_all(Zeroizing::new(account.to_string()).as_bytes())?;
        file.persist(account_file(site))?;
        Ok(())
    };
    save().with_context(|| format!("could not remember the account in {}", folder.display()))
}

pub fn forget(site: Site) -> Result<()> {
    let file = account_file(site);
    match fs::remove_file(&file) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("could not remove {}", file.display()))
        }
        _ => Ok(()),
    }
}

/// The window waits for something that is ready.
pub fn account_changed(site: Site) {
    worker::send("done", &[&worker::exact(&account_file(site))]);
}

/// Asks for something secret, which the window sends like a password.
pub fn ask(question: &str) -> Result<Zeroizing<String>> {
    let typed = match worker::password() {
        Some(typed) => typed.to_owned(),
        None if io::stdin().is_terminal() => rpassword::prompt_password(question)?,
        // From another program, which is also good for scripts.
        None => {
            let mut line = String::new();
            io::stdin().read_line(&mut line)?;
            line
        }
    };
    let typed = Zeroizing::new(typed);
    Ok(Zeroizing::new(typed.trim().to_owned()))
}

/// How sending a whole file ended.
pub enum Sent {
    Answered(Answer),
    /// The connection broke halfway, so the website has nothing.
    Broken(anyhow::Error),
    /// The website may have everything, but did not say so.
    Unknown(anyhow::Error),
}

/// Sends a whole video in one request, as the form of a website does.
pub fn post_file(
    address: &str,
    fields: &[(&str, &str)],
    field: &str,
    file: &File,
    rows: &mut Rows,
) -> Result<Sent> {
    let size = file.metadata()?.len();
    let border = format!("file2video-{}", random(16)?);
    let mut start = Zeroizing::new(String::new());
    for (name, value) in fields {
        start.push_str(&format!(
            "--{border}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        ));
    }
    start.push_str(&format!(
        "--{border}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"video.mp4\"\r\nContent-Type: video/mp4\r\n\r\n"
    ));
    let end = format!("\r\n--{border}--\r\n");
    let length = (start.len() + end.len()) as u64 + size;
    rows.busy = "sending the video";
    let mut body = Form {
        start: start.as_bytes(),
        end: end.as_bytes(),
        file,
        at: 0,
        size,
        rows,
    };
    let answer = web::sender()
        .post(address)
        .header("Content-Length", length.to_string())
        .content_type(format!("multipart/form-data; boundary={border}"))
        .send(ureq::SendBody::from_reader(&mut body));
    let whole = body.end.is_empty();
    let answer = answer
        .context("the connection broke")
        .and_then(Answer::read);
    // Also when somebody just stopped it, the video can be there once the
    // website has everything.
    if answer.is_err() && !whole {
        worker::check()?;
    }
    Ok(match answer {
        Ok(answer) => Sent::Answered(answer),
        Err(error) if whole => Sent::Unknown(error),
        Err(error) => Sent::Broken(error),
    })
}

/// A form with a video in it, which is read while it is sent.
struct Form<'a> {
    start: &'a [u8],
    end: &'a [u8],
    file: &'a File,
    at: u64,
    size: u64,
    rows: &'a mut Rows,
}

impl Read for Form<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.end.is_empty() {
            return Ok(0);
        }
        worker::check()?;
        if !self.start.is_empty() {
            return self.start.read(buffer);
        }
        if self.at == self.size {
            self.rows.busy = "waiting for an answer";
            return self.end.read(buffer);
        }
        let count = (self.size - self.at).min(buffer.len() as u64).min(1 << 16);
        read_at(self.file, &mut buffer[..count as usize], self.at)?;
        self.at += count;
        self.rows.traffic += count;
        self.rows.now_and_then(self.at, self.size);
        Ok(count as usize)
    }
}

/// Waits before another attempt.
pub fn rest(pause: Duration) -> Result<()> {
    let pause = if web::is_test() { pause / 50 } else { pause };
    let until = Instant::now() + pause;
    while Instant::now() < until {
        worker::check()?;
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Does something again and again while the internet or a website is not there.
/// Only for things that do no harm when they happen twice.
pub fn again<T>(mut work: impl FnMut() -> Result<T>) -> Result<T> {
    let mut pause = Duration::from_secs(1);
    let mut tries = 0;
    loop {
        worker::check()?;
        let error = match work() {
            Ok(done) => return Ok(done),
            Err(error) => error,
        };
        worker::check()?;
        tries += 1;
        if tries == 6 || is_final(&error) {
            return Err(error);
        }
        crate::log::note(format_args!("{error:#}; trying again"));
        rest(pause)?;
        pause *= 2;
    }
}

/// What people see about the upload.
pub struct Rows {
    site: Site,
    alone: bool,
    visible: Visible,
    count: usize,
    number: usize,
    name: String,
    pub busy: &'static str,
    pub traffic: u64,
    pub problems: u32,
    started: Instant,
    shown: Instant,
    told: Instant,
    /// The traffic at some moments in the last few seconds.
    recent: VecDeque<(Instant, u64)>,
    /// How much was sent, also when that was not shown yet.
    last: (u64, u64),
    ended: bool,
}

impl Rows {
    fn new(site: Site, visible: Visible, count: usize, alone: bool) -> Self {
        let now = Instant::now();
        Self {
            site,
            alone,
            visible,
            count,
            number: 0,
            name: String::new(),
            busy: "",
            traffic: 0,
            problems: 0,
            started: now,
            shown: now,
            told: now,
            recent: VecDeque::new(),
            last: (0, 0),
            ended: false,
        }
    }

    fn next(&mut self, path: &Path) {
        self.number += 1;
        self.name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        (self.traffic, self.problems) = (0, 0);
        self.started = Instant::now();
        self.recent.clear();
        (self.last, self.ended) = ((0, 0), false);
    }

    /// The video is there, or not. Others can still be on their way.
    fn end(&mut self, good: bool) {
        self.busy = match good {
            true => "nothing, the video is there",
            false => "nothing, it did not work",
        };
        // There is no speed any more.
        self.recent.clear();
        self.ended = true;
        let (sent, size) = self.last;
        self.show(sent, size);
    }

    pub fn now_and_then(&mut self, sent: u64, size: u64) {
        self.last = (sent, size);
        if self.shown.elapsed() > Duration::from_millis(250) {
            self.show(sent, size);
        }
    }

    pub fn show(&mut self, sent: u64, size: u64) {
        self.shown = Instant::now();
        self.last = (sent, size);
        self.recent.push_back((self.shown, self.traffic));
        while self.recent.len() > 2 && self.recent[0].0.elapsed() > Duration::from_secs(5) {
            self.recent.pop_front();
        }
        let (since, before) = self.recent[0];
        let time = since.elapsed().as_secs_f64();
        let speed = (time > 0.2).then(|| details::rate(self.traffic - before, time));
        let percent = 100.0 * sent as f64 / size.max(1) as f64;
        if self.told.elapsed() > Duration::from_secs(5) && !worker::active() {
            self.told = self.shown;
            eprintln!(
                "Upload to {}: {} of {} ({percent:.1}%), {}",
                self.site.name(),
                size_text(sent),
                size_text(size),
                speed.as_deref().unwrap_or("starting")
            );
        }
        if !worker::active() {
            return;
        }
        let mut rows = vec![
            ("Busy with", self.busy.to_owned()),
            (
                "Video",
                match self.count {
                    1 => self.name.clone(),
                    count => format!("{} ({} of {count})", self.name, self.number),
                },
            ),
            (
                "Sent",
                format!("{} of {} ({percent:.1}%)", size_text(sent), size_text(size)),
            ),
        ];
        rows.extend(speed.map(|speed| ("Speed now", speed)));
        let time = self.started.elapsed();
        if sent > 0 && sent < size && !self.ended {
            let left = time.as_secs_f64() * (size - sent) as f64 / sent as f64;
            let left = human_duration(left.ceil() as u64);
            rows.push(("Time left", format!("about {left} at this speed")));
        }
        rows.push(("Time", human_duration(time.as_secs())));
        rows.push((
            "Connection",
            match self.problems {
                0 => "no problems".to_owned(),
                1 => "1 problem".to_owned(),
                many => format!("{many} problems"),
            },
        ));
        rows.push(("Who can see it", self.visible.to_string()));
        let done = worker::Sent {
            traffic: self.traffic,
            sent,
            size,
        };
        worker::tube(self.site, &done, &rows);
        if sent < size && self.alone {
            worker::progress(sent, size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    #[test]
    fn only_a_public_video_has_the_name_of_the_file() {
        let path = Path::new("/tmp/My\ttax.part1.mp4");
        assert_eq!(title(path, Visible::Unlisted), "Video");
        assert_eq!(title(path, Visible::Public), "My tax.part1");
        assert_eq!(title(Path::new("\n.mp4"), Visible::Public), "Video");
    }

    #[test]
    fn nobody_is_told_to_stop_while_another_upload_runs() {
        for &site in Site::value_variants() {
            let text = afterwards(site);
            assert!(text.contains(site.name()), "{text}");
            for advice in ["close", "turn off", "shut down"] {
                assert!(!text.contains(advice), "{text}");
            }
        }
    }

    #[test]
    fn a_video_that_may_be_there_counts_most() {
        let part = |name: &str, fate: Fate| format!("{name} {}: why", fate.text(Site::Vk));
        let there = part("a.mp4", Fate::There);
        let not = part("b.mp4", Fate::NotThere);
        let unknown = part("c.mp4", Fate::Unknown);
        for (message, fate) in [
            (format!("{unknown}; {not}{ADVICE}x"), Fate::Unknown),
            (format!("{not}; {unknown}{ADVICE}x"), Fate::Unknown),
            (format!("{there}; {not}{ADVICE}x"), Fate::NotThere),
            (there.clone(), Fate::There),
        ] {
            let (reason, found) = why_not(Site::Vk, &message).unwrap();
            assert_eq!(found, fate, "{message}");
            // Nothing about the other video gets lost.
            assert_eq!(
                reason.matches("why").count(),
                message.matches("why").count()
            );
            assert!(!reason.contains("Upload it later"));
            assert_eq!(why_not(Site::Rumble, &message), None);
        }
        // More words around it change nothing.
        let error = anyhow::Error::new(MayBeThere("look".into())).context("more");
        assert_eq!(Fate::of(&error), Fate::Unknown);
        assert_eq!(Fate::of(&anyhow::anyhow!("no")), Fate::NotThere);
    }

    #[test]
    fn a_fast_upload_ends_with_everything_sent() {
        let mut rows = Rows::new(Site::Vk, Visible::Unlisted, 2, false);
        rows.next(Path::new("a.mp4"));
        // Too soon to show, but not to remember.
        rows.now_and_then(100, 100);
        assert_eq!(rows.last, (100, 100));
        rows.end(true);
        assert!(rows.ended && rows.last == (100, 100));
        rows.next(Path::new("b.mp4"));
        assert!(!rows.ended && rows.last == (0, 0));
    }

    #[test]
    fn rumble_needs_a_clear_choice() {
        assert!(check_visible(Site::Rumble, Visible::Unlisted).is_err());
        assert!(check_visible(Site::Rumble, Visible::Public).is_ok());
        assert!(check_visible(Site::Vk, Visible::Unlisted).is_ok());
    }
}
