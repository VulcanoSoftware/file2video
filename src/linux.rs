//! What differs between Linux distributions: package names, package
//! managers, and how to become root.

use crate::ask;
use anyhow::{Result, bail, ensure};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Debian,
    Fedora,
    /// RHEL and its rebuilds: far fewer packages than Fedora.
    Rhel,
    Arch,
    Suse,
    Alpine,
    Void,
}

#[derive(Clone, Debug)]
pub struct Distro {
    pub name: String,
    /// `None` when this program cannot install packages here.
    pub family: Option<Family>,
    /// Ubuntu and its derivatives choose the NVIDIA driver themselves.
    pub ubuntu: bool,
    /// Installing packages does not work the usual way (NixOS, SteamOS,
    /// Silverblue), or would only last until the container stops.
    pub locked: bool,
    /// The branch of the NVIDIA driver that is running, such as `580` or
    /// `580-server`. Ubuntu has packages for each of them.
    pub nvidia: Option<String>,
}

/// Something the system lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    /// The kernel driver and libraries for an NVIDIA GPU.
    NvidiaDriver,
    /// NVIDIA's driver works, but its video encoding library is missing.
    NvidiaEncoder,
    /// VA-API for AMD GPUs.
    Amd,
    /// VA-API for Intel GPUs.
    Intel,
    /// Access to the GPU's device file, which belongs to this group.
    GpuAccess {
        user: String,
        group: String,
    },
    Ffmpeg,
    /// curl, tar and xz.
    Download,
    /// Libraries the window loads.
    Window,
}

impl Distro {
    pub fn detect() -> Distro {
        let text = ["/etc/os-release", "/usr/lib/os-release"]
            .into_iter()
            .find_map(|path| fs::read_to_string(path).ok())
            .unwrap_or_default();
        let mut distro = Distro::parse(&text);
        distro.locked |= Path::new("/run/ostree-booted").exists();
        distro.nvidia = fs::read_to_string("/sys/module/nvidia/version")
            .ok()
            .and_then(|version| nvidia_branch(&version, &|package| in_dpkg(package)));
        distro
    }

    fn parse(os_release: &str) -> Distro {
        let value = |key: &str| {
            os_release.lines().find_map(|line| {
                let value = line.strip_prefix(key)?.strip_prefix('=')?;
                Some(value.trim_matches(['"', '\'']).to_owned())
            })
        };
        let id = value("ID").unwrap_or_default();
        let like = value("ID_LIKE").unwrap_or_default();
        let ubuntu = id == "ubuntu" || like.split_whitespace().any(|name| name == "ubuntu");
        let family = std::iter::once(id.as_str())
            .chain(like.split_whitespace())
            .find_map(|name| {
                Some(match name {
                    "debian" | "ubuntu" => Family::Debian,
                    "rhel" | "centos" | "rocky" | "almalinux" | "ol" | "amzn" => Family::Rhel,
                    "fedora" => Family::Fedora,
                    "arch" | "archlinux" => Family::Arch,
                    "suse" | "opensuse" | "sles" => Family::Suse,
                    name if name.starts_with("opensuse") => Family::Suse,
                    "alpine" => Family::Alpine,
                    "void" => Family::Void,
                    _ => return None,
                })
            });
        Distro {
            locked: matches!(id.as_str(), "nixos" | "steamos" | "bazzite" | "guix")
                || value("VARIANT_ID").is_some_and(|variant| {
                    ["silverblue", "kinoite", "microos", "atomic"]
                        .iter()
                        .any(|name| variant.contains(name))
                })
                || id.contains("microos")
                || id.contains("aeon"),
            name: value("PRETTY_NAME").unwrap_or(id),
            family,
            ubuntu,
            nvidia: None,
        }
    }
}

fn nvidia_branch(version: &str, installed: &dyn Fn(&str) -> bool) -> Option<String> {
    let branch = version.trim().split('.').next()?;
    if branch.is_empty() || !branch.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // Packages of the two kinds do not go together.
    let server = format!("{branch}-server");
    let has_server = ["libnvidia-compute", "nvidia-utils"]
        .iter()
        .any(|name| installed(&format!("{name}-{server}")));
    Some(if has_server {
        server
    } else {
        branch.to_owned()
    })
}

