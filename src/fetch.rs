//! Getting a video from a link, without an account.
//!
//! Most websites have no official way for that. yt-dlp follows every change of
//! all of them, so this uses its newest version, and downloads it when it is
//! needed. For YouTube it needs Deno, which runs a script of YouTube.

use crate::download::{cache_dir, ensure_safe_cache, executable, make_folder};
use crate::processing::Waiter;
use crate::sites::{self, Browser, Link, Site};
use crate::{details, video, web, worker};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, SystemTime};

const YT_DLP: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
const DENO: &str = "https://github.com/denoland/deno/releases/latest/download";
/// How long a yt-dlp is good enough, as long as it works.
const FRESH: Duration = Duration::from_secs(3 * 24 * 3600);
/// No program is this large. Something else is wrong then.
const LARGEST: u64 = 1 << 30;

/// Whether this Linux only has the C library of Alpine.
fn is_musl() -> bool {
    let loader = |name: &str| Path::new(name).exists();
    cfg!(target_os = "linux")
        && !loader("/lib64/ld-linux-x86-64.so.2")
        && !loader("/lib/ld-linux-aarch64.so.1")
}

/// The yt-dlp for this computer.
fn yt_dlp_name() -> &'static str {
    let arm = cfg!(target_arch = "aarch64");
    if cfg!(windows) {
        if arm {
            "yt-dlp_arm64.exe"
        } else {
            "yt-dlp.exe"
        }
    } else if cfg!(target_os = "macos") {
        "yt-dlp_macos"
    } else {
        match (is_musl(), arm) {
            (false, false) => "yt-dlp_linux",
            (false, true) => "yt-dlp_linux_aarch64",
            (true, false) => "yt-dlp_musllinux",
            (true, true) => "yt-dlp_musllinux_aarch64",
        }
    }
}

/// The Deno for this computer; there is none for Alpine.
fn deno_name() -> Option<String> {
    let system = if cfg!(windows) {
        "pc-windows-msvc"
    } else if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "unknown-linux-gnu"
    };
    (!is_musl()).then(|| format!("deno-{}-{system}.zip", std::env::consts::ARCH))
}

/// Where the programs are.
pub fn tools() -> PathBuf {
    cache_dir().join("youtube")
}

/// Whether the program starts.
fn works(program: &Path) -> bool {
    let run = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    run.is_ok_and(|status| status.success())
}

/// The first SHA-256 in a text.
fn first_hash(text: &str) -> Option<String> {
    let word = text
        .split_whitespace()
        .find(|word| word.len() == 64 && word.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
    Some(word.to_ascii_lowercase())
}

/// The SHA-256 of a file, from a list.
fn hash_in(list: &str, name: &str) -> Option<String> {
    let mut lines = list.lines().map(|line| line.split_whitespace());
    lines.find_map(|mut words| {
        let hash = first_hash(words.next()?)?;
        (words.next()?.trim_start_matches('*') == name).then_some(hash)
    })
}

fn hex(hash: impl Digest) -> String {
    let bytes = hash.finalize();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn text(address: &str) -> Result<String> {
    let mut text = String::new();
    web::open(address)?
        .take(1 << 20)
        .read_to_string(&mut text)
        .with_context(|| format!("could not download {address}"))?;
    Ok(text)
}

/// Downloads a file next to where it will be, and checks it.
fn download(address: &str, hash: &str, folder: &Path) -> Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    let mut from = web::open(address)?.take(LARGEST);
    let mut sum = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        worker::check()?;
        let count = from
            .read(&mut buffer)
            .with_context(|| format!("could not download {address}"))?;
        if count == 0 {
            break;
        }
        sum.update(&buffer[..count]);
        file.write_all(&buffer[..count])
            .context("could not write a program (check free disk space)")?;
    }
    ensure!(
        hex(sum) == hash,
        "{address} did not arrive in one piece; try again"
    );
    Ok(file)
}

/// Puts a program in its place.
fn install(file: tempfile::NamedTempFile, place: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    // A program cannot start while it is open for writing.
    file.into_temp_path()
        .persist(place)
        .with_context(|| format!("could not install {}", place.display()))
}

