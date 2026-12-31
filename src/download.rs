use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

type Source = (&'static str, &'static str);

const WIN64: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";
const LINUX64: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz";
const LINUX_ARM64: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linuxarm64-gpl.tar.xz";
const MACOS_FFMPEG: &str = "https://evermeet.cx/ffmpeg/getrelease/ffmpeg/zip";
const MACOS_FFPROBE: &str = "https://evermeet.cx/ffmpeg/getrelease/ffprobe/zip";

pub const HARDWARE_ENCODERS: [&str; 5] = [
    "h264_amf",
    "h264_nvenc",
    "h264_qsv",
    "h264_vaapi",
    "h264_videotoolbox",
];

// Returns the cached downloaded full build when one already exists, without
// downloading anything (used by commands that must not touch the network).
pub fn cached() -> Option<PathBuf> {
    ensure_safe_cache().ok()?;
    let ffmpeg = cache_dir().join(executable("ffmpeg"));
    (fs::metadata(&ffmpeg).is_ok() && ffmpeg_works(&ffmpeg)).then_some(ffmpeg)
}

type Answers = HashMap<(PathBuf, &'static str), Arc<str>>;

fn answers() -> MutexGuard<'static, Answers> {
    static ANSWERS: LazyLock<Mutex<Answers>> = LazyLock::new(Default::default);
    ANSWERS.lock().unwrap_or_else(|error| error.into_inner())
}

/// Asks again from now on: a package manager may have replaced FFmpeg.
#[cfg(target_os = "linux")]
pub fn forget() {
    answers().clear();
}

/// The output of an informational FFmpeg option such as `-version`. Every
/// call used to start FFmpeg again (~40 ms each, several times per run), so
/// successful answers are remembered; failures are retried because the binary
/// may be installed in the meantime.
pub fn query(ffmpeg: &Path, option: &'static str) -> Result<Arc<str>> {
    let key = (ffmpeg.to_owned(), option);
    if let Some(known) = answers().get(&key) {
        return Ok(Arc::clone(known));
    }
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", option])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .with_context(|| format!("could not run {}", ffmpeg.display()))?;
    ensure!(
        out.status.success(),
        "FFmpeg {option} failed ({})",
        out.status
    );
    let text: Arc<str> = String::from_utf8_lossy(&out.stdout).into();
    answers().insert(key, Arc::clone(&text));
    Ok(text)
}

pub fn ffmpeg_works(path: &Path) -> bool {
    query(path, "-version").is_ok()
}

pub fn has_hardware_encoders(path: &Path) -> bool {
    query(path, "-encoders").is_ok_and(|list| {
        HARDWARE_ENCODERS
            .iter()
            .any(|name| list.split_whitespace().any(|word| word == *name))
    })
}

/// Whether this FFmpeg can do everything. Some distributions leave out
/// libx264 or ship FFmpeg without ffprobe. That one is next to it, unless
/// somebody chose another.
pub fn is_complete(ffmpeg: &Path, ffprobe: Option<&Path>, needs_gpu: bool) -> bool {
    let ffprobe = ffprobe.map_or_else(
        || ffmpeg.with_file_name(executable("ffprobe")),
        Path::to_owned,
    );
    // Each of these takes a while to start, and all answers are remembered.
    std::thread::scope(|scope| {
        scope.spawn(|| query(ffmpeg, "-version"));
        scope.spawn(|| query(&ffprobe, "-version"));
        let _ = query(ffmpeg, "-encoders");
    });
    let has_x264 = query(ffmpeg, "-encoders")
        .is_ok_and(|list| list.split_whitespace().any(|word| word == "libx264"));
    has_x264 && ffmpeg_works(&ffprobe) && (!needs_gpu || knows_the_gpus(ffmpeg))
}

