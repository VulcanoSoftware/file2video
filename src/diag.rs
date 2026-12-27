//! Best-effort system diagnostics printed at startup: CPU, memory, GPU
//! driver, and the FFmpeg build being used. Every probe may silently fail;
//! a missing detail is simply omitted.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use crate::download::{HARDWARE_ENCODERS, query};

fn platform_encoders() -> &'static str {
    if cfg!(target_os = "macos") {
        "h264_videotoolbox"
    } else if cfg!(windows) {
        "h264_amf (AMD), h264_nvenc (NVIDIA), h264_qsv (Intel)"
    } else {
        "h264_vaapi, h264_nvenc (NVIDIA), h264_qsv (Intel)"
    }
}

fn command_output(command: &mut Command) -> Option<String> {
    command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn powershell(script: &str) -> Command {
    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-Command", script]);
    command
}

fn gigabytes(bytes: &str) -> String {
    let value: u64 = bytes.trim().parse().unwrap_or(0);
    format!("{:.1} GB", value as f64 / 1e9)
}

// The probes start slow helper programs on Windows and macOS, and the same
// answers are needed for the banner, the fingerprint and the GPU choice.
fn cpu() -> Option<String> {
    static CPU: OnceLock<Option<String>> = OnceLock::new();
    CPU.get_or_init(probe_cpu).clone()
}

fn gpu() -> Option<Vec<String>> {
    static GPU: OnceLock<Option<Vec<String>>> = OnceLock::new();
    GPU.get_or_init(probe_gpu).clone()
}

fn probe_cpu() -> Option<String> {
    if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/cpuinfo")
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("model name"))
            .map(|value| value.trim_start_matches(['\t', ' ', ':']).trim().to_owned())
    } else if cfg!(target_os = "macos") {
        command_output(
            Command::new("sysctl")
                .arg("-n")
                .arg("machdep.cpu.brand_string"),
        )
        .map(|value| value.trim().to_owned())
    } else if cfg!(windows) {
        let mut command = powershell(
            "Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name",
        );
        command_output(&mut command).map(|value| value.trim().to_owned())
    } else {
        None
    }
}

fn memory() -> Option<String> {
    memory_bytes().map(|bytes| gigabytes(&bytes.to_string()))
}

/// The memory of this computer.
pub(crate) fn memory_bytes() -> Option<u64> {
    if cfg!(target_os = "linux") {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let value = info
            .lines()
            .find_map(|line| line.strip_prefix("MemTotal:"))?;
        let kib: u64 = value.trim().trim_end_matches(" kB").trim().parse().ok()?;
        Some(kib * 1024)
    } else if cfg!(target_os = "macos") {
        command_output(Command::new("sysctl").arg("-n").arg("hw.memsize"))?
            .trim()
            .parse()
            .ok()
    } else if cfg!(windows) {
        let mut command = powershell("(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory");
        command_output(&mut command)?.trim().parse().ok()
    } else {
        None
    }
}

/// Name fragments of adapters that cannot encode video in practice:
/// virtual displays, remote-desktop mirrors, vendor fallback drivers, and
/// hypervisor virtual GPUs. Never matches real hardware acceleration.
pub(crate) fn is_virtual_gpu(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let markers: &[&str] = if cfg!(windows) {
        &[
            "virtual",
            "indirect",
            "basic",
            "parsec",
            "idd",
            "remote",
            "virtualbox",
            "vmware",
            "qxl",
            "hyper-v",
            "parallels",
            "qemu",
            "displaylink",
            "mirage",
            "spacedesk",
        ]
    } else if cfg!(target_os = "linux") {
        &[
            "virtual", "vmware", "qxl", "virtio", "bochs", "cirrus", "red hat", "citrix", "xen",
            "qemu",
        ]
    } else {
        &["virtual", "vmware", "parallels", "qemu", "displaylink"]
    };
    markers.iter().any(|marker| lower.contains(marker))
}

/// Detected GPUs as reported by the OS, empty when they cannot be listed.
/// Virtual adapters (mirrored USB displays, remote-desktop mirrors, VM
/// graphics) are excluded: encoders cannot use them, so listing them would
/// push calibration and GPU choice onto hardware that never encodes.
pub fn gpu_names() -> Vec<String> {
    gpu()
        .unwrap_or_default()
        .into_iter()
        .filter(|name| !is_virtual_gpu(name))
        .collect()
}

pub fn cpu_name() -> Option<String> {
    cpu().filter(|name| !name.trim().is_empty())
}

/// The coreset of the specs recorded in the calibration file. A change in any
/// component (hardware, driver, core count, or FFmpeg build) changes the
/// fingerprint, so a saved calibration is automatically considered stale.
pub fn fingerprint(ffmpeg: &Path) -> String {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let mut parts = vec![
        std::env::consts::OS.to_owned(),
        std::env::consts::ARCH.to_owned(),
        cpu_name().unwrap_or_else(|| "unknown cpu".to_owned()),
        cores.to_string(),
    ];
    let gpus = gpu_names();
    parts.push(if gpus.is_empty() {
        "gpu unknown".to_owned()
    } else {
        format!("gpus: {}", gpus.join("; "))
    });
    parts.extend(crate::driver::state());
    if let Some(summary) = ffmpeg_summary(ffmpeg) {
        parts.push(summary);
    } else {
        parts.push("ffmpeg unknown".to_owned());
    }
    parts.join(" | ")
}