/// The newest yt-dlp. `now` also looks for a new one when it is recent.
fn update_yt_dlp(folder: &Path, now: bool) -> Result<PathBuf> {
    let place = folder.join(executable("yt-dlp"));
    let checked = folder.join("yt-dlp.checked");
    let recent = fs::metadata(&checked)
        .and_then(|file| file.modified())
        .is_ok_and(|time| {
            SystemTime::now()
                .duration_since(time)
                .is_ok_and(|age| age < FRESH)
        });
    if recent && !now && place.exists() {
        return Ok(place);
    }
    let name = yt_dlp_name();
    let list = text(&format!("{YT_DLP}/SHA2-256SUMS"))?;
    let hash = hash_in(&list, name).with_context(|| format!("yt-dlp has no {name} any more"))?;
    let same = File::open(&place).is_ok_and(|mut file| {
        let mut sum = Sha256::new();
        std::io::copy(&mut file, &mut sum).is_ok() && hex(sum) == hash
    });
    if !same {
        eprintln!("Downloading yt-dlp, which gets videos from websites...");
        install(
            download(&format!("{YT_DLP}/{name}"), &hash, folder)?,
            &place,
        )?;
    }
    fs::write(&checked, "")?;
    Ok(place)
}

/// Deno. YouTube does not ask for new versions, so one stays until it breaks.
fn get_deno(folder: &Path) -> Result<PathBuf> {
    let place = folder.join(executable("deno"));
    if place.exists() && works(&place) {
        return Ok(place);
    }
    let name = deno_name().context("there is no Deno for this computer")?;
    let hash = text(&format!("{DENO}/{name}.sha256sum"))?;
    let hash = first_hash(&hash).context("Deno has no checksum")?;
    eprintln!("Downloading Deno, which yt-dlp needs for YouTube...");
    let archive = download(&format!("{DENO}/{name}"), &hash, folder)?;
    let mut archive = zip::ZipArchive::new(archive.reopen()?)?;
    let mut program = tempfile::NamedTempFile::new_in(folder)?;
    let mut packed = archive.by_name(&executable("deno"))?.take(LARGEST);
    std::io::copy(&mut packed, &mut program).context("could not unpack Deno")?;
    install(program, &place)?;
    ensure!(works(&place), "Deno does not start on this computer");
    Ok(place)
}

/// A program that is here already: ours, or else the one of the system.
fn known(folder: &Path, name: &str) -> Option<PathBuf> {
    let places = [folder.join(executable(name)), name.into()];
    places.into_iter().find(|place| works(place))
}

/// The program that was just looked up when it starts, or else one that does.
fn or_known(got: Result<PathBuf>, folder: &Path, name: &str) -> Result<PathBuf> {
    let got = got.and_then(|path| {
        ensure!(works(&path), "{} does not start", path.display());
        Ok(path)
    });
    got.or_else(|error| {
        worker::check()?;
        // An older one is better than nothing.
        let Some(old) = known(folder, name) else {
            return Err(error);
        };
        eprintln!("Warning: could not get the newest {name}: {error:#}");
        Ok(old)
    })
}

/// The programs that get videos.
pub struct Programs {
    yt_dlp: PathBuf,
    /// What yt-dlp should use for the script of YouTube.
    script: Option<String>,
    login: Option<Browser>,
}

impl Programs {
    /// Only YouTube needs Deno. `now` also looks for a new yt-dlp when it is
    /// recent.
    fn find(choices: &Choices, now: bool, youtube: bool) -> Result<Self> {
        let &Choices {
            may_download,
            login,
            ..
        } = choices;
        let folder = tools();
        // One that somebody chose, for example in a test.
        if let Some(yt_dlp) = std::env::var_os("FILE2VIDEO_YT_DLP") {
            return Ok(Self {
                yt_dlp: yt_dlp.into(),
                script: youtube.then(|| "node".into()),
                login,
            });
        }
        ensure_safe_cache()?;
        let known = |name: &str| known(&folder, name);
        if !may_download {
            return Ok(Self {
                yt_dlp: known("yt-dlp").context(
                    "getting a video from a link needs yt-dlp; leave out --no-download, or install it",
                )?,
                script: youtube
                    .then(|| known("deno").map_or("node".into(), |deno| script(&deno))),
                login,
            });
        }
        details::step("Getting yt-dlp, which downloads videos");
        make_folder(&folder)?;
        ensure_safe_cache()?;
        let yt_dlp = or_known(update_yt_dlp(&folder, now), &folder, "yt-dlp")?;
        if !youtube {
            return Ok(Self {
                yt_dlp,
                script: None,
                login,
            });
        }
        let deno = get_deno(&folder);
        worker::check()?;
        let script = match deno {
            Ok(deno) => script(&deno),
            Err(error) => {
                eprintln!("Warning: {error:#}. Without it, YouTube may not give its best video.");
                known("deno").map_or("node".into(), |deno| script(&deno))
            }
        };
        Ok(Self {
            yt_dlp,
            script: Some(script),
            login,
        })
    }