/// Whether the FFmpeg inside this program can use the GPUs in this computer.
/// On Linux it knows only those of NVIDIA: the others need libraries that it
/// cannot bring along.
pub fn bundle_knows_the_gpus(ffmpeg: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        let needed = crate::driver::encoders();
        needed.is_empty()
            || query(ffmpeg, "-encoders").is_ok_and(|list| {
                needed
                    .iter()
                    .all(|name| list.split_whitespace().any(|word| word == *name))
            })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ffmpeg;
        true
    }
}

/// Has an encoder for every GPU in this computer.
fn knows_the_gpus(ffmpeg: &Path) -> bool {
    // Asking Windows for the GPUs is slow and changes nothing: only the
    // builds of Linux distributions have some of the encoders.
    #[cfg(target_os = "linux")]
    {
        let needed = crate::driver::encoders();
        if !needed.is_empty() {
            return query(ffmpeg, "-encoders").is_ok_and(|list| {
                needed
                    .iter()
                    .all(|name| list.split_whitespace().any(|word| word == *name))
            });
        }
    }
    has_hardware_encoders(ffmpeg)
}

// Download a full FFmpeg build (ffmpeg + ffprobe, with every hardware H.264
// encoder compiled in) into a per-user cache directory. Reuses a previous
// download when present.
pub fn install() -> Result<PathBuf> {
    let cache = cache_dir();
    let ffmpeg = cache.join(executable("ffmpeg"));
    let ffprobe = cache.join(executable("ffprobe"));
    ensure_safe_cache()?;
    if is_installed(&ffmpeg, &ffprobe) {
        return Ok(ffmpeg);
    }
    eprintln!(
        "FFmpeg was not found or lacks GPU encoders; downloading a full build to {}.",
        cache.display()
    );
    #[cfg(target_os = "linux")]
    {
        use crate::linux::{Need, has_program, offer, runs_downloads};
        ensure!(
            runs_downloads(),
            "the FFmpeg download does not run on this system"
        );
        let can_fetch = has_program("curl") || has_program("wget");
        if !(can_fetch && has_program("tar") && has_program("xz")) {
            offer(
                &Need::Download,
                "Downloading FFmpeg needs curl, tar and xz.",
            );
        }
    }
    make_folder(&cache).with_context(|| {
        format!(
            "could not create the FFmpeg cache directory {}",
            cache.display()
        )
    })?;
    let staging = tempfile::TempDir::new_in(&cache)
        .context("could not create a download directory in the FFmpeg cache")?;
    let extract = staging.path().join("extract");
    fs::create_dir(&extract)?;
    for (url, name) in sources() {
        let archive = staging.path().join(name);
        fetch(url, &archive)?;
        unpack(&archive, &extract)?;
        let _ = fs::remove_file(&archive);
    }
    let found = ["ffmpeg", "ffprobe"].map(|name| find_binary(&extract, &executable(name)));
    let [new_ffmpeg, new_ffprobe] = found;
    let (new_ffmpeg, new_ffprobe) = (new_ffmpeg?, new_ffprobe?);
    // Other commands look for ffmpeg, so that one comes last.
    publish(&new_ffprobe, &ffprobe)?;
    publish(&new_ffmpeg, &ffmpeg)?;
    ensure!(
        is_installed(&ffmpeg, &ffprobe),
        "the downloaded FFmpeg binary does not run"
    );
    eprintln!("Installed FFmpeg in {}.", cache.display());
    Ok(ffmpeg)
}

/// An installation that was stopped halfway does not count.
fn is_installed(ffmpeg: &Path, ffprobe: &Path) -> bool {
    [ffmpeg, ffprobe]
        .iter()
        .all(|path| fs::metadata(path).is_ok() && ffmpeg_works(path))
}