fn in_dpkg(package: &str) -> bool {
    Command::new("dpkg-query")
        .args(["-W", "-f=${db:Status-Status}\n", package])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|line| line == "installed")
        })
}

const FUSION: &str = "https://mirrors.rpmfusion.org";

/// The shell commands, to be run as root, that provide `need`. A package is
/// a list of alternatives; `available` tells which ones this system knows.
pub fn commands(
    distro: &Distro,
    need: &Need,
    available: &dyn Fn(&str) -> bool,
) -> Option<Vec<String>> {
    // Not a package, so this works everywhere. Alpine's BusyBox has no usermod.
    if let Need::GpuAccess { user, group } = need {
        return Some(vec![if distro.family == Some(Family::Alpine) {
            format!("addgroup {} {}", quote(user), quote(group))
        } else {
            format!("usermod -aG {} {}", quote(group), quote(user))
        }]);
    }
    if distro.locked {
        return None;
    }
    let family = distro.family?;
    if distro.ubuntu && *need == Need::NvidiaEncoder {
        let branch = distro.nvidia.as_ref()?;
        return Some(vec![
            "apt-get update".to_owned(),
            format!("DEBIAN_FRONTEND=noninteractive apt-get install -y libnvidia-encode-{branch}"),
        ]);
    }
    use Family::*;
    let packages: &[&[&str]] = match (need, family) {
        // The other distributions need choices about kernels and signing
        // that are better made with their own instructions.
        (Need::NvidiaDriver, Debian) if distro.ubuntu => &[&["ubuntu-drivers-common"]],
        (Need::NvidiaDriver, _) => return None,
        (Need::NvidiaEncoder, Debian) => &[&["libnvidia-encode1"]],
        (Need::NvidiaEncoder, Arch) => &[&["nvidia-utils"]],
        (Need::NvidiaEncoder, _) => return None,
        (Need::Amd, Debian) => &[
            &["libva2"],
            &["libva-drm2"],
            &["libva-x11-2"],
            &["mesa-va-drivers"],
        ],
        (Need::Amd, Fedora) => &[&["libva"], &["mesa-va-drivers-freeworld"]],
        (Need::Amd, Arch) => &[&["libva"], &["mesa"]],
        (Need::Amd, Alpine) => &[&["libva"], &["mesa-va-gallium"]],
        (Need::Amd, Void) => &[&["libva"], &["mesa-vaapi"]],
        (Need::Intel, Debian) => &[
            &["libva2"],
            &["libva-drm2"],
            &["libva-x11-2"],
            // The free build cannot encode on every generation.
            &["intel-media-va-driver-non-free", "intel-media-va-driver"],
            &["i965-va-driver"],
        ],
        (Need::Intel, Fedora) => &[&["libva"], &["intel-media-driver"]],
        (Need::Intel, Arch) => &[&["libva"], &["intel-media-driver"], &["libva-intel-driver"]],
        (Need::Intel, Suse) => &[&["libva2"], &["libva-drm2"], &["intel-media-driver"]],
        (Need::Intel, Alpine) => &[&["libva"], &["intel-media-driver"], &["libva-intel-driver"]],
        (Need::Intel, Void) => &[&["libva"], &["intel-media-driver"]],
        // Built without H.264, or not at all; the fix is another repository.
        (Need::Amd, Suse | Rhel) | (Need::Intel, Rhel) => return None,
        (Need::Ffmpeg, Rhel | Suse) => return None,
        (Need::Ffmpeg, _) => &[&["ffmpeg"]],
        (Need::Download, Debian) => &[&["ca-certificates"], &["curl"], &["tar"], &["xz-utils"]],
        (Need::Download, _) => &[&["curl"], &["tar"], &["xz"]],
        (Need::Window, Debian) => &[
            &["libxkbcommon0"],
            &["libxkbcommon-x11-0"],
            &["libegl1"],
            &["libgl1"],
            &["libgl1-mesa-dri"],
            &["libwayland-egl1"],
            &["libx11-6"],
            &["libx11-xcb1"],
            &["libxcursor1"],
            &["libxi6"],
        ],
        (Need::Window, Fedora | Rhel) => &[
            &["libxkbcommon"],
            &["libxkbcommon-x11"],
            &["mesa-libEGL"],
            &["mesa-libGL"],
            &["mesa-dri-drivers"],
            &["libwayland-egl"],
            &["libX11"],
            &["libX11-xcb"],
            &["libXcursor"],
            &["libXi"],
        ],
        (Need::Window, Arch) => &[
            &["libxkbcommon"],
            &["libxkbcommon-x11"],
            &["mesa"],
            &["libglvnd"],
            &["wayland"],
            &["libx11"],
            &["libxcursor"],
            &["libxi"],
        ],
        (Need::Window, Suse) => &[
            &["libxkbcommon0"],
            &["libxkbcommon-x11-0"],
            &["Mesa-libEGL1"],
            &["Mesa-libGL1"],
            &["Mesa-dri"],
            &["libwayland-egl1"],
            &["libX11-6"],
            &["libX11-xcb1"],
            &["libXcursor1"],
            &["libXi6"],
        ],
        (Need::Window, Alpine) => &[
            &["libxkbcommon"],
            &["libxkbcommon-x11"],
            &["mesa-egl"],
            &["mesa-gl"],
            &["mesa-dri-gallium"],
            &["wayland-libs-egl"],
            &["libx11"],
            &["libxcursor"],
            &["libxi"],
        ],
        (Need::Window, Void) => &[
            &["libxkbcommon"],
            &["libxkbcommon-x11"],
            &["libEGL"],
            &["libGL"],
            &["mesa-dri"],
            &["wayland"],
            &["libX11"],
            &["libXcursor"],
            &["libXi"],
        ],
        (Need::GpuAccess { .. }, _) => unreachable!("handled above"),
    };
    let names: Vec<&str> = packages
        .iter()
        .filter_map(|choices| {
            let known = choices.iter().copied().find(|name| available(name));
            known.or(choices.last().copied())
        })
        .collect();
    let names = names.join(" ");
    // Patent-encumbered codecs live outside Fedora's own repositories.
    let fusion = |kind: &str| {
        format!(
            "dnf install -y {FUSION}/{kind}/fedora/rpmfusion-{kind}-release-$(rpm -E %fedora).noarch.rpm"
        )
    };
    let mut commands = Vec::new();
    match (family, need) {
        (Fedora, Need::Amd | Need::Ffmpeg) => commands.push(fusion("free")),
        (Fedora, Need::Intel) => commands.extend([fusion("free"), fusion("nonfree")]),
        _ => {}
    }
    match family {
        Debian => {
            commands.push("apt-get update".to_owned());
            commands.push(format!(
                "DEBIAN_FRONTEND=noninteractive apt-get install -y {names}"
            ));
        }
        // The full codec packages replace Fedora's reduced ones.
        Fedora | Rhel => commands.push(format!("dnf install -y --allowerasing {names}")),
        Arch => commands.push(format!("pacman -S --needed --noconfirm {names}")),
        Suse => commands.push(format!("zypper --non-interactive install {names}")),
        Alpine => commands.push(format!("apk add {names}")),
        Void => commands.push(format!("xbps-install -Sy {names}")),
    }
    if *need == Need::NvidiaDriver {
        commands.push("ubuntu-drivers install".to_owned());
    }
    Some(commands)
}

fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The commands for this machine.
pub fn commands_here(need: &Need) -> Option<Vec<String>> {
    commands(&Distro::detect(), need, &in_apt)
}

fn in_apt(package: &str) -> bool {
    Command::new("apt-cache")
        .args(["policy", package])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|line| line.trim().starts_with("Candidate:") && !line.contains("(none)"))
        })
}

pub fn has_program(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .chain(["/usr/sbin", "/sbin"].map(PathBuf::from))
            .any(|dir| dir.join(name).is_file())
    })
}

/// Whether ordinary Linux programs work: they need glibc 2.28 (2018) in the
/// usual place, which Alpine and NixOS do not have.
pub fn runs_downloads() -> bool {
    let loader = ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1"]
        .iter()
        .any(|path| Path::new(path).exists());
    let version = Command::new("getconf")
        .arg("GNU_LIBC_VERSION")
        .stderr(Stdio::null())
        .output();
    // Without `getconf` nothing is known, so just try.
    loader
        && version.map_or(true, |out| {
            glibc(&String::from_utf8_lossy(&out.stdout)).is_none_or(|version| version >= (2, 28))
        })
}

fn glibc(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.trim().strip_prefix("glibc ")?.split_once('.')?;
    let minor = minor.split('.').next()?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

pub fn is_root() -> bool {
    fs::metadata("/proc/self").is_ok_and(|process| process.uid() == 0)
}

/// Runs the commands as root; the system asks for the password itself.
fn run_as_root(commands: &[String]) -> Result<()> {
    let script = commands.join(" && ");
    let on_terminal = !crate::worker::active() && {
        use std::io::IsTerminal;
        std::io::stdin().is_terminal()
    };
    let graphical = ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some());
    let mut command = if is_root() {
        Command::new("sh")
    } else {
        // Only pkexec can ask for a password without a terminal.
        let helper = ["sudo", "doas", "pkexec"].into_iter().find(|name| {
            has_program(name)
                && if *name == "pkexec" {
                    graphical || on_terminal
                } else {
                    on_terminal
                }
        });
        let Some(helper) = helper else {
            bail!("there is no way to ask for administrator rights here (sudo, doas or pkexec)");
        };
        let mut command = Command::new(helper);
        command.arg("sh");
        command
    };
    command.args(["-c", &script]);
    if !on_terminal {
        command.stdin(Stdio::null());
    }
    crate::log::command(&command);
    // Everything goes through this process, so it also reaches the log.
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    std::thread::scope(|scope| {
        scope.spawn(|| relay(out));
        relay(err);
    });
    let status = child.wait()?;
    ensure!(status.success(), "the installation failed ({status})");
    Ok(())
}

