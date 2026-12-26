//! Makes sure every real GPU can encode: finds out which ones cannot, why,
//! and offers to install the driver that is missing. Nothing is installed
//! without permission.

// Apple's drivers come with macOS, so little of this is used there.
#![cfg_attr(target_os = "macos", allow(dead_code))]

use crate::video::{Gpu, Tools};
use std::fs;
use std::path::PathBuf;

const NVIDIA: u16 = 0x10de;
const AMD: u16 = 0x1002;
const INTEL: u16 = 0x8086;

/// A physical GPU, as the operating system sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub vendor: u16,
    pub device: u16,
    pub name: String,
    /// Linux: the bound kernel driver. Windows: the driver version.
    pub driver: Option<String>,
    /// Linux: the device file for encoding, such as /dev/dri/renderD128.
    pub node: Option<PathBuf>,
    pub discrete: bool,
    /// Windows: the driver's date, as yyyy-MM-dd.
    pub date: String,
}

impl Card {
    fn backend(&self) -> Gpu {
        match self.vendor {
            NVIDIA => Gpu::Nvenc,
            _ if cfg!(target_os = "linux") => Gpu::Vaapi,
            AMD => Gpu::Amf,
            _ => Gpu::Qsv,
        }
    }

    /// The driver and its version.
    pub fn driver_text(&self) -> Option<String> {
        let driver = self.driver.clone()?;
        if !cfg!(target_os = "linux") {
            return Some(match &*self.date {
                "" => driver,
                date => format!("{driver} ({date})"),
            });
        }
        // NVIDIA's driver has its own version, the others belong to Linux.
        let version = |path: &str| {
            let text = fs::read_to_string(path).ok()?;
            Some(text.trim().to_owned())
        };
        Some(
            match version(&format!("/sys/module/{driver}/version"))
                .or_else(|| Some(format!("Linux {}", version("/proc/sys/kernel/osrelease")?)))
            {
                Some(version) => format!("{driver} ({version})"),
                None => driver,
            },
        )
    }

    fn key(&self) -> String {
        format!("{:04x}:{:04x}", self.vendor, self.device)
    }
}

/// Checks the drivers and offers to install what is missing. `insist` is for
/// people who ask for it: it reports every GPU and asks again after a no.
/// Without `look` it only reports. Returns whether something was installed.
pub fn improve(tools: &Tools, insist: bool, look: bool) -> bool {
    let cards = cards();
    if cards.is_empty() {
        if insist {
            eprintln!(
                "{}",
                if cfg!(target_os = "macos") {
                    "macOS brings its own video driver, so there is nothing to install."
                } else {
                    "No AMD, Intel or NVIDIA GPU was found; videos are encoded on the CPU."
                }
            );
        }
        return false;
    }
    let mut installed = false;
    for card in &cards {
        crate::log::note(format_args!("GPU found: {card:?}"));
        let outcome = tools.try_card(card.backend(), card.node.as_deref());
        if insist {
            match &outcome {
                Ok(()) => eprintln!("{}: ready to encode videos.", card.name),
                Err(reason) => eprintln!("{}: cannot encode videos: {reason}", card.name),
            }
        }
        installed |= look && platform::improve(card, outcome.err().as_deref(), insist);
    }
    if installed {
        crate::video::forget_trials();
    }
    installed
}

fn declined_file() -> PathBuf {
    crate::download::cache_dir().join("declined-drivers.txt")
}

/// The user already said no to exactly this.
fn was_declined(offer: &str) -> bool {
    fs::read_to_string(declined_file()).is_ok_and(|text| text.lines().any(|line| line == offer))
}

fn remember_declined(offer: &str) {
    if was_declined(offer) {
        return;
    }
    let file = declined_file();
    let text = fs::read_to_string(&file).unwrap_or_default();
    let _ = file.parent().map(crate::download::make_folder);
    let _ = fs::write(&file, format!("{text}{offer}\n"));
    eprintln!(
        "file2video will not ask this again; run \"file2video drivers\" to change your mind."
    );
}

pub fn cards() -> Vec<Card> {
    platform::cards()
}