    /// What yt-dlp always has to know, without what it has to do.
    pub fn arguments(&self, link: &Link) -> Vec<String> {
        let mut arguments: Vec<String> = [
            "--ignore-config",
            "--no-playlist",
            "--no-colors",
            "--newline",
            "--progress",
            "--no-mtime",
        ]
        .map(str::to_owned)
        .into();
        if let Some(script) = self.script.as_ref().filter(|_| link.site == Site::YouTube) {
            arguments.push(format!("--js-runtimes={script}"));
        }
        if let Some(browser) = self.login {
            arguments.push(format!("--cookies-from-browser={browser}"));
        }
        arguments.push(format!(
            "--progress-template=download:{PROGRESS}%(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s"
        ));
        arguments
    }

    /// Runs yt-dlp for a link, and gives every line that it writes to `heard`.
    /// That says whether it should go on.
    pub fn run(
        &self,
        link: &Link,
        mut arguments: Vec<String>,
        folder: &Path,
        mut heard: impl FnMut(&str) -> bool,
    ) -> std::result::Result<Run, Failure> {
        // After this, nothing can be an option.
        arguments.extend(["--".into(), link.address.clone()]);
        let mut command = Command::new(&self.yt_dlp);
        command
            .args(arguments)
            .current_dir(folder)
            // Names can have any letter, also on Windows.
            .env("PYTHONIOENCODING", "utf-8")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::log::command(&command);
        let child = command
            .spawn()
            .with_context(|| format!("could not run {}", self.yt_dlp.display()));
        let mut child = child.map_err(Failure::Other)?;
        let (sender, lines) = channel();
        let (output, errors) = (child.stdout.take(), child.stderr.take());
        let errors = std::thread::spawn(move || {
            let mut said = Vec::new();
            for line in BufReader::new(errors.expect("stderr is piped")).split(b'\n') {
                let Ok(line) = line else { break };
                let line = String::from_utf8_lossy(&line).trim().to_owned();
                crate::log::note(format_args!("yt-dlp: {line}"));
                said.push(line);
            }
            said
        });
        std::thread::spawn(move || {
            for line in BufReader::new(output.expect("stdout is piped")).split(b'\n') {
                let Ok(line) = line else { break };
                if sender
                    .send(String::from_utf8_lossy(&line).trim().to_owned())
                    .is_err()
                {
                    break;
                }
            }
        });
        loop {
            if let Err(error) = worker::check() {
                // It continues here the next time.
                stop(&mut child);
                return Err(Failure::Final(error.into()));
            }
            let line = match lines.recv_timeout(Duration::from_millis(200)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if !heard(&line) {
                stop(&mut child);
                return Ok(Run {
                    worked: true,
                    said: Vec::new(),
                });
            }
        }
        let worked = child.wait().is_ok_and(|status| status.success());
        let said = errors.join().unwrap_or_default();
        Ok(Run { worked, said })
    }
}

/// How yt-dlp ended.
pub struct Run {
    /// Also when it was told to stop.
    pub worked: bool,
    /// Its messages.
    pub said: Vec<String>,
}

/// How somebody wants to get videos.
pub struct Choices {
    /// Whether programs may be downloaded.
    pub may_download: bool,
    /// The browser with a login for the website.
    pub login: Option<Browser>,
    /// Reads the small versions of a video that YouTube is still working on.
    /// Without it, this does not wait for the large one.
    pub wait: Option<video::Tools>,
}

fn script(deno: &Path) -> String {
    format!("deno:{}", deno.display())
}

/// Videos that were downloaded for this job.
pub struct Downloads {
    files: Vec<(Site, PathBuf)>,
}

impl Downloads {
    /// Replaces every link by a video in `folder`. That video stays when the
    /// job fails, because getting it can take hours.
    pub fn get(inputs: &mut [PathBuf], folder: &Path, choices: &Choices) -> Result<Option<Self>> {
        let links = inputs
            .iter_mut()
            .filter(|input| input.to_str().is_some_and(sites::is_address));
        // Before the work.
        let mut links = links
            .map(|input| Ok((Link::parse(input.to_str().unwrap_or_default())?, input)))
            .collect::<Result<Vec<_>>>()?;
        if links.is_empty() {
            return Ok(None);
        }
        ensure!(
            folder.is_dir(),
            "the folder {} does not exist",
            folder.display()
        );
        let youtube = links.iter().any(|(link, _)| link.site == Site::YouTube);
        let mut programs = Programs::find(choices, false, youtube)?;
        let mut files: Vec<(Site, PathBuf)> = Vec::new();
        let count = links.len();
        for (index, (link, input)) in links.iter_mut().enumerate() {
            let number = match count {
                1 => String::new(),
                _ => format!(" {} of {count}", index + 1),
            };
            let site = link.site.name();
            let mut wait = choices.wait.as_ref();
            wait = wait.filter(|_| link.site == Site::YouTube);
            let mut get = |programs: &Programs| {
                if let Some(tools) = wait {
                    let waiter = Waiter {
                        programs,
                        link,
                        tools,
                    };
                    // Another try does not have to wait again.
                    if waiter.wait()? {
                        wait = None;
                    }
                }
                details::step(&format!("Downloading video{number} from {site}"));
                eprintln!("Downloading video{number} from {}...", link.address);
                get(programs, link, folder)
            };
            let found = match get(&programs) {
                Ok(found) => found,
                Err(Failure::Final(error)) => return Err(error),
                Err(Failure::Other(error)) => {
                    if !choices.may_download {
                        return Err(error);
                    }
                    // Websites often change something, and then there is a new
                    // yt-dlp soon.
                    eprintln!("{error:#}\nTrying again with the newest yt-dlp...");
                    programs = Programs::find(choices, true, youtube)?;
                    get(&programs).map_err(Failure::into_error)?
                }
            };
            **input = found.clone();
            if !files.iter().any(|(_, file)| *file == found) {
                files.push((link.site, found));
            }
        }
        Ok(Some(Self { files }))
    }