fn relay(pipe: Option<impl std::io::Read>) {
    use std::io::{BufRead, BufReader};
    let Some(pipe) = pipe else { return };
    for line in BufReader::new(pipe).split(b'\n') {
        let Ok(line) = line else { break };
        eprintln!("  {}", String::from_utf8_lossy(&line).trim_end());
    }
}

/// How an offer to install something ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Offer {
    Installed,
    Declined,
    /// Not possible here, or it failed; the user was told what to do.
    Failed,
}

/// Asks for permission and installs what is missing.
pub fn offer(need: &Need, reason: &str) -> Offer {
    let distro = Distro::detect();
    let Some(commands) = commands_here(need) else {
        eprintln!(
            "{reason} file2video cannot install that by itself on {}.",
            distro.name
        );
        return Offer::Failed;
    };
    let shown = commands.join("\n");
    if !ask::possible() {
        eprintln!("{reason} To fix it, run as root:\n{shown}");
        return Offer::Failed;
    }
    let detail = format!("This runs as administrator:\n{shown}");
    if !ask::permission(reason, &detail) {
        return Offer::Declined;
    }
    crate::worker::send("install", &[]);
    let result = run_as_root(&commands);
    crate::worker::send("installed", &[]);
    match result {
        Ok(()) => {
            crate::download::forget();
            Offer::Installed
        }
        Err(error) => {
            eprintln!("Warning: {error:#}. You can run this yourself as root:\n{shown}");
            Offer::Failed
        }
    }
}

/// The libraries the window needs that this system does not have.
pub fn missing_window_libraries() -> Vec<&'static str> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let needed: &[&str] = if wayland {
        &[
            "libxkbcommon.so.0",
            "libwayland-client.so.0",
            "libwayland-egl.so.1",
            "libEGL.so.1",
        ]
    } else {
        &[
            "libX11.so.6",
            "libX11-xcb.so.1",
            "libXcursor.so.1",
            "libXi.so.6",
            "libxkbcommon.so.0",
            "libxkbcommon-x11.so.0",
            "libEGL.so.1",
        ]
    };
    needed
        .iter()
        .copied()
        .filter(|name| !has_library(name))
        .collect()
}