/// The GPU that `gpu` encodes on.
pub fn card_for(gpu: Gpu) -> Option<Card> {
    cards().into_iter().find(|card| match gpu {
        Gpu::Nvenc => card.vendor == NVIDIA,
        Gpu::Amf => card.vendor == AMD,
        Gpu::Qsv => card.vendor == INTEL,
        Gpu::Vaapi => card.node.as_deref() == Some(&*crate::video::vaapi_node()),
        _ => false,
    })
}

/// The FFmpeg encoders the GPUs in this computer need.
#[cfg(target_os = "linux")]
pub fn encoders() -> Vec<&'static str> {
    cards()
        .iter()
        .map(|card| card.backend().encoder_name())
        .collect()
}

#[cfg(target_os = "linux")]
pub use platform::render_nodes;

/// What decides which encoders work, for the calibration fingerprint.
pub fn state() -> Option<String> {
    platform::state()
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use crate::linux::{self, Need, Offer};
    use std::path::Path;

    fn read(path: PathBuf) -> Option<String> {
        fs::read_to_string(path)
            .ok()
            .map(|text| text.trim().to_owned())
    }

    pub fn cards() -> Vec<Card> {
        cards_in(Path::new("/sys/bus/pci/devices"))
    }

    pub(super) fn cards_in(devices: &Path) -> Vec<Card> {
        let Ok(entries) = fs::read_dir(devices) else {
            return Vec::new();
        };
        let hex = |path: PathBuf| {
            let text = read(path)?;
            u32::from_str_radix(text.trim_start_matches("0x"), 16).ok()
        };
        let ids = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"]
            .into_iter()
            .find_map(|path| fs::read(path).ok())
            .map(|text| String::from_utf8_lossy(&text).into_owned())
            .unwrap_or_default();
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        let mut cards: Vec<Card> = paths
            .into_iter()
            .filter_map(|path| {
                // Class 03 is a display controller.
                if hex(path.join("class"))? >> 16 != 3 {
                    return None;
                }
                let vendor = hex(path.join("vendor"))? as u16;
                let device = hex(path.join("device"))? as u16;
                let maker = match vendor {
                    NVIDIA => "NVIDIA",
                    AMD => "AMD",
                    INTEL => "Intel",
                    _ => return None,
                };
                let node = fs::read_dir(path.join("drm"))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|entry| entry.file_name())
                    .find(|name| name.to_string_lossy().starts_with("renderD"))
                    .map(|name| Path::new("/dev/dri").join(name));
                let memory: Option<u64> =
                    read(path.join("mem_info_vram_total")).and_then(|text| text.parse().ok());
                let discrete = match vendor {
                    NVIDIA => true,
                    // Integrated AMD graphics reserve a little system memory.
                    AMD => memory.is_some_and(|bytes| bytes > 2 << 30),
                    // Integrated Intel graphics always sit at 00:02.0.
                    _ => !path.ends_with("0000:00:02.0"),
                };
                Some(Card {
                    vendor,
                    device,
                    name: model(&ids, vendor, device).map_or_else(
                        || format!("{maker} GPU [{vendor:04x}:{device:04x}]"),
                        |model| format!("{maker} {model}"),
                    ),
                    driver: fs::read_link(path.join("driver"))
                        .ok()
                        .and_then(|link| Some(link.file_name()?.to_string_lossy().into_owned())),
                    node,
                    discrete,
                    date: String::new(),
                })
            })
            .collect();
        cards.sort_by_key(|card| !card.discrete);
        cards
    }

    /// Looks up a name in the system's list of PCI devices.
    pub(super) fn model(ids: &str, vendor: u16, device: u16) -> Option<String> {
        let (vendor, device) = (format!("{vendor:04x}  "), format!("\t{device:04x}  "));
        ids.lines()
            .skip_while(|line| !line.starts_with(&vendor))
            .skip(1)
            .take_while(|line| line.starts_with(['\t', '#']))
            .find_map(|line| line.strip_prefix(&device))
            .map(str::to_owned)
    }

    /// Device files for VA-API, the best GPU first. NVIDIA's has no encoder.
    pub fn render_nodes() -> Vec<PathBuf> {
        let mut nodes: Vec<PathBuf> = cards()
            .into_iter()
            .filter(|card| card.vendor != NVIDIA)
            .filter_map(|card| card.node)
            .collect();
        if nodes.is_empty() {
            nodes.push("/dev/dri/renderD128".into());
        }
        nodes
    }

    const DRIVER_DIRS: [&str; 7] = [
        "/usr/lib/x86_64-linux-gnu/dri",
        "/usr/lib/aarch64-linux-gnu/dri",
        "/usr/lib64/dri",
        "/usr/lib64/dri-nonfree",
        "/usr/lib64/dri-freeworld",
        "/usr/lib/dri",
        "/run/opengl-driver/lib/dri",
    ];

    fn va_drivers() -> Vec<String> {
        let mut names: Vec<String> = DRIVER_DIRS
            .iter()
            .filter_map(|dir| fs::read_dir(dir).ok())
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with("_drv_video.so"))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    pub fn state() -> Option<String> {
        let cards: Vec<String> = cards()
            .iter()
            .map(|card| format!("{} {}", card.key(), card.driver.as_deref().unwrap_or("-")))
            .collect();
        if cards.is_empty() {
            return None;
        }
        let nvidia = read("/sys/module/nvidia/version".into()).unwrap_or_default();
        Some(format!(
            "drivers: {} {} {nvidia}",
            cards.join(", "),
            va_drivers().join(" ")
        ))
    }

    fn in_container() -> bool {
        ["/.dockerenv", "/run/.containerenv"]
            .iter()
            .any(|path| Path::new(path).exists())
    }

    /// Why this GPU does not encode, in words, and what would fix it.
    pub(super) fn diagnose(
        card: &Card,
        reason: &str,
        drivers: &[String],
        access: &dyn Fn(&Path) -> Option<Need>,
        has_library: &dyn Fn(&str) -> bool,
    ) -> Option<(String, Option<Need>)> {
        let name = &card.name;
        if card.vendor == NVIDIA {
            if card.driver.as_deref() != Some("nvidia") {
                return Some((
                    format!(
                        "Your {name} can encode videos faster with NVIDIA's own driver, which is not active."
                    ),
                    Some(Need::NvidiaDriver),
                ));
            }
            if reason.contains("minimum required") || reason.contains("nvenc API version") {
                return Some((
                    format!("The driver of your {name} is too old to encode videos."),
                    Some(Need::NvidiaDriver),
                ));
            }
            let missing = ["libcuda.so.1", "libnvidia-encode.so.1"]
                .iter()
                .any(|library| !has_library(library));
            return missing.then(|| {
                (
                    format!("The video encoding library for your {name} is missing."),
                    Some(Need::NvidiaEncoder),
                )
            });
        }
        let need = if card.vendor == AMD {
            Need::Amd
        } else {
            Need::Intel
        };
        let Some(node) = &card.node else {
            return Some((
                format!(
                    "The kernel does not support your {name} yet; update your system and its firmware packages."
                ),
                None,
            ));
        };
        if let Some(access) = access(node) {
            return Some((
                format!("Your user account may not use your {name}."),
                Some(access),
            ));
        }
        let suitable: &[&str] = if card.vendor == AMD {
            &["radeonsi_drv_video.so"]
        } else {
            &["iHD_drv_video.so", "i965_drv_video.so"]
        };
        let present = drivers
            .iter()
            .any(|driver| suitable.contains(&driver.as_str()));
        // Some distributions remove H.264 from the driver.
        let reduced = [
            "encoding profile",
            "encoding entrypoint",
            "failed to load library",
        ]
        .iter()
        .any(|text| reason.contains(text));
        if present && has_library("libva.so.2") && has_library("libva-drm.so.2") && !reduced {
            return None;
        }
        Some((
            format!(
                "Your {name} can encode videos faster, but its video driver is missing or incomplete."
            ),
            Some(need),
        ))
    }

    fn blocked_access(node: &Path) -> Option<Need> {
        use std::os::unix::fs::MetadataExt;
        let opened = fs::File::options().read(true).write(true).open(node);
        if opened.err()?.kind() != std::io::ErrorKind::PermissionDenied {
            return None;
        }
        let entry = |file: &str, id: u32| {
            fs::read_to_string(file).ok()?.lines().find_map(|line| {
                let mut fields = line.split(':');
                let name = fields.next()?;
                (fields.nth(1)?.parse() == Ok(id)).then(|| name.to_owned())
            })
        };
        let group = fs::metadata(node).ok()?.gid();
        // Never hand out membership of the administrators' group.
        (group != 0).then_some(())?;
        Some(Need::GpuAccess {
            user: entry("/etc/passwd", fs::metadata("/proc/self").ok()?.uid())?,
            group: entry("/etc/group", group)?,
        })
    }

    pub fn improve(card: &Card, failure: Option<&str>, insist: bool) -> bool {
        let Some(reason) = failure else { return false };
        // The drivers of a container belong to its host.
        if in_container() && card.node.is_none() {
            return false;
        }
        let Some((text, need)) = diagnose(
            card,
            reason,
            &va_drivers(),
            &blocked_access,
            &linux::has_library,
        ) else {
            crate::log::note(format_args!(
                "No driver problem was recognised for {}.",
                card.name
            ));
            return false;
        };
        let offer = format!("{} {need:?}", card.key());
        if !insist && was_declined(&offer) {
            return false;
        }
        let Some(need) = need else {
            eprintln!("{text}");
            return false;
        };
        let result = linux::offer(&need, &text);
        match result {
            Offer::Installed => {
                if matches!(need, Need::NvidiaDriver | Need::GpuAccess { .. }) {
                    eprintln!("Installed. Restart your computer to start using it.");
                }
                true
            }
            Offer::Declined => {
                remember_declined(&offer);
                false
            }
            Offer::Failed => {
                if card.vendor == NVIDIA {
                    eprintln!("Follow your distribution's instructions for the NVIDIA driver.");
                }
                // Once is enough for something the program cannot fix.
                if linux::commands_here(&need).is_none() {
                    remember_declined(&offer);
                }
                false
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::ask;
    use std::process::{Command, Stdio};
    use std::time::{Duration, SystemTime};

    /// Windows Update is slow, so look for newer drivers once a week.
    const INTERVAL: Duration = Duration::from_secs(7 * 24 * 3600);

    const LIST: &str = r#"
        Get-CimInstance Win32_VideoController | Where-Object { $_.PNPDeviceID -like 'PCI\*' } | ForEach-Object {
            $date = if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') } else { '' }
            "$($_.PNPDeviceID)`t$($_.Name)`t$($_.DriverVersion)`t$date"
        }"#;

    /// Display drivers Windows Update has for this computer.
    const SEARCH: &str = r#"
        $ErrorActionPreference = 'Stop'
        $searcher = (New-Object -ComObject Microsoft.Update.Session).CreateUpdateSearcher()
        foreach ($update in $searcher.Search("IsInstalled=0 and Type='Driver'").Updates) {
            if ($update.DriverClass -match 'Display|Video') {
                "$($update.Identity.UpdateID)`t$($update.DriverHardwareID)`t$($update.DriverVerDate.ToString('yyyy-MM-dd'))`t$($update.Title)"
            }
        }"#;

    const INSTALL: &str = r#"
        $ErrorActionPreference = 'Stop'
        try {
            $session = New-Object -ComObject Microsoft.Update.Session
            $found = $session.CreateUpdateSearcher().Search("IsInstalled=0 and Type='Driver'").Updates
            $chosen = New-Object -ComObject Microsoft.Update.UpdateColl
            foreach ($update in $found) {
                if ($update.Identity.UpdateID -eq 'UPDATE_ID') {
                    if (-not $update.EulaAccepted) { $update.AcceptEula() }
                    [void]$chosen.Add($update)
                }
            }
            if ($chosen.Count -eq 0) { exit 2 }
            $downloader = $session.CreateUpdateDownloader()
            $downloader.Updates = $chosen
            [void]$downloader.Download()
            $installer = $session.CreateUpdateInstaller()
            $installer.Updates = $chosen
            $result = $installer.Install()
            if ($result.ResultCode -ne 2) { exit 3 }
            if ($result.RebootRequired) { exit 10 }
            exit 0
        } catch { exit 1 }"#;

    fn powershell(script: &str) -> Command {
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        command.stdin(Stdio::null());
        command
    }

    fn lines(script: &str) -> Option<Vec<Vec<String>>> {
        let out = powershell(script).output().ok()?;
        if !out.status.success() {
            crate::log::note(format_args!(
                "PowerShell failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
            return None;
        }
        Some(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|line| line.split('\t').map(str::to_owned).collect())
                .collect(),
        )
    }

    pub fn cards() -> Vec<Card> {
        static CARDS: std::sync::OnceLock<Vec<Card>> = std::sync::OnceLock::new();
        CARDS
            .get_or_init(|| {
                lines(LIST)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|fields| parse_card(fields))
                    .collect()
            })
            .clone()
    }

    pub(super) fn parse_card(fields: &[String]) -> Option<Card> {
        let [id, name, version, date] = fields else {
            return None;
        };
        let id = id.to_ascii_uppercase();
        let hex = |key: &str| {
            let at = id.find(key)? + key.len();
            u16::from_str_radix(id.get(at..at + 4)?, 16).ok()
        };
        let vendor = hex("VEN_")?;
        let maker = match vendor {
            NVIDIA => "NVIDIA",
            AMD => "AMD",
            INTEL => "Intel",
            _ => return None,
        };
        // Without a driver every GPU has the same generic name.
        let generic = name.contains("Basic") || name.is_empty();
        Some(Card {
            vendor,
            device: hex("DEV_")?,
            name: if generic {
                format!("{maker} GPU")
            } else {
                name.clone()
            },
            driver: (!generic).then(|| version.clone()),
            node: None,
            discrete: vendor == NVIDIA,
            date: date.clone(),
        })
    }

    pub fn state() -> Option<String> {
        // The GPU names in the fingerprint already contain the versions.
        None
    }

    fn checked_file() -> PathBuf {
        crate::download::cache_dir().join("driver-check.txt")
    }

    /// One answer for all GPUs: looking for updates starts the next week.
    fn check_is_due() -> bool {
        static DUE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *DUE.get_or_init(|| {
            let age = fs::metadata(checked_file())
                .and_then(|file| file.modified())
                .ok()
                .and_then(|time| SystemTime::now().duration_since(time).ok());
            age.is_none_or(|age| age > INTERVAL)
        })
    }

    struct Update {
        id: String,
        hardware: String,
        date: String,
        title: String,
    }

    /// Asked once per run at most.
    fn updates() -> &'static [Update] {
        static UPDATES: std::sync::OnceLock<Vec<Update>> = std::sync::OnceLock::new();
        UPDATES.get_or_init(|| {
            eprintln!("Looking for a better graphics driver on Windows Update...");
            let found = lines(SEARCH).unwrap_or_default();
            let _ = crate::download::make_folder(&crate::download::cache_dir());
            let _ = fs::write(checked_file(), "");
            found
                .into_iter()
                .filter_map(|fields| {
                    let [id, hardware, date, title] = fields.try_into().ok()?;
                    // The id ends up in a script that runs as administrator.
                    let safe = id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
                    safe.then(|| Update {
                        id,
                        hardware: hardware.to_ascii_uppercase(),
                        date,
                        title,
                    })
                })
                .collect()
        })
    }

    pub(super) fn encoded(script: &str) -> String {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut text = String::new();
        for chunk in bytes.chunks(3) {
            let value = chunk
                .iter()
                .chain([&0, &0])
                .take(3)
                .fold(0u32, |value, &byte| value << 8 | u32::from(byte));
            for position in 0..4 {
                text.push(if position <= chunk.len() {
                    DIGITS[(value >> (18 - 6 * position) & 63) as usize] as char
                } else {
                    '='
                });
            }
        }
        text
    }

    fn install(update: &Update) -> bool {
        crate::worker::send("install", &[]);
        eprintln!(
            "Installing {}; this can take several minutes...",
            update.title
        );
        let script = encoded(&INSTALL.replace("UPDATE_ID", &update.id));
        let elevate = format!(
            "try {{ $p = Start-Process powershell -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList '-NoProfile','-EncodedCommand','{script}'; exit $p.ExitCode }} catch {{ exit 4 }}"
        );
        let code = powershell(&elevate).status().ok().and_then(|s| s.code());
        crate::worker::send("installed", &[]);
        crate::log::note(format_args!("Driver installation ended with {code:?}."));
        match code {
            Some(0) => eprintln!("The new graphics driver is installed."),
            Some(10) => eprintln!(
                "The new graphics driver is installed. Restart your computer to start using it."
            ),
            Some(4) => {
                eprintln!("The driver was not installed: administrator rights were refused.")
            }
            _ => eprintln!("Warning: Windows Update could not install the driver."),
        }
        matches!(code, Some(0 | 10))
    }

    pub fn improve(card: &Card, failure: Option<&str>, insist: bool) -> bool {
        // An old GPU without an encoder does not get one from a new driver.
        let hopeless = failure.is_some_and(|reason| {
            ["No capable devices found", "unsupported device"]
                .iter()
                .any(|text| reason.contains(text))
        });
        if hopeless && !insist {
            return false;
        }
        let missing = card.driver.is_none();
        // Before `updates` starts the next week.
        let due = check_is_due();
        if !(insist || missing || due) {
            return false;
        }
        let id = format!("VEN_{:04X}&DEV_{:04X}", card.vendor, card.device);
        let better = updates()
            .iter()
            .filter(|update| update.hardware.contains(&id) && (missing || update.date > card.date))
            .max_by(|a, b| a.date.cmp(&b.date));
        let Some(update) = better else {
            if let Some(reason) = failure.filter(|_| !hopeless) {
                let page = match card.vendor {
                    NVIDIA => "https://www.nvidia.com/en-us/drivers/",
                    AMD => "https://www.amd.com/en/support/download/drivers.html",
                    _ => "https://www.intel.com/content/www/us/en/support/detect.html",
                };
                eprintln!(
                    "{} cannot encode videos ({reason}) and Windows Update has no newer driver. The newest driver is at {page}",
                    card.name
                );
            } else if insist {
                eprintln!("Windows Update has no newer driver for {}.", card.name);
            }
            return false;
        };
        let offer = format!("{} {}", card.key(), update.id);
        if !insist && was_declined(&offer) {
            return false;
        }
        let title = format!("A better driver is available for your {}.", card.name);
        let detail = format!(
            "{} ({})\nInstall it from Windows Update? Your screen may flicker, and Windows asks for administrator rights.",
            update.title, update.date
        );
        if !ask::possible() {
            eprintln!("{title} Run \"file2video drivers\" to install it.");
            return false;
        }
        if !ask::permission(&title, &detail) {
            remember_declined(&offer);
            return false;
        }
        install(update)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::*;

    pub fn cards() -> Vec<Card> {
        Vec::new()
    }

    pub fn state() -> Option<String> {
        None
    }

    pub fn improve(_card: &Card, _failure: Option<&str>, _insist: bool) -> bool {
        false
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::platform::{cards_in, diagnose, model};
    use super::*;
    use crate::linux::Need;
    use std::path::Path;

    fn device(root: &Path, slot: &str, files: &[(&str, &str)], node: Option<&str>) {
        let dir = root.join(slot);
        fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            fs::write(dir.join(name), text).unwrap();
        }
        if let Some(node) = node {
            fs::create_dir_all(dir.join("drm").join(node)).unwrap();
        }
    }

    #[test]
    fn the_strongest_gpu_comes_first() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let class = ("class", "0x030000\n");
        let intel = [class, ("vendor", "0x8086\n"), ("device", "0xa7a0\n")];
        device(root, "0000:00:02.0", &intel, Some("renderD128"));
        let nvidia = [
            ("class", "0x030200\n"),
            ("vendor", "0x10de\n"),
            ("device", "0x2684\n"),
        ];
        device(root, "0000:01:00.0", &nvidia, None);
        let virtual_gpu = [class, ("vendor", "0x1af4\n"), ("device", "0x1050\n")];
        device(root, "0000:00:05.0", &virtual_gpu, Some("renderD129"));
        let network = [
            ("class", "0x020000\n"),
            ("vendor", "0x8086\n"),
            ("device", "0x1\n"),
        ];
        device(root, "0000:00:1f.6", &network, None);
        let cards = cards_in(root);
        let keys: Vec<String> = cards.iter().map(Card::key).collect();
        assert_eq!(keys, ["10de:2684", "8086:a7a0"]);
        assert_eq!(cards[1].node, Some("/dev/dri/renderD128".into()));
        assert!(cards_in(Path::new("/does/not/exist")).is_empty());
    }

    #[test]
    fn names_come_from_the_device_list() {
        let ids = "1002  AMD\n\t744c  Navi 31 [Radeon RX 7900]\n\t\t1002 0e3b  Board\n10de  NVIDIA\n\t2684  AD102\n";
        assert_eq!(
            model(ids, 0x1002, 0x744c).as_deref(),
            Some("Navi 31 [Radeon RX 7900]")
        );
        assert_eq!(model(ids, 0x1002, 0x2684), None);
        assert_eq!(model("", 0x1002, 0x744c), None);
    }

    #[test]
    fn problems_lead_to_the_right_fix() {
        let card = |vendor, driver: Option<&str>, node: Option<&str>| Card {
            vendor,
            device: 1,
            name: "GPU".into(),
            driver: driver.map(str::to_owned),
            node: node.map(PathBuf::from),
            discrete: true,
            date: String::new(),
        };
        let need = |card: &Card, reason: &str, drivers: &[&str], libraries: bool| {
            let drivers: Vec<String> = drivers.iter().map(ToString::to_string).collect();
            diagnose(card, reason, &drivers, &|_| None, &|_| libraries).map(|(_, need)| need)
        };
        let node = Some("/dev/dri/renderD128");
        let nouveau = card(NVIDIA, Some("nouveau"), node);
        assert_eq!(
            need(&nouveau, "", &[], false),
            Some(Some(Need::NvidiaDriver))
        );
        let nvidia = card(NVIDIA, Some("nvidia"), None);
        assert_eq!(
            need(&nvidia, "", &[], false),
            Some(Some(Need::NvidiaEncoder))
        );
        assert_eq!(need(&nvidia, "No capable devices found", &[], true), None);
        let old = "The minimum required Nvidia driver for nvenc is 570.0 or newer";
        assert_eq!(
            need(&nvidia, old, &[], true),
            Some(Some(Need::NvidiaDriver))
        );
        let amd = card(AMD, Some("amdgpu"), node);
        assert_eq!(need(&amd, "", &[], true), Some(Some(Need::Amd)));
        let mesa = &["radeonsi_drv_video.so"];
        assert_eq!(need(&amd, "", mesa, false), Some(Some(Need::Amd)));
        assert_eq!(need(&amd, "out of memory", mesa, true), None);
        let reduced = "No usable encoding profile found.";
        assert_eq!(need(&amd, reduced, mesa, true), Some(Some(Need::Amd)));
        assert_eq!(need(&card(INTEL, None, None), "", &[], true), Some(None));
        let access = || Need::GpuAccess {
            user: "a".into(),
            group: "render".into(),
        };
        let intel = card(INTEL, Some("i915"), node);
        let found = diagnose(&intel, "", &[], &|_| Some(access()), &|_| true);
        assert_eq!(found.unwrap().1, Some(access()));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::platform::{encoded, parse_card};

    #[test]
    fn windows_answers_are_understood() {
        let fields = |line: &str| line.split('\t').map(str::to_owned).collect::<Vec<_>>();
        let id = r"PCI\VEN_10DE&DEV_2684&SUBSYS_00000000&REV_A1\4&1";
        let card = parse_card(&fields(&format!("{id}\tNVIDIA RTX\t32.0.15\t2026-05-01"))).unwrap();
        assert_eq!((card.vendor, card.device), (0x10de, 0x2684));
        assert_eq!(card.driver.as_deref(), Some("32.0.15"));
        let basic = format!("{id}\tMicrosoft Basic Display Adapter\t10.0\t2006-06-21");
        assert_eq!(parse_card(&fields(&basic)).unwrap().driver, None);
        assert_eq!(encoded("exit 4"), "ZQB4AGkAdAAgADQA");
    }
}