fn probe_gpu() -> Option<Vec<String>> {
    if cfg!(target_os = "linux") {
        // `-d ::03xx` would be shorter, but older versions do not know it.
        let listed: Vec<String> = command_output(Command::new("lspci").arg("-nn"))
            .unwrap_or_default()
            .lines()
            .filter(|line| {
                ["[0300]", "[0302]", "[0380]"]
                    .iter()
                    .any(|c| line.contains(c))
            })
            .map(|line| line.trim().to_owned())
            .collect();
        if !listed.is_empty() {
            return Some(listed);
        }
        // Small installations have no lspci.
        Some(
            crate::driver::cards()
                .into_iter()
                .map(|card| card.name)
                .collect(),
        )
    } else if cfg!(target_os = "macos") {
        command_output(Command::new("system_profiler").args([
            "SPDisplaysDataType",
            "-detailLevel",
            "mini",
        ]))
        .map(|text| {
            text.lines()
                .filter_map(|line| line.trim().strip_prefix("Chipset Model:"))
                .map(|value| value.trim().to_owned())
                .collect()
        })
    } else if cfg!(windows) {
        let mut command = powershell(
            "Get-CimInstance Win32_VideoController | ForEach-Object { \"{0} (driver {1})\" -f $_.Name, $_.DriverVersion }",
        );
        command_output(&mut command).map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
    } else {
        None
    }
}

fn ffmpeg_summary(ffmpeg: &Path) -> Option<String> {
    let version = query(ffmpeg, "-version").ok()?;
    let version = version.lines().next()?.trim();
    let list = query(ffmpeg, "-encoders").ok()?;
    let found: Vec<String> = HARDWARE_ENCODERS
        .iter()
        .filter(|name| list.split_whitespace().any(|word| word == **name))
        .map(ToString::to_string)
        .collect();
    Some(format!("{version} | hardware encoders: {found:?}"))
}

/// Print one diagnostics block to stderr. Values that cannot be determined
/// are skipped rather than printed as empty.
pub fn print(ffmpeg: &Path) {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    // Independent programs answer these, so ask them all at once.
    let (cpu, memory, gpu, summary) = std::thread::scope(|scope| {
        let cpu = scope.spawn(cpu);
        let memory = scope.spawn(memory);
        let gpu = scope.spawn(gpu);
        let summary = ffmpeg_summary(ffmpeg);
        (
            cpu.join().ok().flatten(),
            memory.join().ok().flatten(),
            gpu.join().ok().flatten(),
            summary,
        )
    });
    let window = |name: &str, value: &str| {
        crate::details::window(crate::details::Group::Computer, name, value);
    };
    window(
        "System",
        &format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
    );
    if let Some(memory) = &memory {
        window("Memory", memory);
    }
    if let Some(gpus) = gpu.as_ref().filter(|gpus| !gpus.is_empty()) {
        window("Graphics", &gpus.join("; "));
    }
    if let Some(summary) = &summary {
        // Without the list of encoders.
        window("FFmpeg", summary.split(" | ").next().unwrap_or(summary));
    }
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!(
        "{} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    if let Some(cpu) = cpu {
        parts.push(format!("{cpu} ({cores} threads)"));
    } else {
        parts.push(format!("{cores} threads"));
    }
    if let Some(memory) = memory {
        parts.push(memory);
    }
    eprintln!("System: {}", parts.join(" | "));
    match gpu {
        Some(gpus) if !gpus.is_empty() => {
            eprintln!("GPU: {}", gpus.join("; "));
        }
        _ => eprintln!("GPU: unknown ({})", platform_encoders()),
    }
    match summary {
        Some(summary) => eprintln!("FFmpeg: {summary}"),
        None => eprintln!("FFmpeg: {} (could not be queried)", ffmpeg.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_adapters_never_count_as_gpus() {
        // The mirrored USB display plus hypervisor graphics report
        // themselves as video controllers; none of them can encode video.
        for virtual_name in ["USB Mobile Monitor Virtual Display", "VMware SVGA 3D"] {
            assert!(is_virtual_gpu(virtual_name), "{virtual_name}");
        }
        if cfg!(windows) {
            for virtual_name in [
                "Microsoft Basic Render Driver",
                "Microsoft Hyper-V Video",
                "Citrix Indirect Display Adapter",
            ] {
                assert!(is_virtual_gpu(virtual_name), "{virtual_name}");
            }
        }
        if cfg!(target_os = "linux") {
            assert!(is_virtual_gpu("Red Hat Virtio GPU"));
        }
        for real_name in [
            "AMD Radeon (TM) Graphics",
            "AMD Radeon RX 7600 XT",
            "NVIDIA GeForce RTX 4060",
            "Intel(R) Arc(TM) Graphics",
            "Intel(R) UHD Graphics 770",
        ] {
            assert!(!is_virtual_gpu(real_name), "{real_name}");
        }
    }
}