    /// Everything worked, so the videos can go.
    pub fn remove(self) {
        for (_, file) in self.files {
            if let Err(error) = fs::remove_file(&file) {
                eprintln!("Warning: could not remove {}: {error}", file.display());
            }
        }
    }

    /// Says what somebody can do after a problem.
    pub fn explain(&self) {
        for (site, file) in &self.files {
            let name = site.name();
            let advice = if site.keeps() {
                format!(
                    "{name} gives back the video as it was, but not always at once: then it is a smaller version, which only a video for websites survives."
                )
            } else {
                format!(
                    "If {name} is still working on a new video, it only has small versions of it: wait until the quality of the original can be chosen on {name}, and try again.{}",
                    match site.knows_visitors() {
                        true =>
                            " It may also only show the full quality to people who are logged in: see --login-from.",
                        false => "",
                    }
                )
            };
            eprintln!(
                "The downloaded video stays in {}, so that another try is quick. {advice}",
                file.display()
            );
        }
    }
}

/// Why there is no video.
pub enum Failure {
    /// Another yt-dlp will not help.
    Final(anyhow::Error),
    Other(anyhow::Error),
}

impl Failure {
    pub fn into_error(self) -> anyhow::Error {
        match self {
            Self::Final(error) | Self::Other(error) => error,
        }
    }
}

/// Lines of yt-dlp that are for us start with these.
pub const PROGRESS: &str = "@progress ";
const READY: &str = "@ready ";

/// What yt-dlp has to do for this video.
fn arguments(programs: &Programs, link: &Link) -> Vec<String> {
    let mut arguments = programs.arguments(link);
    arguments.extend(
        [
            "--no-simulate",
            "--retries=20",
            "--fragment-retries=20",
            "--concurrent-fragments=4",
            // Otherwise a video with a hole looks ready, and the next try uses
            // it again.
            "--abort-on-unavailable-fragments",
            // What was uploaded, if the website gives that: Odysee does.
            // Otherwise only the pictures matter. A video in VP9 came back from
            // YouTube without a single error, so that goes before others of the
            // same size.
            "--format=original/bv/b",
            "--format-sort=res,fps,vcodec:vp9",
        ]
        .map(str::to_owned),
    );
    arguments.push(format!(
        "--print=after_move:{READY}%(width)sx%(height)s %(vcodec)s %(filepath)s"
    ));
    // Another version gets another name, so that a job that failed with a
    // small one does not use it again.
    arguments.push("--output=file2video-%(id)s-%(height)sp-%(format_id)s.%(ext)s".into());
    arguments
}

/// Ends yt-dlp. It is a program in a program, and only the outer one is ours,
/// so it gets a moment to stop the other.
fn stop(child: &mut Child) {
    #[cfg(unix)]
    {
        // SAFETY: the process is ours, and nobody waited for it yet.
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
        for _ in 0..30 {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Downloads one video.
fn get(programs: &Programs, link: &Link, folder: &Path) -> std::result::Result<PathBuf, Failure> {
    let site = link.site.name();
    let mut ready = None;
    let mut told = std::time::Instant::now();
    let run = programs.run(link, arguments(programs, link), folder, |line| {
        if let Some((done, all)) = line.strip_prefix(PROGRESS).and_then(progress) {
            if all > 1 {
                worker::progress(done.min(all - 1), all);
            }
            worker::ready(done);
            if !worker::active() && told.elapsed() > Duration::from_secs(5) {
                told = std::time::Instant::now();
                let size = crate::video::size_text;
                eprintln!("Download: {} of {}", size(done), size(all));
            }
        } else if let Some(line) = line.strip_prefix(READY) {
            ready = Some(line.to_owned());
        } else {
            crate::log::note(format_args!("yt-dlp: {line}"));
        }
        true
    })?;
    let found = ready.as_deref().and_then(|line| {
        let mut words = line.splitn(3, ' ');
        Some((words.next()?, words.next()?, words.next()?))
    });
    if let Some((size, codec, file)) = found
        && run.worked
    {
        let file = folder.join(file);
        if file.is_file() {
            // Not every website tells.
            let about = format!("{size} ({codec})").replace("NAxNA", "an unknown size");
            let about = about.replace(" (NA)", "");
            eprintln!("{site} gave a video of {about}.");
            return Ok(file);
        }
    }
    Err(problem(&run.said, link.site))
}

/// The bytes that are here, and all of them.
pub fn progress(line: &str) -> Option<(u64, u64)> {
    let mut numbers = line
        .split(' ')
        .map(|number| number.parse::<f64>().ok().map(|number| number as u64));
    let done = numbers.next()??;
    let (all, guess) = (numbers.next()?, numbers.next()?);
    Some((done, all.or(guess).unwrap_or(0)))
}

/// What went wrong, from the messages of yt-dlp.
pub fn problem(said: &[String], site: Site) -> Failure {
    let name = site.name();
    let error = said
        .iter()
        .rev()
        .find_map(|line| line.strip_prefix("ERROR: "))
        .or(said.last().map(String::as_str))
        .unwrap_or("yt-dlp stopped without a reason");
    let has = |text: &str| error.contains(text);
    if has("Private video") {
        return Failure::Final(anyhow::anyhow!(
            "this video is private, so {name} only gives it to its owner; make it unlisted on {name}, or download it there yourself and choose the file"
        ));
    }
    if has("Video unavailable") || has("has been removed") {
        return Failure::Final(anyhow::anyhow!(
            "this video is not on {name}, or not any more ({error})"
        ));
    }
    if has("cookies from") || has("cookies database") || has("DPAPI") {
        return Failure::Final(anyhow::anyhow!(
            "could not use the login of that browser; it works best with Firefox, or close the browser first ({error})"
        ));
    }
    // YouTube also says "Sign in", when it only wants to see no robots.
    if site.knows_visitors()
        && (has("logged in") || has("log in") || has("login") || has("authentic"))
    {
        return Failure::Final(anyhow::anyhow!(
            "{name} only gives this video to people who are logged in; log in there with your browser, and choose that browser here (--login-from firefox, for example) ({error})"
        ));
    }
    if has("confirm you") && has("not a bot") {
        return Failure::Other(anyhow::anyhow!(
            "{name} wants to be sure that you are a person, and does not give the video to a program now; try again later, or download it yourself and choose the file"
        ));
    }
    Failure::Other(anyhow::anyhow!("could not download the video: {error}"))
}

/// Where a video goes when the job itself writes nothing.
pub fn waiting_room() -> Result<PathBuf> {
    let folder = tools().join("videos");
    if let Err(error) = make_folder(&folder) {
        bail!("could not make the folder {}: {error}", folder.display());
    }
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_are_found() {
        let hash = "57fb976d662123be366065e364f0f4a8924007c2988c7b1ca3b309201333cc7a";
        let list = format!(
            "{}  yt-dlp\n{hash}  yt-dlp_linux\n{}  yt-dlp_linux.zip\n",
            "0".repeat(64),
            "1".repeat(64)
        );
        assert_eq!(hash_in(&list, "yt-dlp_linux").as_deref(), Some(hash));
        assert_eq!(hash_in(&list, "yt-dlp_lin"), None);
        // Deno has another kind of list for Windows.
        let windows = format!(
            "\r\nAlgorithm : SHA256\r\nHash      : {}\r\nPath      : C:\\a\\deno.zip\r\n",
            hash.to_uppercase()
        );
        assert_eq!(first_hash(&windows).as_deref(), Some(hash));
        assert_eq!(first_hash("not found"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_broken_program_does_not_hide_one_that_works() {
        let temp = tempfile::tempdir().unwrap();
        // This one knows --version everywhere; the ls of macOS does not.
        fs::write(temp.path().join("bash"), "broken").unwrap();
        assert_eq!(known(temp.path(), "bash"), Some("bash".into()));
        crate::common::make_script(&temp.path().join("bash"), "#!/bin/sh\n");
        assert_eq!(known(temp.path(), "bash"), Some(temp.path().join("bash")));
        assert_eq!(known(temp.path(), "file2video-no-such-program"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_does_not_start_is_not_used() {
        let temp = tempfile::tempdir().unwrap();
        let ours = temp.path().join("bash");
        fs::write(&ours, "broken").unwrap();
        let get = |name: &str| or_known(Ok(ours.clone()), temp.path(), name);
        assert_eq!(get("bash").unwrap(), PathBuf::from("bash"));
        let none = get("file2video-no-such-program").unwrap_err();
        assert!(none.to_string().contains("does not start"), "{none}");
        crate::common::make_script(&ours, "#!/bin/sh\n");
        assert_eq!(get("bash").unwrap(), ours);
    }

    #[test]
    fn progress_is_understood() {
        assert_eq!(progress("1024 4096 NA"), Some((1024, 4096)));
        assert_eq!(progress("1024 NA 4096.7"), Some((1024, 4096)));
        assert_eq!(progress("1024 NA NA"), Some((1024, 0)));
        assert_eq!(progress("NA NA NA"), None);
    }

    #[test]
    fn some_problems_need_no_other_version() {
        let from = |site, text: &str| problem(&["WARNING: x".into(), text.to_owned()], site);
        let said = |text: &str| from(Site::YouTube, text);
        let private = said("ERROR: [youtube] abc: Private video. Sign in if");
        assert!(matches!(private, Failure::Final(_)));
        let other = said("ERROR: unable to download video data: HTTP Error 403: Forbidden");
        assert!(matches!(other, Failure::Other(_)));
        assert!(other.into_error().to_string().contains("403"));
        let login = "ERROR: [niconico] sm1: Login is required to access this";
        let login = "ERROR: Use --cookies for the authentication. ".to_owned() + login;
        let login = from(Site::Niconico, &login);
        assert!(matches!(&login, Failure::Final(_)));
        let text = login.into_error().to_string();
        assert!(text.contains("Niconico only gives"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_cannot_become_an_option() {
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("yt-dlp");
        crate::common::make_script(&program, "#!/bin/sh\nfor one; do echo \"$one\"; done\n");
        let programs = Programs {
            yt_dlp: program,
            script: Some("node".into()),
            login: None,
        };
        let link = Link::parse("https://youtu.be/-----------").unwrap();
        let mut got = Vec::new();
        let run = programs.run(&link, arguments(&programs, &link), temp.path(), |line| {
            got.push(line.to_owned());
            true
        });
        assert!(run.is_ok_and(|run| run.worked));
        let [.., end, address] = &got[..] else {
            panic!("{got:?}")
        };
        assert!(end == "--" && address.starts_with("https://"), "{got:?}");
    }

    #[test]
    fn only_youtube_needs_a_script_and_only_a_choice_uses_a_login() {
        let asked = |link: &str, login| {
            let programs = Programs {
                yt_dlp: "yt-dlp".into(),
                script: Some("node".into()),
                login,
            };
            let arguments = arguments(&programs, &Link::parse(link).unwrap());
            let has = |start: &str| arguments.iter().any(|text| text.starts_with(start));
            (has("--js-runtimes"), has("--cookies-from-browser=firefox"))
        };
        assert_eq!(asked("https://youtu.be/abcdefghijk", None), (true, false));
        let link = "https://nico.ms/sm9";
        assert_eq!(asked(link, None), (false, false));
        assert_eq!(asked(link, Some(Browser::Firefox)), (false, true));
    }
}
