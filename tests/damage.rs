//! Measures how much compression every kind of video survives.
//!
//! Every kind goes up a ladder of worse and worse copies until its file no
//! longer comes back. It must get at least as far as `least`, so that a change
//! can never make a video weaker without anybody noticing. The result is a
//! table, which GitHub shows on the page of the run.

use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;

/// The qualities of x264 and VP9; higher is worse.
const H264: [u32; 8] = [24, 28, 32, 36, 40, 43, 46, 49];
const VP9: [u32; 7] = [35, 40, 45, 50, 54, 58, 63];

struct Kind {
    name: &'static str,
    options: &'static [&'static str],
    /// The worst quality of x264 and of VP9 that it has to survive. One step
    /// less than it does here, because every FFmpeg is a little different.
    least: [u32; 2],
}

const KINDS: [Kind; 6] = [
    Kind {
        name: "Stealth, extra robust",
        options: &["--stealth", "bg.mp4"],
        least: [24, 35],
    },
    Kind {
        name: "Stealth, extra robust, H.264",
        options: &["--stealth", "bg.mp4", "--h264", "--optimise", "fastest"],
        least: [24, 35],
    },
    Kind {
        name: "For websites, grey",
        options: &["--online", "--width", "640", "--height", "360"],
        least: [40, 58],
    },
    Kind {
        name: "For websites, grey, H.264",
        options: &["--online", "--width", "640", "--height", "360", "--h264"],
        least: [40, 58],
    },
    Kind {
        name: "For websites, stealth",
        options: &["--online", "--stealth", "bg.mp4"],
        least: [40, 58],
    },
    Kind {
        name: "For websites, stealth, H.264",
        options: &[
            "--online",
            "--stealth",
            "bg.mp4",
            "--h264",
            "--optimise",
            "fastest",
        ],
        least: [40, 58],
    },
];

fn run(dir: &Path, program: &str, arguments: &[&str]) -> Result<(), String> {
    let output = Command::new(program)
        .current_dir(dir)
        .args(arguments)
        .output()
        .unwrap();
    match output.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
    }
}

fn ffmpeg(dir: &Path, arguments: &[&str]) {
    let start = ["-y", "-hide_banner", "-loglevel", "error", "-threads", "2"];
    run(dir, "ffmpeg", &[&start, arguments].concat()).unwrap();
}

/// The worst quality that `video` survives; zero when it survives nothing.
fn climb(dir: &Path, video: &str, ladder: &[u32], codec: &[&str], end: &str) -> u32 {
    let program = env!("CARGO_BIN_EXE_file2video");
    let mut best = 0;
    for &quality in ladder {
        let copy = format!("{video}-{quality}.{end}");
        let crf = quality.to_string();
        let start = ["-i", video, "-an", "-pix_fmt", "yuv420p"];
        ffmpeg(dir, &[&start, codec, &["-crf", &crf, &copy]].concat());
        let check = ["verify", &copy, "--original", "data.bin", "--threads", "2"];
        if run(dir, program, &check).is_err() {
            break;
        }
        best = quality;
    }
    best
}

#[test]
fn every_kind_survives_enough_compression() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut seed = 0x2468_ace1u32;
    let data: Vec<u8> = (0..9_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    fs::write(dir.join("data.bin"), data).unwrap();
    let source = "testsrc2=size=640x360:rate=30:duration=1";
    ffmpeg(
        dir,
        &["-f", "lavfi", "-i", source, "-pix_fmt", "yuv420p", "bg.mp4"],
    );
    let measure = |index: usize, kind: &Kind| {
        let video = format!("{index}.mp4");
        let start = [
            "encode",
            "data.bin",
            &video,
            "--no-password",
            "--threads",
            "2",
        ];
        let program = env!("CARGO_BIN_EXE_file2video");
        run(dir, program, &[&start, kind.options].concat()).unwrap();
        let x264 = ["-c:v", "libx264", "-preset", "veryfast"];
        let vp9 = [
            "-c:v",
            "libvpx-vp9",
            "-b:v",
            "0",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
        ];
        [
            climb(dir, &video, &H264, &x264, "mp4"),
            climb(dir, &video, &VP9, &vp9, "webm"),
        ]
    };
    let mut table = String::from(
        "### How much compression every kind survives\n\n\
         The worst quality from which the file still comes back; higher is better.\n\n\
         | Kind | H.264 (CRF, at most 51) | VP9 (CRF, at most 63) |\n| --- | --- | --- |\n",
    );
    let mut weak = Vec::new();
    // Two at a time, because every program uses more than one thread.
    for (group, kinds) in KINDS.chunks(2).enumerate() {
        let results: Vec<[u32; 2]> = std::thread::scope(|scope| {
            let threads: Vec<_> = kinds
                .iter()
                .enumerate()
                .map(|(index, kind)| {
                    scope.spawn({
                        let measure = &measure;
                        move || measure(2 * group + index, kind)
                    })
                })
                .collect();
            let results = threads.into_iter().map(|thread| thread.join().unwrap());
            results.collect()
        });
        for (kind, best) in kinds.iter().zip(results) {
            let show = |index: usize| match best[index] {
                0 => format!("none (at least {})", kind.least[index]),
                best => format!("{best} (at least {})", kind.least[index]),
            };
            writeln!(table, "| {} | {} | {} |", kind.name, show(0), show(1)).unwrap();
            if best[0] < kind.least[0] || best[1] < kind.least[1] {
                weak.push(kind.name);
            }
        }
    }
    println!("{table}");
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        let mut file = fs::File::options()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        std::io::Write::write_all(&mut file, table.as_bytes()).unwrap();
    }
    assert!(weak.is_empty(), "these became weaker: {weak:?}\n{table}");
}