fn fetch(url: &str, destination: &Path) -> Result<()> {
    let quiet = crate::worker::active();
    let mut curl = Command::new("curl");
    if quiet {
        curl.arg("-sS");
    }
    curl.args(["-fL", "--connect-timeout", "15", "--retry", "3", "-o"])
        .arg(destination)
        .arg(url)
        .stdin(Stdio::null());
    crate::log::command(&curl);
    // Many small Linux systems have only wget.
    let mut child = curl
        .spawn()
        .or_else(|_| {
            let mut wget = Command::new("wget");
            if quiet {
                wget.arg("-q");
            }
            wget.arg("-O")
                .arg(destination)
                .arg(url)
                .stdin(Stdio::null())
                .spawn()
        })
        .context("downloading FFmpeg needs curl or wget")?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if let Err(error) = crate::worker::check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.into());
        }
        let bytes = fs::metadata(destination).map_or(0, |file| file.len());
        crate::worker::send("download", &[&bytes]);
        std::thread::sleep(std::time::Duration::from_millis(250));
    };
    ensure!(status.success(), "could not download {url}");
    Ok(())
}

fn unpack(archive: &Path, into: &Path) -> Result<()> {
    let status = Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .status()
        .context("unpacking FFmpeg needs tar; unpack the build manually (see README)")?;
    ensure!(status.success(), "could not unpack {}", archive.display());
    Ok(())
}