pub fn has_library(name: &str) -> bool {
    // SAFETY: these are system libraries that the window or FFmpeg would
    // load anyway; their initialisers have no requirements.
    unsafe { libloading::Library::new(name) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distro(text: &str) -> Distro {
        Distro::parse(text)
    }

    #[test]
    fn distributions_are_recognised() {
        let cases = [
            ("ID=ubuntu\nID_LIKE=debian", Some(Family::Debian)),
            (
                "ID=linuxmint\nID_LIKE=\"ubuntu debian\"",
                Some(Family::Debian),
            ),
            ("ID=fedora\nVERSION_ID=43", Some(Family::Fedora)),
            (
                "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"",
                Some(Family::Rhel),
            ),
            ("ID=nobara\nID_LIKE=\"fedora\"", Some(Family::Fedora)),
            ("ID=endeavouros\nID_LIKE=arch", Some(Family::Arch)),
            (
                "ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"",
                Some(Family::Suse),
            ),
            ("ID=alpine", Some(Family::Alpine)),
            ("ID=\"void\"", Some(Family::Void)),
            ("ID=gentoo", None),
            ("", None),
        ];
        for (text, family) in cases {
            assert_eq!(distro(text).family, family, "{text}");
            assert!(!distro(text).locked, "{text}");
        }
        for text in [
            "ID=nixos",
            "ID=steamos\nID_LIKE=arch",
            "ID=fedora\nVARIANT_ID=silverblue",
        ] {
            assert!(distro(text).locked, "{text}");
            assert_eq!(commands(&distro(text), &Need::Ffmpeg, &|_| true), None);
        }
    }

    #[test]
    fn library_versions_are_read() {
        assert_eq!(glibc("glibc 2.28\n"), Some((2, 28)));
        assert!(glibc("glibc 2.17") < Some((2, 28)));
        assert_eq!(glibc("undefined"), None);
    }

    #[test]
    fn commands_fit_the_distribution() {
        let ubuntu = distro("ID=ubuntu\nID_LIKE=debian");
        let all = |_: &str| true;
        let intel = commands(&ubuntu, &Need::Intel, &all).unwrap().join("\n");
        assert!(intel.contains("intel-media-va-driver-non-free"));
        let free = |name: &str| !name.ends_with("non-free");
        let intel = commands(&ubuntu, &Need::Intel, &free).unwrap().join("\n");
        assert!(intel.contains("intel-media-va-driver ") && !intel.contains("non-free"));
        let nvidia = commands(&ubuntu, &Need::NvidiaDriver, &all).unwrap();
        assert_eq!(nvidia.last().unwrap(), "ubuntu-drivers install");
        // Ubuntu's library belongs to one driver; Debian has a common name.
        assert!(commands(&ubuntu, &Need::NvidiaEncoder, &all).is_none());
        for (installed, name) in [(false, "580"), (true, "580-server")] {
            let mut ubuntu = ubuntu.clone();
            ubuntu.nvidia = nvidia_branch("580.95.05\n", &|_| installed);
            let library = commands(&ubuntu, &Need::NvidiaEncoder, &all).unwrap();
            assert!(library[1].ends_with(&format!(" libnvidia-encode-{name}")));
        }
        let debian = commands(&distro("ID=debian"), &Need::NvidiaEncoder, &all).unwrap();
        assert!(debian[1].ends_with(" libnvidia-encode1"));
        let debian = distro("ID=debian");
        assert_eq!(commands(&debian, &Need::NvidiaDriver, &|_| false), None);
        let fedora = distro("ID=fedora");
        let amd = commands(&fedora, &Need::Amd, &all).unwrap();
        assert!(amd[0].contains("rpmfusion-free-release"));
        assert!(amd[1].contains("mesa-va-drivers-freeworld"));
        let access = Need::GpuAccess {
            user: "o'neil".into(),
            group: "render".into(),
        };
        assert_eq!(
            commands(&distro("ID=nixos"), &access, &all).unwrap(),
            ["usermod -aG 'render' 'o'\\''neil'"]
        );
    }
}