fn publish(source: &Path, destination: &Path) -> Result<()> {
    let _ = fs::remove_file(destination);
    if fs::rename(source, destination).is_ok() {
        return Ok(());
    }
    fs::copy(source, destination)
        .with_context(|| format!("could not install {}", destination.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(destination, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn find_binary(root: &Path, name: &str) -> Result<PathBuf> {
    let mut found = None;
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in
            fs::read_dir(&dir).with_context(|| format!("could not read {}", dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                if pending.len() < 256 {
                    pending.push(path);
                }
            } else if found.is_none() && entry.file_name() == name {
                found = Some(path);
            }
        }
    }
    found.with_context(|| format!("no {name} binary found in the downloaded archives"))
}

/// Where downloads are kept. Programs in it also start from other folders, so
/// this never depends on the current one.
pub fn cache_dir() -> PathBuf {
    let place = cache_place();
    std::path::absolute(&place).unwrap_or(place)
}

/// Where the cache is when nothing says where it should be.
fn shared_place() -> PathBuf {
    std::env::temp_dir().join("file2video")
}

/// Fails when somebody else can put programs in the cache. Without a home, it
/// is in a folder of everybody, where others can make it first. Any other
/// place is the choice of the user.
pub fn ensure_safe_cache() -> Result<()> {
    if cache_place() == shared_place() {
        ensure_ours(&cache_dir())?;
    }
    Ok(())
}

#[cfg(unix)]
fn ensure_ours(folder: &Path) -> Result<()> {
    // First, or somebody else can still make it after this looked.
    make_folder(folder).with_context(|| format!("could not make {}", folder.display()))?;
    crate::disk::ensure_no_link(folder)?;
    crate::disk::ensure_only_we_change(folder, false)
}

/// Windows has a temporary folder for every user.
#[cfg(not(unix))]
fn ensure_ours(_: &Path) -> Result<()> {
    Ok(())
}

fn cache_place() -> PathBuf {
    if let Some(dir) = std::env::var_os("FILE2VIDEO_CACHE") {
        return PathBuf::from(dir);
    }
    if cfg!(windows) {
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(base).join("file2video");
        }
    } else {
        let base = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")));
        if let Some(base) = base {
            return base.join("file2video");
        }
    }
    shared_place()
}

/// Makes a folder of the cache. Also where new folders are open to a group,
/// nobody else may replace what is in it.
pub fn make_folder(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o755);
    builder.create(path)
}

pub fn executable(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

fn sources() -> &'static [Source] {
    if cfg!(windows) {
        &[(WIN64, "ffmpeg-win64-gpl.zip")]
    } else if cfg!(target_os = "macos") {
        &[(MACOS_FFMPEG, "ffmpeg.zip"), (MACOS_FFPROBE, "ffprobe.zip")]
    } else if cfg!(target_arch = "aarch64") {
        &[(LINUX_ARM64, "ffmpeg-linux-arm64-gpl.tar.xz")]
    } else {
        &[(LINUX64, "ffmpeg-linux64-gpl.tar.xz")]
    }
}

/// Where accounts are remembered: not in the cache, which somebody may
/// clean up.
pub fn settings_dir() -> PathBuf {
    if let Some(folder) = std::env::var_os("FILE2VIDEO_SETTINGS") {
        return folder.into();
    }
    let variable = |name: &str| {
        let value = std::env::var_os(name).filter(|value| !value.is_empty());
        value.map(PathBuf::from)
    };
    let home = |path: &str| variable("HOME").map(|home| home.join(path));
    let base = if cfg!(windows) {
        variable("APPDATA")
    } else if cfg!(target_os = "macos") {
        home("Library/Application Support")
    } else {
        variable("XDG_CONFIG_HOME").or_else(|| home(".config"))
    };
    base.map_or_else(cache_dir, |base| base.join("file2video"))
}

#[cfg(test)]
mod tests {
    use super::{cache_dir, executable, sources};

    #[test]
    fn sources_are_well_formed_and_unique() {
        let list = sources();
        assert!(!list.is_empty());
        for (url, name) in list {
            assert!(url.starts_with("https://"), "{url}");
            assert!(url.contains("ffmpeg"), "{url}");
            assert!(!name.is_empty() && !name.starts_with('.'), "{name}");
            assert!(!list.iter().any(|(u, n)| n == name && *u != *url));
        }
    }

    #[cfg(unix)]
    #[test]
    fn half_an_installation_does_not_count() {
        let temp = tempfile::tempdir().unwrap();
        let paths = ["ffmpeg", "ffprobe"].map(|name| temp.path().join(name));
        for (path, complete) in paths.iter().zip([false, true]) {
            crate::common::make_script(path, "#!/bin/sh\necho version\n");
            assert_eq!(super::is_installed(&paths[0], &paths[1]), complete);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_chosen_ffprobe_counts() {
        let temp = tempfile::tempdir().unwrap();
        let [ffmpeg, other] = ["ffmpeg", "other"].map(|name| temp.path().join(name));
        for path in [&ffmpeg, &other] {
            crate::common::make_script(path, "#!/bin/sh\necho libx264\n");
        }
        assert!(super::is_complete(&ffmpeg, Some(&other), false));
        assert!(!super::is_complete(&ffmpeg, None, false));
    }

    #[cfg(unix)]
    #[test]
    fn programs_only_start_from_a_folder_of_our_own() {
        use super::ensure_ours;
        use std::fs;
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("file2video");
        // Nobody else can make it any more after this.
        ensure_ours(&folder).unwrap();
        assert!(folder.is_dir());
        let open = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode));
        open(0o755).unwrap();
        ensure_ours(&folder).unwrap();
        open(0o777).unwrap();
        assert!(ensure_ours(&folder).is_err());
        open(0o755).unwrap();
        let link = temp.path().join("link");
        symlink(&folder, &link).unwrap();
        assert!(ensure_ours(&link).is_err());
        fs::remove_dir(&folder).unwrap();
        assert!(ensure_ours(&link).is_err());
    }

    #[test]
    fn cache_dir_honors_override() {
        unsafe {
            std::env::set_var("FILE2VIDEO_CACHE", "/tmp/file2video-test-cache");
        }
        assert_eq!(
            cache_dir(),
            std::path::absolute("/tmp/file2video-test-cache").unwrap()
        );
        // Programs in it start from other folders.
        unsafe {
            std::env::set_var("FILE2VIDEO_CACHE", "some-cache");
        }
        assert_eq!(
            cache_dir(),
            std::env::current_dir().unwrap().join("some-cache")
        );
        unsafe {
            std::env::remove_var("FILE2VIDEO_CACHE");
        }
    }

    #[test]
    fn executable_names_match_platform() {
        #[allow(unexpected_cfgs)]
        let uses_exe = cfg!(windows);
        let name = executable("ffmpeg");
        assert_eq!(name.ends_with(".exe"), uses_exe);
    }
}
