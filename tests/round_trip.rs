use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_file2video"))
        .current_dir(dir)
        .args(["--threads", "2"])
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn round_trip_without_a_password() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data: Vec<u8> = (0..70_001u32).map(|i| (i * 41) as u8).collect();
    fs::write(dir.join("open.bin"), &data).unwrap();

    success(cli(
        dir,
        &[
            "encode",
            "open.bin",
            "open.mp4",
            "--width",
            "648",
            "--height",
            "360",
            "--preset",
            "ultrafast",
            "--no-password",
            "--pbkdf2-iterations",
            "1000",
        ],
    ));

    // Decoding does not prompt for (or need) a password.
    success(cli(dir, &["decode", "open.mp4", "restored-open.bin"]));
    assert_eq!(fs::read(dir.join("restored-open.bin")).unwrap(), data);
    // A password passed to a plaintext video is accepted and ignored.
    success(cli(
        dir,
        &["decode", "open.mp4", "restored-2.bin", "--password", "abc"],
    ));
    assert_eq!(fs::read(dir.join("restored-2.bin")).unwrap(), data);

    // Encoded videos must still demand the right password.
    fs::write(dir.join("hidden.bin"), &data).unwrap();
    success(cli(
        dir,
        &[
            "encode",
            "hidden.bin",
            "hidden.mp4",
            "--width",
            "648",
            "--height",
            "360",
            "--preset",
            "ultrafast",
            "--password",
            "word",
            "--pbkdf2-iterations",
            "1000",
        ],
    ));
    let wrong = cli(
        dir,
        &["decode", "hidden.mp4", "bad.bin", "--password", "abc"],
    );
    assert!(!wrong.status.success());
    let right = cli(
        dir,
        &[
            "decode",
            "hidden.mp4",
            "restored-3.bin",
            "--password",
            "word",
        ],
    );
    success(right);
    assert_eq!(fs::read(dir.join("restored-3.bin")).unwrap(), data);
}

#[test]
fn round_trip_non_aligned_frames_and_multiple_crypto_chunks() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut seed = 0x12ab_34cdu32;
    let data: Vec<u8> = (0..540_103)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    fs::write(dir.join("a file.bin"), &data).unwrap();
    fs::write(dir.join("password.txt"), "démo\r\n").unwrap();
    fs::create_dir(dir.join("restored")).unwrap();

    success(cli(
        dir,
        &[
            "encode",
            "a file.bin",
            "output.mp4",
            "--width",
            "648",
            "--height",
            "360",
            "--preset",
            "ultrafast",
            "--password-file",
            "password.txt",
            "--pbkdf2-iterations",
            "1000",
        ],
    ));
    let wrong = cli(
        dir,
        &["decode", "output.mp4", "wrong.bin", "--password", "bad"],
    );
    assert!(!wrong.status.success());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("authentication failed"));
    assert!(!dir.join("wrong.bin").exists());
    success(cli(
        dir,
        &[
            "decode",
            "output.mp4",
            "restored",
            "--password-file",
            "password.txt",
        ],
    ));
    assert_eq!(fs::read(dir.join("restored/a file.bin")).unwrap(), data);

    let existing = cli(
        dir,
        &[
            "decode",
            "output.mp4",
            "a file.bin",
            "--password-file",
            "password.txt",
        ],
    );
    assert!(!existing.status.success());
    assert_eq!(fs::read(dir.join("a file.bin")).unwrap(), data);
    assert!(fs::read_dir(dir).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".file2video-")
    }));
}

// Small resolutions used to be rejected with "frame too small for the video
// header" even though the compact cell video (256x256 or larger) always
// carries the header; only the display grid's own layout matters.
#[test]
fn round_trip_small_display_resolutions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data: Vec<u8> = (0..12_345u32).map(|i| (i * 37) as u8).collect();
    fs::write(dir.join("payload.bin"), &data).unwrap();

    for (width, height, block) in [
        (320usize, 240usize, 8usize),
        (640, 360, 10),
        (1440, 720, 20),
    ] {
        let video = format!("small-{width}x{height}x{block}.mp4");
        let restored = format!("small-{width}x{height}x{block}.bin");
        success(cli(
            dir,
            &[
                "encode",
                "payload.bin",
                &video,
                "--width",
                &width.to_string(),
                "--height",
                &height.to_string(),
                "--block-size",
                &block.to_string(),
                "--preset",
                "ultrafast",
                "--no-password",
                "--pbkdf2-iterations",
                "1000",
            ],
        ));
        success(cli(dir, &["decode", &video, &restored]));
        assert_eq!(fs::read(dir.join(&restored)).unwrap(), data, "{video}");
    }

    // Genuinely impossible display layouts still fail up front.
    let uneven = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "uneven.mp4",
            "--width",
            "640",
            "--height",
            "360",
            "--block-size",
            "12",
            "--no-password",
        ],
    );
    assert!(!uneven.status.success());
    assert!(!dir.join("uneven.mp4").exists());
}

#[test]
fn round_trip_chroma_and_all_intra_options() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut seed = 0xfeed_beefu32;
    let data: Vec<u8> = (0..22_237u32)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    fs::write(dir.join("payload.bin"), &data).unwrap();
    fs::write(dir.join("password.txt"), "démo\r\n").unwrap();
    success(cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "chroma.mp4",
            "--chroma",
            "--intra",
            "--password-file",
            "password.txt",
            "--pbkdf2-iterations",
            "1000",
        ],
    ));
    success(cli(
        dir,
        &[
            "decode",
            "chroma.mp4",
            "restored.bin",
            "--password-file",
            "password.txt",
        ],
    ));
    assert_eq!(fs::read(dir.join("restored.bin")).unwrap(), data);
}

#[test]
fn empty_file_and_truncated_video() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("empty.bin"), []).unwrap();
    let estimate = cli(dir, &["estimate", "empty.bin"]);
    assert!(String::from_utf8_lossy(&estimate.stdout).contains("Frames:           1"));
    success(estimate);
    success(cli(
        dir,
        &[
            "encode",
            "empty.bin",
            "empty.mp4",
            "--password",
            "a",
            "--pbkdf2-iterations",
            "1000",
        ],
    ));
    success(cli(
        dir,
        &["decode", "empty.mp4", "back.bin", "--password", "a"],
    ));
    assert_eq!(fs::metadata(dir.join("back.bin")).unwrap().len(), 0);
    let mut bytes = fs::read(dir.join("empty.mp4")).unwrap();
    bytes.truncate(bytes.len() / 2);
    fs::write(dir.join("short.mp4"), bytes).unwrap();
    assert!(
        !cli(
            dir,
            &["decode", "short.mp4", "short.bin", "--password", "a"]
        )
        .status
        .success()
    );
    assert!(!dir.join("short.bin").exists());
}

#[test]
fn optimise_uses_and_updates_the_calibration_file() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut seed = 0xfeed_beefu32;
    let data: Vec<u8> = (0..300_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    fs::write(dir.join("payload.bin"), &data).unwrap();
    fs::write(dir.join("password.txt"), "demo\n").unwrap();
    fs::write(
        dir.join("file2video.conf"),
        "optimise = balanced\nfps = 15\necc_symbols = 16\n",
    )
    .unwrap();

    success(cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "output.mp4",
            "--preset",
            "ultrafast",
            "--password-file",
            "password.txt",
            "--pbkdf2-iterations",
            "1000",
        ],
    ));
    let calibration = fs::read_to_string(dir.join("file2video-calibration.conf")).unwrap();
    assert!(calibration.starts_with("file2video-calibration v1"));
    assert!(calibration.contains("fingerprint = "));
    assert!(calibration.contains("measured = cpu|"));

    success(cli(
        dir,
        &[
            "decode",
            "output.mp4",
            "restored.bin",
            "--password-file",
            "password.txt",
        ],
    ));
    assert_eq!(fs::read(dir.join("restored.bin")).unwrap(), data);

    let second = cli(
        dir,
        &[
            "estimate",
            "payload.bin",
            "--cells",
            "--optimise",
            "fastest",
        ],
    );
    let text = String::from_utf8_lossy(&second.stdout).into_owned();
    success(second);
    assert!(
        text.contains("Optimising for fastest would use: cpu"),
        "{text}"
    );
}

#[test]
fn stealth_round_trip_with_looping_background_audio() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut seed = 0x517c_c0deu32;
    let data: Vec<u8> = (0..12_288u32)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    fs::write(dir.join("payload.bin"), &data).unwrap();

    // Config-level optimise and chroma targets must not block stealth
    // encodes; the tool warns and encodes with the requested settings
    // instead.
    fs::write(
        dir.join("file2video.conf"),
        "optimise = smallest\nchroma = on\n",
    )
    .unwrap();

    // One second of 240x144 background video with an audio track; the data
    // layer needs far more frames than that, so both streams must loop.
    success(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=240x144:rate=10:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                "dummy.mp4",
            ])
            .output()
            .unwrap(),
    );
    let encoded = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth.mp4",
            "--stealth",
            "dummy.mp4",
            "--fps",
            "10",
            "--preset",
            "ultrafast",
            "--password",
            "a",
            "--pbkdf2-iterations",
            "1000",
        ],
    );
    success(encoded.clone());
    let stderr = String::from_utf8_lossy(&encoded.stderr);
    assert!(
        stderr.contains("Optimised for smallest"),
        "expected the config's optimise target to apply, got: {stderr}"
    );
    assert!(
        stderr.contains("ignoring the chroma setting"),
        "expected a chroma warning, got: {stderr}"
    );

    // An explicit --optimise measures the stealth encoders as well.
    let explicit = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth-2.mp4",
            "--stealth",
            "dummy.mp4",
            "--optimise",
            "smallest",
            "--no-password",
        ],
    );
    success(explicit.clone());
    let stderr = String::from_utf8_lossy(&explicit.stderr);
    assert!(
        stderr.contains("Optimised for smallest"),
        "expected the explicit --optimise to be used, got: {stderr}"
    );
    success(cli(dir, &["decode", "stealth-2.mp4", "restored-opt.bin"]));
    assert_eq!(fs::read(dir.join("restored-opt.bin")).unwrap(), data);

    // An explicit --chroma flag is ignored with a warning as well.
    let explicit_chroma = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth-3.mp4",
            "--stealth",
            "dummy.mp4",
            "--chroma",
            "--no-password",
            "--optimise",
            "off",
        ],
    );
    success(explicit_chroma.clone());
    let stderr = String::from_utf8_lossy(&explicit_chroma.stderr);
    assert!(
        stderr.contains("ignoring the chroma setting"),
        "expected an explicit --chroma warning, got: {stderr}"
    );
    assert!(
        !stderr.contains("Optimising"),
        "chroma alone must not trigger optimisation, got: {stderr}"
    );
    success(cli(
        dir,
        &["decode", "stealth-3.mp4", "restored-chroma.bin"],
    ));
    assert_eq!(fs::read(dir.join("restored-chroma.bin")).unwrap(), data);

    let probe = Command::new("ffprobe")
        .current_dir(dir)
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=codec_type",
            "-of",
            "csv=p=0",
            "stealth.mp4",
        ])
        .output()
        .unwrap();
    assert!(probe.status.success());
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "audio");

    success(cli(
        dir,
        &["decode", "stealth.mp4", "restored.bin", "--password", "a"],
    ));
    assert_eq!(fs::read(dir.join("restored.bin")).unwrap(), data);

    // The default block is the denser speed lever: a milder explicit
    // --stealth-block 6 needs far more frames for the same payload, and the
    // blind decoder detects the block size automatically: no flag on decode.
    let chunky = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth-block6.mp4",
            "--stealth",
            "dummy.mp4",
            "--stealth-block",
            "6",
            "--fps",
            "10",
            "--preset",
            "ultrafast",
            "--password",
            "a",
            "--pbkdf2-iterations",
            "1000",
        ],
    );
    success(chunky.clone());
    let chunky_stderr = String::from_utf8_lossy(&chunky.stderr);
    assert!(
        chunky_stderr.contains("block 6"),
        "expected the block size in the message, got: {chunky_stderr}"
    );
    let frames = |file: &str| {
        let probe = Command::new("ffprobe")
            .current_dir(dir)
            .args(["-v", "error", "-count_frames", "-select_streams", "v:0"])
            .args([
                "-show_entries",
                "stream=nb_read_frames",
                "-of",
                "csv=p=0",
                file,
            ])
            .output()
            .unwrap();
        assert!(probe.status.success());
        String::from_utf8_lossy(&probe.stdout)
            .trim()
            .parse::<u64>()
            .unwrap()
    };
    assert!(
        frames("stealth.mp4") * 2 < frames("stealth-block6.mp4"),
        "the default block 4 must use well under half the frames of block 6"
    );
    success(cli(
        dir,
        &[
            "decode",
            "stealth-block6.mp4",
            "restored-block6.bin",
            "--password",
            "a",
        ],
    ));
    assert_eq!(fs::read(dir.join("restored-block6.bin")).unwrap(), data);

    // An odd block size is rejected up front.
    let odd = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth-odd.mp4",
            "--stealth",
            "dummy.mp4",
            "--stealth-block",
            "3",
            "--password",
            "a",
            "--pbkdf2-iterations",
            "1000",
        ],
    );
    assert!(!odd.status.success());
    let stderr = String::from_utf8_lossy(&odd.stderr);
    assert!(
        stderr.contains("--stealth-block must be an even"),
        "expected an even-block rejection, got: {stderr}"
    );
}

#[test]
fn stealth_round_trip_without_background_audio() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut seed = 0x517c_c0deu32;
    let data: Vec<u8> = (0..12_288u32)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    fs::write(dir.join("payload.bin"), &data).unwrap();

    // One second of 240x144 background video with an audio track, like the
    // audio test above; here the flag must keep the audio out entirely.
    success(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=240x144:rate=10:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                "dummy.mp4",
            ])
            .output()
            .unwrap(),
    );

    // --stealth-no-audio drops the background's audio stream; the data layer
    // must still restore byte for byte.
    let encoded = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth-silent.mp4",
            "--stealth",
            "dummy.mp4",
            "--stealth-no-audio",
            "--fps",
            "10",
            "--preset",
            "ultrafast",
            "--no-password",
        ],
    );
    success(encoded.clone());
    let stderr = String::from_utf8_lossy(&encoded.stderr);
    assert!(
        stderr.contains("without background audio"),
        "expected the no-audio note in the message, got: {stderr}"
    );
    let probe = Command::new("ffprobe")
        .current_dir(dir)
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=codec_type",
            "-of",
            "csv=p=0",
            "stealth-silent.mp4",
        ])
        .output()
        .unwrap();
    assert!(probe.status.success());
    assert_eq!(
        String::from_utf8_lossy(&probe.stdout).trim(),
        "",
        "the stealth output must not carry an audio stream"
    );

    // The config-file form of the switch does the same thing.
    fs::write(dir.join("file2video.conf"), "stealth_no_audio = on\n").unwrap();
    let configured = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth-silent-cfg.mp4",
            "--stealth",
            "dummy.mp4",
            "--fps",
            "10",
            "--preset",
            "ultrafast",
            "--no-password",
        ],
    );
    success(configured.clone());
    let stderr = String::from_utf8_lossy(&configured.stderr);
    assert!(
        stderr.contains("without background audio"),
        "expected the config's stealth_no_audio to apply, got: {stderr}"
    );
    success(cli(
        dir,
        &["decode", "stealth-silent.mp4", "restored-silent.bin"],
    ));
    assert_eq!(fs::read(dir.join("restored-silent.bin")).unwrap(), data);
    success(cli(
        dir,
        &[
            "decode",
            "stealth-silent-cfg.mp4",
            "restored-silent-cfg.bin",
        ],
    ));
    assert_eq!(fs::read(dir.join("restored-silent-cfg.bin")).unwrap(), data);
}

// Dense layers used to be encoded at CRF 18, which their narrow level spacing
// often did not survive: the video could not be restored at all.
#[test]
fn stealth_dense_defaults_to_a_restorable_quality() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut seed = 0x0bad_5eedu32;
    let data: Vec<u8> = (0..60_000u32)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    fs::write(dir.join("payload.bin"), &data).unwrap();
    success(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args(["-y", "-hide_banner", "-loglevel", "error", "-f", "lavfi"])
            .args(["-i", "testsrc2=size=640x360:rate=10:duration=1"])
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-pix_fmt", "yuv420p", "background.mp4"])
            .output()
            .unwrap(),
    );
    for (name, crf, flags) in [
        ("dense", "QP 13,", &[][..]),
        ("bright", "QP 19,", &["--stealth-intensity", "40"][..]),
        ("faint", "QP 7,", &["--stealth-intensity", "5"][..]),
        (
            "weak",
            "QP 17,",
            &["--stealth-intensity", "40", "--ecc-symbols", "8"][..],
        ),
        ("pairs", "CRF 12,", &["--stealth-block", "4"][..]),
        (
            "intra",
            "CRF 12,",
            &["--stealth-intensity", "40", "--intra"][..],
        ),
    ] {
        let video = format!("{name}.mp4");
        let restored = format!("{name}.bin");
        let mut args = vec!["encode", "payload.bin", &video, "--gpu", "off"];
        args.extend(["--stealth", "background.mp4", "--stealth-dense"]);
        args.extend(["--preset", "veryfast", "--no-password"]);
        args.extend(flags);
        let encoded = cli(dir, &args);
        success(encoded.clone());
        let stderr = String::from_utf8_lossy(&encoded.stderr);
        assert!(stderr.contains(crf), "expected {crf} in: {stderr}");
        assert!(!stderr.contains("too lossy"), "{stderr}");
        success(cli(dir, &["decode", &video, &restored]));
        assert_eq!(fs::read(dir.join(&restored)).unwrap(), data, "{name}");
    }
}

#[test]
fn the_robust_layer_survives_another_compression() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(60_000);
    fs::write(dir.join("payload.bin"), &data).unwrap();
    let ffmpeg = |args: &[&str]| {
        let mut command = Command::new("ffmpeg");
        command.current_dir(dir);
        command.args(["-y", "-hide_banner", "-loglevel", "error"]);
        success(command.args(args).output().unwrap());
    };
    let source = "testsrc2=size=640x360:rate=30:duration=1";
    ffmpeg(&["-f", "lavfi", "-i", source, "-pix_fmt", "yuv420p", "bg.mp4"]);
    for (preset, encoder, codec, most) in [
        ("veryfast", "libx264", "h264", 6.0),
        ("medium", "libx264", "h264", 6.0),
        ("vp9", "libvpx-vp9", "vp9", 2.6),
    ] {
        let video = format!("{preset}.mp4");
        let mut args = vec!["encode", "payload.bin", &video, "--no-password"];
        args.extend(["--stealth", "bg.mp4", "--stealth-intensity", "40"]);
        if codec == "h264" {
            args.extend(["--preset", preset]);
        }
        let encoded = cli(dir, &args);
        success(encoded.clone());
        let stderr = String::from_utf8_lossy(&encoded.stderr);
        assert!(stderr.contains("robust at intensity 40"), "{stderr}");
        let encoder = format!("Encoder: {encoder}");
        for detail in ["Runs on: CPU", &encoder, " Mbit/s), ", " fps, "] {
            assert!(stderr.contains(detail), "{detail}: {stderr}");
        }
        let size = fs::metadata(dir.join(&video)).unwrap().len();
        assert!(size as f64 <= most * data.len() as f64, "{size}");
        // The video itself, not only what another program makes of it.
        let restored = format!("{preset}.bin");
        let decoded = cli(dir, &["decode", &video, &restored]);
        success(decoded.clone());
        assert_eq!(fs::read(dir.join(&restored)).unwrap(), data, "{video}");
        let stderr = String::from_utf8_lossy(&decoded.stderr);
        assert!(stderr.contains(&format!("FFmpeg, {codec}")), "{stderr}");
        for quality in [["-crf", "28"], ["-qp", "38"]] {
            let copy = format!("{preset}{}.mp4", quality[0]);
            let mut args = vec!["-i", &video, "-c:v", "libx264", "-preset", "veryfast"];
            args.extend(quality);
            args.push(&copy);
            ffmpeg(&args);
            let restored = format!("{copy}.bin");
            let decoded = cli(dir, &["decode", &copy, &restored]);
            success(decoded.clone());
            assert_eq!(fs::read(dir.join(&restored)).unwrap(), data, "{copy}");
            let stderr = String::from_utf8_lossy(&decoded.stderr);
            for detail in ["Runs on: CPU", "Decoder: FFmpeg, h264", "Average speed: "] {
                assert!(stderr.contains(detail), "{detail}: {stderr}");
            }
        }
    }
}

// Long enough for several loops of the background and for a second key frame.
#[test]
fn the_dense_layer_is_small_over_many_frames() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(2_000_000);
    fs::write(dir.join("payload.bin"), &data).unwrap();
    success(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args(["-y", "-hide_banner", "-loglevel", "error", "-f", "lavfi"])
            .args(["-i", "testsrc2=size=242x146:rate=30:duration=3"])
            .args(["-f", "lavfi", "-i", "sine=duration=3"])
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-pix_fmt", "yuv420p", "background.mp4"])
            .output()
            .unwrap(),
    );
    let frames = 301;
    // The last one is measured below.
    for (options, frames, most) in [
        (
            &["--stealth-gaps", "--preset", "veryfast"][..],
            326,
            5_000_000,
        ),
        (&["--preset", "veryfast"], 283, 5_000_000),
        (&["--stealth-gaps", "--h264"], 326, 5_000_000),
        // Newer versions of FFmpeg need up to 1% more for the background.
        (&[], frames, 2_700_000),
    ] {
        let _ = fs::remove_file(dir.join("video.mp4"));
        let _ = fs::remove_file(dir.join("restored.bin"));
        let mut args = vec!["encode", "payload.bin", "video.mp4", "--no-password"];
        args.extend(["--stealth", "background.mp4", "--stealth-dense"]);
        args.extend(options);
        args.extend(["--stealth-intensity", "40"]);
        let encoded = cli(dir, &args);
        success(encoded.clone());
        let stderr = String::from_utf8_lossy(&encoded.stderr);
        assert!(
            stderr.contains(&format!("writing {frames} frames")),
            "{stderr}"
        );
        let size = fs::metadata(dir.join("video.mp4")).unwrap().len();
        assert!(size < most, "{size}");
        success(cli(dir, &["decode", "video.mp4", "restored.bin"]));
        assert_eq!(fs::read(dir.join("restored.bin")).unwrap(), data);
    }

    // The noise is about as strong in every frame, so it does not blink.
    // FFmpeg repeats the background here too, because newer versions show its
    // last frame twice.
    let count = frames.to_string();
    let brightness = |name: &str, repeat: &str| {
        let output = Command::new("ffmpeg")
            .current_dir(dir)
            .args(["-hide_banner", "-loglevel", "error"])
            .args(["-stream_loop", repeat, "-i", name])
            .args(["-map", "0:v", "-vf", "scale=240:144:flags=bicubic"])
            .args(["-r", "30", "-fps_mode", "cfr", "-frames:v", &count])
            .args(["-f", "rawvideo", "-pix_fmt", "yuv420p", "-"])
            .output()
            .unwrap();
        success(output.clone());
        output.stdout
    };
    let frame = 240 * 144 * 3 / 2;
    let (video, background) = (
        brightness("video.mp4", "0"),
        brightness("background.mp4", "-1"),
    );
    let noise: Vec<f64> = video
        .chunks_exact(frame)
        .zip(background.chunks_exact(frame))
        .map(|(a, b)| {
            let pixels = a.iter().zip(b).take(240 * 144);
            pixels.map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>()
        })
        .collect();
    assert_eq!(noise.len(), frames);
    let average = noise.iter().sum::<f64>() / noise.len() as f64;
    for (index, value) in noise.iter().enumerate() {
        let ratio = value / average;
        assert!((0.8..1.25).contains(&ratio), "frame {index}: {ratio}");
    }
}

#[test]
fn stealth_dense_with_configured_intensity_round_trips() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut seed = 0x51de_c0deu32;
    let data: Vec<u8> = (0..12_288u32)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    fs::write(dir.join("payload.bin"), &data).unwrap();

    // One second of 240x144 background; both intensity and dense mode come
    // from the config file and the CLI must win over them.
    fs::write(
        dir.join("file2video.conf"),
        "stealth_intensity = 5\nstealth_dense = off\nstealth_block = 6\n",
    )
    .unwrap();
    success(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=240x144:rate=10:duration=1",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "background.mp4",
            ])
            .output()
            .unwrap(),
    );
    let encoded = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth-dense.mp4",
            "--stealth",
            "background.mp4",
            "--stealth-dense",
            "--stealth-intensity",
            "35",
            "--fps",
            "10",
            "--preset",
            "ultrafast",
            "--no-password",
        ],
    );
    success(encoded.clone());
    let stderr = String::from_utf8_lossy(&encoded.stderr);
    assert!(
        stderr.contains("dense") && stderr.contains("intensity 35"),
        "expected the dense mode and the explicit intensity in the message, got: {stderr}"
    );

    // Blind decode: no flags at all; the decoder probes the symbol depth
    // and measures the intensity from the anchor blocks.
    success(cli(
        dir,
        &["decode", "stealth-dense.mp4", "restored-dense.bin"],
    ));
    assert_eq!(fs::read(dir.join("restored-dense.bin")).unwrap(), data);

    // Dense doubles the payload per frame, so it needs fewer frames than
    // the default depth for the same file.
    let frames = |file: &str| {
        let probe = Command::new("ffprobe")
            .current_dir(dir)
            .args(["-v", "error", "-count_frames", "-select_streams", "v:0"])
            .args([
                "-show_entries",
                "stream=nb_read_frames",
                "-of",
                "csv=p=0",
                file,
            ])
            .output()
            .unwrap();
        assert!(probe.status.success());
        String::from_utf8_lossy(&probe.stdout)
            .trim()
            .parse::<u64>()
            .unwrap()
    };
    let default_encode = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth-default.mp4",
            "--stealth",
            "background.mp4",
            "--fps",
            "10",
            "--preset",
            "ultrafast",
            "--no-password",
        ],
    );
    success(default_encode);
    assert!(
        frames("stealth-dense.mp4") < frames("stealth-default.mp4"),
        "dense mode must fit the payload in fewer frames"
    );
    // The config-driven intensity (5) and dense off must hold when no flag
    // overrides them; a mild layer still restores byte-identically.
    let mild_encode = cli(
        dir,
        &[
            "encode",
            "payload.bin",
            "stealth-mild.mp4",
            "--stealth",
            "background.mp4",
            "--fps",
            "10",
            "--preset",
            "ultrafast",
            "--no-password",
        ],
    );
    success(mild_encode.clone());
    success(cli(
        dir,
        &["decode", "stealth-mild.mp4", "restored-mild.bin"],
    ));
    assert_eq!(fs::read(dir.join("restored-mild.bin")).unwrap(), data);
    let mild_stderr = String::from_utf8_lossy(&mild_encode.stderr);
    assert!(
        mild_stderr.contains("block 6"),
        "expected the config's stealth_block to apply, got: {mild_stderr}"
    );
}

#[test]
fn a_direct_video_is_small_and_survives_damage() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(2_000_000);
    fs::write(dir.join("in.bin"), &data).unwrap();
    success(cli(
        dir,
        &[
            "encode",
            "in.bin",
            "out.mp4",
            "--no-password",
            "--fps",
            "25",
        ],
    ));
    let mut video = fs::read(dir.join("out.mp4")).unwrap();
    assert!(video.len() < data.len() * 105 / 100, "{}", video.len());

    let probe = Command::new("ffprobe")
        .current_dir(dir)
        .args(["-v", "error", "-count_frames", "-show_entries"])
        .args([
            "stream=avg_frame_rate,nb_read_frames",
            "-of",
            "csv=p=0",
            "out.mp4",
        ])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "25/1,21");
    assert!(probe.stderr.is_empty());

    // Damaged pixels, and the header of the first frame.
    let header = video
        .windows(6)
        .position(|bytes| bytes == b"F2VRAW")
        .unwrap();
    video[header] ^= 1;
    for at in (100_000..1_900_000).step_by(20_011) {
        video[at] ^= 0x40;
    }
    fs::write(dir.join("damaged.mp4"), &video).unwrap();
    success(cli(dir, &["decode", "damaged.mp4", "back.bin"]));
    assert!(fs::read(dir.join("back.bin")).unwrap() == data);

    // Too much of it is an error, not a wrong file.
    video[1_000_000..1_000_100].fill(7);
    fs::write(dir.join("broken.mp4"), &video).unwrap();
    assert!(
        !cli(dir, &["decode", "broken.mp4", "no.bin"])
            .status
            .success()
    );
    assert!(!dir.join("no.bin").exists());
}

// These kinds are made and read by file2video alone.
#[test]
fn some_videos_need_no_ffmpeg() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = b"many words that can become much smaller, ".repeat(9_000);
    fs::write(dir.join("in.txt"), &data).unwrap();
    let missing = ["--ffmpeg", "no-ffmpeg", "--ffprobe", "no-ffprobe"];
    let run = |args: &[&str]| cli(dir, &[&missing[..], args].concat());
    success(run(&["encode", "in.txt", "out.mp4", "--password", "x"]));
    assert!(fs::metadata(dir.join("out.mp4")).unwrap().len() < data.len() as u64);
    assert!(
        !run(&["decode", "out.mp4", "no.txt", "--password", "y"])
            .status
            .success()
    );
    assert!(!dir.join("no.txt").exists());
    success(run(&["decode", "out.mp4", "back.txt", "--password", "x"]));
    assert!(fs::read(dir.join("back.txt")).unwrap() == data);

    success(run(&[
        "encode",
        "in.txt",
        "online.mp4",
        "--no-password",
        "--online",
    ]));
    success(cli(dir, &["decode", "online.mp4", "online.txt"]));
    assert!(fs::read(dir.join("online.txt")).unwrap() == data);

    // FFmpeg reads both without any complaint, and still finds the file after
    // it wrote the video again.
    for name in ["out", "online"] {
        let output = Command::new("ffmpeg")
            .current_dir(dir)
            .args(["-v", "warning", "-i", &format!("{name}.mp4")])
            .args(["-c", "copy", &format!("{name}-copy.mkv")])
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
        let (copy, back) = (format!("{name}-copy.mkv"), format!("{name}-copy.txt"));
        success(cli(dir, &["decode", &copy, &back, "--password", "x"]));
        assert!(fs::read(dir.join(&back)).unwrap() == data);
    }
}

// What websites do: other codecs and containers, few bits, other sizes and
// frame rates, and missing frames.
#[test]
fn online_videos_survive_websites() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(9_000);
    fs::write(dir.join("payload.bin"), &data).unwrap();
    let ffmpeg = |args: &[&str]| {
        let mut command = Command::new("ffmpeg");
        command.current_dir(dir);
        command.args(["-y", "-hide_banner", "-loglevel", "error"]);
        success(command.args(args).output().unwrap());
    };
    let picture = "testsrc2=size=640x360:rate=30:duration=1";
    let sound = "sine=duration=1";
    ffmpeg(&[
        "-f", "lavfi", "-i", picture, "-f", "lavfi", "-i", sound, "-pix_fmt", "yuv420p", "bg.mp4",
    ]);
    let encode: [&[&str]; 4] = [
        &["--width", "640", "--height", "360"],
        &["--stealth", "bg.mp4"],
        &["--width", "640", "--height", "360", "--h264"],
        &["--stealth", "bg.mp4", "--h264", "--optimise", "fastest"],
    ];
    let limit = [
        "-c:v", "libx264", "-b:v", "500k", "-maxrate", "750k", "-bufsize", "1000k",
    ];
    let vp9 = [
        "-c:v",
        "libvpx-vp9",
        "-crf",
        "50",
        "-b:v",
        "0",
        "-deadline",
        "realtime",
    ];
    let vp9 = [&vp9[..], &["-cpu-used", "8", "-c:a", "libopus"]].concat();
    let smaller = ["-vf", "scale=426:240,fps=25", "-crf", "30"];
    let dropped = ["-vf", "select=mod(n\\,5)*gt(mod(n\\,90)\\,9)", "-crf", "34"];
    let websites: [(&str, &[&str]); 4] = [
        ("limit.mp4", &limit),
        ("vp9.webm", &vp9),
        ("smaller.mp4", &smaller),
        ("dropped.mkv", &dropped),
    ];
    for (index, options) in encode.into_iter().enumerate() {
        let video = format!("{index}.mp4");
        let mut args = vec!["encode", "payload.bin", &video, "--no-password", "--online"];
        args.extend(options);
        let encoded = cli(dir, &args);
        success(encoded.clone());
        let stderr = String::from_utf8_lossy(&encoded.stderr);
        assert_eq!(stderr.contains("libx264"), index == 3, "{stderr}");
        let restored = format!("{index}.bin");
        success(cli(dir, &["decode", &video, &restored]));
        assert_eq!(fs::read(dir.join(&restored)).unwrap(), data);
        for (name, options) in websites {
            let copy = format!("{index}-{name}");
            let mut args = vec!["-i", &video];
            args.extend(options);
            args.push(&copy);
            ffmpeg(&args);
            let restored = format!("{copy}.bin");
            success(cli(dir, &["decode", &copy, &restored]));
            assert_eq!(fs::read(dir.join(&restored)).unwrap(), data, "{copy}");
        }
    }
    // An unusual size is not found after a change, but it can be given.
    let unusual = ["--width", "640", "--height", "400"];
    let encode = ["encode", "payload.bin", "unusual.mp4", "--no-password"];
    let output = cli(dir, &[&encode[..], &["--online"], &unusual].concat());
    success(output.clone());
    let hint = "--width 640 --height 400";
    assert!(String::from_utf8_lossy(&output.stderr).contains(hint));
    ffmpeg(&["-i", "unusual.mp4", "-vf", "scale=320:200", "half.mp4"]);
    let output = cli(dir, &["decode", "half.mp4", "half.bin"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("in an unusual size"));
    success(cli(
        dir,
        &[&["decode", "half.mp4", "half.bin"], &unusual[..]].concat(),
    ));
    assert_eq!(fs::read(dir.join("half.bin")).unwrap(), data);
    let small = [
        "--width",
        "320",
        "--height",
        "240",
        "--no-password",
        "--online",
    ];
    let output = cli(
        dir,
        &[&["encode", "payload.bin", "small.mp4"], &small[..]].concat(),
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("too small for --online"));
}

/// Long videos for websites are read in sections, several at the same time, and
/// first with only some of the frames.
#[test]
fn long_online_videos_are_read_in_sections() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(110_000);
    fs::write(dir.join("payload.bin"), &data).unwrap();
    background(dir, "bg.mp4", "testsrc2");
    let encode = ["encode", "payload.bin", "video.mp4", "--no-password"];
    let options = ["--online", "--stealth", "bg.mp4", "--verify"];
    success(cli(dir, &[&encode[..], &options].concat()));
    let sections = "sections of the video at the same time";
    let mostly_black = "drawbox=c=black:t=fill:enable='between(t,20,24)*lt(mod(n,14),12)'";
    let copies: [(&str, &[&str], bool, bool); 4] = [
        ("good.mp4", &["-crf", "26", "-g", "150"], true, false),
        (
            "good.mkv",
            &["-crf", "26", "-g", "150", "-bf", "0"],
            true,
            false,
        ),
        // For four seconds, only the last two frames of a picture show it.
        (
            "hurt.mp4",
            &["-crf", "18", "-g", "150", "-vf", mostly_black],
            true,
            true,
        ),
        // This one can only be read from the start.
        (
            "single.mp4",
            &["-crf", "26", "-g", "99999", "-sc_threshold", "0"],
            false,
            false,
        ),
    ];
    std::thread::scope(|scope| {
        for (name, options, parts, damaged) in copies {
            let data = &data;
            scope.spawn(move || {
                let mut command = Command::new("ffmpeg");
                command.current_dir(dir).args(["-loglevel", "error"]);
                command.args(["-i", "video.mp4", "-c:v", "libx264"]);
                command.args(["-preset", "veryfast", "-threads", "1"]);
                success(command.args(options).arg(name).output().unwrap());
                let (restored, log) = (format!("{name}.bin"), format!("{name}.txt"));
                let option = format!("--log={log}");
                success(cli(dir, &["decode", name, &restored, &option]));
                assert!(fs::read(dir.join(&restored)).unwrap() == *data, "{name}");
                let log = fs::read_to_string(dir.join(&log)).unwrap();
                assert_eq!(log.contains(sections), parts, "{log}");
                let all = log.contains("from here on all frames are read");
                assert_eq!(all, damaged, "{log}");
                assert!(!log.contains("Trying again"), "{log}");
            });
        }
    });

    // When the sections cannot be read, reading from start to end still works.
    #[cfg(unix)]
    std::thread::scope(|scope| {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Stdio;
        // For which arguments a program does something else, what that is, and
        // whether it was tried to read sections.
        let ffmpeg = ("ffmpeg", "-seek_timestamp", true);
        let ffprobe = ("ffprobe", ",15%+", false);
        let scripts = [
            // Not enough processes, for example.
            ("fails", ffmpeg, "exit 1"),
            // Stops halfway.
            ("stops", ffmpeg, r#"ffmpeg "$@" | head -c 9000000; exit 1"#),
            // Nobody may wait for the sections after the one that fails.
            (
                "hangs",
                ffmpeg,
                r#"case "$*" in *"-ss 1"*) sleep 1; exit 1;; esac; exec sleep 600"#,
            ),
            // Stopping the script does not stop what it started.
            (
                "wrapped",
                ffmpeg,
                r#"case "$*" in *"-ss 1"*) sleep 1; exit 1;; esac; sleep 200 2>/dev/null; exit 1"#,
            ),
            // Gives all frames, but never ends.
            ("stays", ffmpeg, r#"ffmpeg "$@"; exec >&-; exec sleep 600"#),
            // The same, and something else may still report an error.
            (
                "leaves",
                ffmpeg,
                r#"sleep 200 >/dev/null & ffmpeg "$@"; exec >&-; exec sleep 600"#,
            ),
            // Gives nothing at all, also for the sections that are needed.
            ("sleeps", ffmpeg, "exec sleep 600"),
            ("silent", ffprobe, "exec >&-; exec sleep 600"),
        ];
        for (name, (real, option, sectioned), script) in scripts {
            let data = &data;
            scope.spawn(move || {
                let path = dir.join(name);
                let script = format!(
                    "#!/bin/sh\ncase \"$*\" in *{option}*) ;; *) exec {real} \"$@\";; esac\n{script}\n"
                );
                fs::write(&path, script).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
                let program = |program: &str| {
                    let chosen = if program == real {
                        path.to_str().unwrap()
                    } else {
                        program
                    };
                    format!("--{program}={chosen}")
                };
                let (restored, log) = (format!("{name}.bin"), format!("{name}.txt"));
                let started = std::time::Instant::now();
                // Without pipes: on macOS a program that starts at the same
                // moment can inherit one, and then this would wait until the
                // `sleep` of another script ends.
                let status = Command::new(env!("CARGO_BIN_EXE_file2video"))
                    .current_dir(dir)
                    .args(["--threads", "2", &program("ffmpeg"), &program("ffprobe")])
                    .args(["decode", "good.mp4", &restored])
                    .arg(format!("--log={log}"))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .unwrap();
                let took = started.elapsed();
                let log = fs::read_to_string(dir.join(&log)).unwrap();
                assert!(status.success(), "{name}: {log}");
                assert!(took.as_secs() < 150, "{name} took {took:?}: {log}");
                assert!(fs::read(dir.join(&restored)).unwrap() == *data, "{name}");
                assert_eq!(log.contains(sections), sectioned, "{log}");
                assert_eq!(log.contains("Trying again"), sectioned, "{log}");
            });
        }
    });
}

fn noise(length: usize) -> Vec<u8> {
    let mut seed = 0x1357_9bdfu32;
    (0..length)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect()
}

fn background(dir: &Path, name: &str, source: &str) {
    success(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args(["-y", "-hide_banner", "-loglevel", "error", "-f", "lavfi"])
            .args(["-i", &format!("{source}=size=320x240:rate=10:duration=1")])
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-pix_fmt", "yuv420p", name])
            .output()
            .unwrap(),
    );
}

#[test]
fn optimise_measures_stealth_per_background_and_layer() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(40_000);
    fs::write(dir.join("payload.bin"), &data).unwrap();
    background(dir, "one.mp4", "testsrc2");
    background(dir, "two.mp4", "smptebars");
    let encode = |output: &str, background: &str, flags: &[&str]| {
        let mut args = vec!["encode", "payload.bin", output, "--no-password"];
        args.extend(["--gpu", "off", "--stealth", background]);
        args.extend(flags);
        let done = cli(dir, &args);
        let text = String::from_utf8_lossy(&done.stderr).into_owned();
        success(done);
        text
    };
    // VP9 is always written in the same way.
    let smallest = ["--stealth-dense", "--optimise", "smallest"];
    let vp9 = encode("0.mp4", "one.mp4", &smallest);
    assert!(
        vp9.contains(", VP9, ") && !vp9.contains("Measuring"),
        "{vp9}"
    );
    let smallest = ["--stealth-dense", "--h264", "--optimise", "smallest"];
    let first = encode("1.mp4", "one.mp4", &smallest);
    assert!(first.contains("Measuring 5 encoders"), "{first}");
    assert!(first.contains("Optimised for smallest: cpu"), "{first}");
    assert!(first.contains(" QP ") && !first.contains("CRF"), "{first}");
    // Another target reuses the measurements of the same background.
    let fastest = ["--stealth-dense", "--h264", "--optimise", "fastest"];
    let second = encode("2.mp4", "one.mp4", &fastest);
    assert!(!second.contains("Measuring"), "{second}");
    assert!(second.contains("Optimised for fastest: cpu"), "{second}");
    // Another background, or a fixed preset, is a different question.
    let preset = [&fastest[..], &["--preset", "ultrafast"]].concat();
    let third = encode("3.mp4", "two.mp4", &preset);
    assert!(third.contains("Measuring 1 encoders"), "{third}");
    assert!(third.contains("with preset ultrafast"), "{third}");
    for name in ["0", "1", "2", "3"] {
        let restored = format!("{name}.bin");
        success(cli(dir, &["decode", &format!("{name}.mp4"), &restored]));
        assert_eq!(fs::read(dir.join(&restored)).unwrap(), data);
    }

    // Only stealth is measured so far, and measuring the regular format
    // keeps the stealth results.
    let rows = || {
        let text = fs::read_to_string(dir.join("file2video-calibration.conf")).unwrap();
        let count = |key: &str| text.lines().filter(|line| line.starts_with(key)).count();
        (count("measured = "), count("stealth = "))
    };
    assert_eq!(rows(), (0, 6));
    let output = cli(
        dir,
        &[
            "benchmark",
            "payload.bin",
            "--gpu",
            "off",
            "--preset",
            "ultrafast",
            "--json",
        ],
    );
    let answer = String::from_utf8(output.stdout.clone()).unwrap();
    assert!(answer.starts_with("{\"ok\":true") && answer.lines().count() == 1);
    success(output);
    assert_eq!(rows(), (4, 6));
}

/// Runs the program the way its window does.
fn worker(dir: &Path, args: &[&str]) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_file2video"))
        .current_dir(dir)
        .args(args)
        .arg("--no-download")
        .env("FILE2VIDEO_WORKER", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn the_window_talks_to_its_worker() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(500_000);
    fs::write(dir.join("payload.bin"), &data).unwrap();
    let run = |args: &[&str], password: &str| {
        let mut child = worker(dir, args);
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(password.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        // Closing stdin would cancel the job, so keep it until the end.
        let output = child.wait_with_output().unwrap();
        drop(stdin);
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), text)
    };
    let encode = ["encode", "payload.bin", "video.mp4", "--gpu", "off"];
    let (ok, text) = run(&encode, "s3cret");
    assert!(ok, "{text}");
    assert!(text.contains("@progress\t"), "{text}");
    assert!(text.contains("@live\tData\t"), "{text}");
    assert!(
        text.contains("@detail\tYour file\tName\tpayload.bin"),
        "{text}"
    );
    assert!(text.contains("@done\tvideo.mp4"), "{text}");

    let decode = ["decode", "video.mp4", ".", "--restore-name"];
    let (ok, text) = run(&decode, "");
    assert!(!ok && text.contains("protected with a password"), "{text}");
    let (ok, text) = run(&decode, "wrong");
    assert!(!ok && text.contains("authentication failed"), "{text}");
    // The original is still there, so the copy gets a free name.
    let (ok, text) = run(&decode, "s3cret");
    assert!(ok && text.contains("payload (2).bin"), "{text}");
    assert_eq!(fs::read(dir.join("payload (2).bin")).unwrap(), data);
}

#[test]
fn a_closed_window_cancels_the_job_and_leaves_no_files() {
    use std::io::{BufRead, BufReader, Write};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("payload.bin"), noise(60_000_000)).unwrap();
    let mut child = worker(
        dir,
        &[
            "encode",
            "payload.bin",
            "video.mp4",
            // A regular video would be ready before the window is closed.
            "--cells",
            "--gpu",
            "off",
            "--no-password",
        ],
    );
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"\n").unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap().starts_with("@progress")));
    drop(stdin);
    let rest: Vec<String> = lines.map(Result::unwrap).collect();
    assert!(!child.wait().unwrap().success());
    assert!(rest.last().unwrap().contains("cancelled"), "{rest:?}");
    let left: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["payload.bin"]);
}

#[test]
fn the_log_never_changes_a_file_of_the_job() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let name = "file2video-log.txt";
    fs::write(dir.join(name), b"my own notes").unwrap();
    let output = cli(dir, &["encode", name, "out.mp4", "--no-password", "--log"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("one of the files of this job"));
    assert_eq!(fs::read(dir.join(name)).unwrap(), b"my own notes");
    // Another name for the same file, and a file that is read by itself.
    fs::hard_link(dir.join(name), dir.join("link.txt")).unwrap();
    fs::write(dir.join("file2video.conf"), "fps = 30\n").unwrap();
    for other in ["link.txt", "file2video.conf"] {
        let before = fs::read(dir.join(other)).unwrap();
        let log = format!("--log={other}");
        let output = cli(dir, &["encode", name, "out.mp4", "--no-password", &log]);
        assert!(!output.status.success(), "{other}");
        assert_eq!(fs::read(dir.join(other)).unwrap(), before, "{other}");
    }
    // Nor a file in a folder.
    fs::create_dir_all(dir.join("album/sub")).unwrap();
    fs::write(dir.join("album/sub/a.txt"), b"words").unwrap();
    fs::hard_link(dir.join("album/sub/a.txt"), dir.join("run.log")).unwrap();
    for log in ["album/sub/a.txt", "album/new.txt", "run.log"] {
        let log = format!("--log={log}");
        for command in [
            &["encode", "album", "out.mp4", "--no-password"][..],
            &["estimate", "album"],
            &["verify", "out.mp4", "--original", "album"],
        ] {
            let text = failure(cli(dir, &[command, &[&log]].concat()));
            assert!(text.contains("one of the files of this job"), "{text}");
        }
    }
    assert_eq!(fs::read(dir.join("run.log")).unwrap(), b"words");
    assert!(!dir.join("album/new.txt").exists());
    // Nor the file that the job makes, whether it exists already or not.
    #[cfg(unix)]
    std::os::unix::fs::symlink("new.mp4", dir.join("new.txt")).unwrap();
    fs::write(dir.join("old.mp4"), b"an older video").unwrap();
    fs::hard_link(dir.join("old.mp4"), dir.join("old.txt")).unwrap();
    for (output, log) in [
        ("old.mp4", "old.mp4"),
        ("old.mp4", "old.txt"),
        ("new.mp4", "./new.mp4"),
        #[cfg(unix)]
        ("new.mp4", "new.txt"),
    ] {
        let log = format!("--log={log}");
        for command in ["encode", "decode"] {
            let result = cli(dir, &[command, name, output, &log]);
            assert!(!result.status.success(), "{command} {output} {log}");
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(stderr.contains("one of the files of this job"), "{stderr}");
        }
    }
    assert_eq!(fs::read(dir.join("old.mp4")).unwrap(), b"an older video");
    assert!(!dir.join("new.mp4").exists());
}

#[test]
fn the_log_has_everything_except_the_password() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("in.bin"), b"some data").unwrap();
    let password = "correct horse";
    success(cli(
        dir,
        &[
            "encode",
            "in.bin",
            "out.mp4",
            "--password",
            password,
            "--gpu",
            "off",
            "--cells",
            "--log",
        ],
    ));
    let log = fs::read_to_string(dir.join("file2video-log.txt")).unwrap();
    for part in ["=== file2video", "Running: ", "libx264", "--password ***"] {
        assert!(log.contains(part), "{part} is missing in:\n{log}");
    }
    let video = fs::metadata(dir.join("out.mp4")).unwrap().len();
    let ratio = format!("{:.2}x the file size.", video as f64 / 9.0);
    assert!(log.contains(&ratio), "{ratio} is missing in:\n{log}");

    // A second run is added to the file, also when it fails.
    let equals = format!("--password=wrong {password}");
    let output = cli(
        dir,
        &[
            "decode",
            "out.mp4",
            "back.bin",
            &equals,
            "--log=file2video-log.txt",
        ],
    );
    assert!(!output.status.success());
    let log = fs::read_to_string(dir.join("file2video-log.txt")).unwrap();
    assert_eq!(log.matches("=== file2video").count(), 2);
    assert!(log.contains("Error: ") && log.contains("authentication failed"));
    assert!(!log.contains(password));
}

#[cfg(target_os = "linux")]
#[test]
fn without_a_screen_the_help_is_shown() {
    let output = Command::new(env!("CARGO_BIN_EXE_file2video"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stdout).contains("Usage: file2video"));
}

#[test]
fn every_file_size_and_kind_restores() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    // The unprotected header, the padding behind the data and flat areas
    // inside it each made x264 output that could not be restored.
    let random = noise(1_500_000);
    let runs: Vec<u8> = random
        .chunks(300)
        .flat_map(|chunk| {
            let n = 1 + usize::from(chunk[0]);
            chunk[..n].iter().copied().chain(vec![0; 300 - n])
        })
        .take(600_000)
        .collect();
    let mut cases: Vec<(&str, &[u8], &[&str])> = [200_000, 300_000, 420_000, 1_500_000]
        .into_iter()
        .map(|n| ("random", &random[..n], &["--cells"] as &[&str]))
        .collect();
    cases.extend([
        (
            "random",
            &random[..420_000],
            ["--preset", "veryfast", "--intra"].as_slice(),
        ),
        ("runs", &runs, &["--cells"]),
        ("runs", &runs, &["--chroma"]),
        // Without a video encoder: one byte, a frame that is exactly full,
        // and data full of zeros.
        ("random", &random[..1], &[]),
        ("random", &random[..], &[]),
        ("random", &random[..500_000], &["--ecc-symbols", "20"]),
        ("runs", &runs, &["--width", "2600", "--height", "2200"]),
        ("runs", &runs, &["--intra", "--preset", "veryfast"]),
    ]);
    for (index, (kind, data, options)) in cases.into_iter().enumerate() {
        let name = format!("{index}.bin");
        let (video, output) = (format!("{index}.mp4"), format!("{index}.out"));
        fs::write(dir.join(&name), data).unwrap();
        let mut args = vec!["encode", &name, &video, "--no-password", "--gpu", "off"];
        args.extend(options);
        success(cli(dir, &args));
        let decoded = cli(dir, &["decode", &video, &output]);
        assert!(
            decoded.status.success() && fs::read(dir.join(&output)).unwrap() == data,
            "{kind} {} bytes {options:?}: {}",
            data.len(),
            String::from_utf8_lossy(&decoded.stderr)
        );
    }
}

fn failure(output: Output) -> String {
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_file_in_several_videos_comes_back() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(250_000);
    fs::write(dir.join("data.bin"), &data).unwrap();
    fs::write(dir.join("password.txt"), "secret").unwrap();
    let encode = [
        "encode",
        "data.bin",
        "video.mp4",
        "--split",
        "100KB",
        "--verify",
        "--password-file",
        "password.txt",
        "--pbkdf2-iterations",
        "1000",
    ];
    success(cli(dir, &encode));
    let part = |number: u32| dir.join(format!("video.part{number}of3.mp4"));
    assert!((1..=3).all(|number| part(number).exists()));
    assert!(!dir.join("video.mp4.file2video-resume").exists());
    // Existing videos are never replaced.
    assert!(failure(cli(dir, &encode)).contains("already exists"));

    // Without the second part. It has another name now, as after a download.
    fs::rename(part(2), dir.join("abc.mp4")).unwrap();
    fs::create_dir(dir.join("out")).unwrap();
    let password = ["--password-file", "password.txt"];
    let decode = |videos: &[&str]| {
        let mut arguments = vec!["decode"];
        arguments.extend(videos);
        arguments.push("out");
        arguments.extend(password);
        cli(dir, &arguments)
    };
    let text = failure(decode(&["video.part3of3.mp4"]));
    assert!(text.contains("the video of part 2 (of 3)"), "{text}");
    assert!(!dir.join("out/data.bin").exists());
    // The other parts do not have to be restored again.
    success(decode(&["abc.mp4"]));
    assert_eq!(fs::read(dir.join("out/data.bin")).unwrap(), data);
    assert_eq!(fs::read_dir(dir.join("out")).unwrap().count(), 1);

    // All at once, in any order, and to a file with another name.
    let output = cli(
        dir,
        &[
            "decode",
            "video.part3of3.mp4",
            "abc.mp4",
            "again.bin",
            password[0],
            password[1],
        ],
    );
    success(output);
    assert_eq!(fs::read(dir.join("again.bin")).unwrap(), data);
}

#[test]
fn a_split_job_continues_where_it_stopped() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(300_000);
    fs::write(dir.join("data.bin"), &data).unwrap();
    let encode = |split: &str| {
        cli(
            dir,
            &[
                "encode",
                "data.bin",
                "v.mp4",
                "--no-password",
                "--split",
                split,
            ],
        )
    };
    let resume = dir.join("v.mp4.file2video-resume");
    success(encode("100000"));
    let first = fs::read(dir.join("v.part1of3.mp4")).unwrap();
    for number in 1..=3 {
        fs::remove_file(dir.join(format!("v.part{number}of3.mp4"))).unwrap();
    }

    // Stop the job as soon as the first part is there.
    let mut child = worker(
        dir,
        &[
            "encode",
            "data.bin",
            "v.mp4",
            "--no-password",
            "--split",
            "100000",
        ],
    );
    let mut stdin = child.stdin.take().unwrap();
    std::io::Write::write_all(&mut stdin, b"\n").unwrap();
    for _ in 0..2000 {
        if dir.join("v.part1of3.mp4").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    // It may have been faster than this test.
    if resume.exists() {
        let made = fs::metadata(dir.join("v.part1of3.mp4")).unwrap();
        assert!(failure(encode("200000")).contains("--split 100000"));
        success(encode("100000"));
        let kept = fs::metadata(dir.join("v.part1of3.mp4")).unwrap();
        assert_eq!(made.modified().unwrap(), kept.modified().unwrap());
        assert!(!resume.exists());
    }
    // Every job has its own number, so parts of two jobs never mix.
    assert_ne!(fs::read(dir.join("v.part1of3.mp4")).unwrap(), first);
    success(cli(dir, &["decode", "v.part2of3.mp4", "back.bin"]));
    assert_eq!(fs::read(dir.join("back.bin")).unwrap(), data);
}

#[test]
fn a_video_is_checked_and_described_without_restoring_it() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut data = noise(200_000);
    fs::write(dir.join("data.bin"), &data).unwrap();
    // Two ways to protect the password; older versions know the second.
    success(cli(
        dir,
        &["encode", "data.bin", "a.mp4", "--password", "secret"],
    ));
    success(cli(
        dir,
        &[
            "encode",
            "data.bin",
            "b.mp4",
            "--cells",
            "--password",
            "secret",
        ],
    ));
    let info = |arguments: &[&str]| {
        let output = cli(dir, arguments);
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let text = info(&["info", "a.mp4"]);
    assert!(text.contains("Argon2id") && !text.contains("data.bin"));
    assert!(info(&["info", "b.mp4"]).contains("600,000 rounds of PBKDF2"));
    let text = info(&["info", "a.mp4", "--password", "secret"]);
    assert!(
        text.contains("data.bin") && text.contains("200,000 bytes"),
        "{text}"
    );
    let text = failure(cli(dir, &["info", "a.mp4", "--password", "wrong"]));
    assert!(text.contains("authentication failed"), "{text}");

    let check = |more: &[&str]| {
        let mut arguments = vec!["verify", "a.mp4", "b.mp4", "--password", "secret"];
        arguments.extend(more);
        cli(dir, &arguments)
    };
    success(check(&[]));
    success(check(&["--original", "data.bin"]));
    data[150_000] ^= 1;
    fs::write(dir.join("other.bin"), &data).unwrap();
    let text = failure(check(&["--original", "other.bin"]));
    assert!(text.contains("the same bytes"), "{text}");
    let count = fs::read_dir(dir).unwrap().count();
    assert_eq!(count, 4, "checking leaves no files");
}

#[test]
fn stealth_and_online_videos_are_split_and_checked() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    background(dir, "bg.mp4", "testsrc2");
    let data = noise(40_000);
    fs::write(dir.join("data.bin"), &data).unwrap();
    for (name, options) in [
        ("grey", &["--online"][..]),
        ("web", &["--online", "--stealth", "bg.mp4"]),
        ("dense", &["--stealth", "bg.mp4", "--stealth-dense"]),
    ] {
        let video = format!("{name}.mp4");
        let mut arguments = vec!["encode", "data.bin", &video, "--no-password"];
        arguments.extend(["--split", "25000", "--verify"]);
        arguments.extend(options);
        success(cli(dir, &arguments));
        let restored = format!("{name}.bin");
        success(cli(
            dir,
            &["decode", &format!("{name}.part1of2.mp4"), &restored],
        ));
        assert_eq!(fs::read(dir.join(restored)).unwrap(), data);
    }
    // A small file needs no parts, also with this option.
    success(cli(
        dir,
        &[
            "encode",
            "data.bin",
            "tube.mp4",
            "--no-password",
            "--online",
            "--split",
            "youtube",
        ],
    ));
    assert!(dir.join("tube.mp4").exists());
    let text = failure(cli(
        dir,
        &[
            "encode",
            "data.bin",
            "x.mp4",
            "--no-password",
            "--split",
            "youtube",
        ],
    ));
    assert!(text.contains("--online"), "{text}");
}

#[test]
fn an_example_shows_the_pattern() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    background(dir, "bg.mp4", "testsrc2");
    let difference = |strength: &str, more: &[&str]| {
        let name = format!("{strength}{}.ppm", more.len());
        let mut arguments = vec!["encode", "bg.mp4", &name, "--no-password", "--preview"];
        arguments.extend(["--stealth", "bg.mp4", "--stealth-intensity", strength]);
        arguments.extend(more);
        success(cli(dir, &arguments));
        let data = fs::read(dir.join(name)).unwrap();
        let start = b"P6\n528 220\n255\n";
        assert!(data.starts_with(start));
        let picture = 528 * 220 * 3;
        assert_eq!(data.len(), 30 * (start.len() + picture));
        let pictures: Vec<_> = data
            .chunks(start.len() + picture)
            .map(|data| &data[start.len()..])
            .collect();
        // The background moves on both sides.
        let halves = |data: &[u8]| -> (Vec<u8>, Vec<u8>) {
            let rows: Vec<_> = data
                .chunks(528 * 3)
                .map(|row| row.split_at(264 * 3))
                .collect();
            let left = rows.iter().flat_map(|row| row.0.to_vec()).collect();
            (left, rows.iter().flat_map(|row| row.1.to_vec()).collect())
        };
        let (first, last) = (halves(pictures[0]), halves(pictures[29]));
        assert!(first.0 != last.0 && first.1 != last.1);
        let (left, right) = first;
        let sum: u64 = left
            .iter()
            .zip(&right)
            .map(|(left, right)| u64::from(left.abs_diff(*right)))
            .sum();
        sum as f64 / (264.0 * 220.0 * 3.0)
    };
    for more in [&["--stealth-dense"][..], &[], &["--online"]] {
        let (weak, strong) = (difference("10", more), difference("50", more));
        assert!(weak > 0.3 && strong > 1.5 * weak, "{weak} {strong}");
        assert!(strong < 60.0, "{strong}");
    }
}

#[test]
fn both_sides_of_an_example_show_the_same_moment() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    // The example comes from the middle, and must keep moving after that.
    let picture = "testsrc2=size=320x240:rate=30:duration=4";
    success(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", picture])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "bg.mp4"])
            .output()
            .unwrap(),
    );
    let arguments = "encode bg.mp4 out.ppm --no-password --preview --stealth bg.mp4 \
        --stealth-dense --stealth-intensity 10 --fps 60";
    success(cli(dir, &arguments.split_whitespace().collect::<Vec<_>>()));
    let data = fs::read(dir.join("out.ppm")).unwrap();
    let start = b"P6\n528 220\n255\n".len();
    let length = start + 528 * 220 * 3;
    // Also a whole second, although the video has twice as many pictures.
    assert_eq!(data.len(), 30 * length);
    let half = |number: usize, right: usize| -> Vec<u8> {
        let rows = data[number * length + start..][..length - start].chunks(528 * 3);
        rows.flat_map(|row| row[right * 264 * 3..][..264 * 3].to_vec())
            .collect()
    };
    let difference = |a: &[u8], b: &[u8]| -> f64 {
        let sum: u64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / a.len() as f64
    };
    // At half the speed, picture 28 on the right would be 14 on the left.
    let right = half(28, 1);
    let (same, other) = (
        difference(&half(28, 0), &right),
        difference(&half(14, 0), &right),
    );
    assert!(same < 0.7 * other, "{same} {other}");
}

fn stdout(output: Output) -> String {
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    success(output);
    text
}

/// Everything in a folder, with its contents.
fn tree(folder: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if entry.path().is_dir() {
            for (path, data) in tree(&entry.path()) {
                found.push((format!("{name}/{path}"), data));
            }
            found.push((name, None));
        } else {
            found.push((name, Some(fs::read(entry.path()).unwrap())));
        }
    }
    found.sort();
    found
}

/// A folder with some files, of which one is large.
fn album(dir: &Path) {
    let album = dir.join("album");
    fs::create_dir_all(album.join("sub/deep")).unwrap();
    fs::create_dir(album.join("empty")).unwrap();
    fs::write(album.join("a.txt"), "hello").unwrap();
    fs::write(album.join("zero"), "").unwrap();
    fs::write(album.join("sub/deep/noise.bin"), noise(150_000)).unwrap();
    fs::write(album.join("sub/text.txt"), "many words ".repeat(9000)).unwrap();
}

#[test]
fn a_folder_goes_into_one_video() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    album(dir);
    background(dir, "bg.mp4", "testsrc2");
    let original = tree(&dir.join("album"));
    for (name, options) in [
        ("plain", &["--no-password"][..]),
        ("locked", &["--password", "secret", "--verify"]),
        ("cells", &["--no-password", "--cells"]),
        (
            "stealth",
            &["--no-password", "--stealth", "bg.mp4", "--stealth-dense"],
        ),
    ] {
        let video = format!("{name}.mp4");
        let mut arguments = vec!["encode", "album", &video];
        arguments.extend(options);
        success(cli(dir, &arguments));
        let out = dir.join(name);
        fs::create_dir(&out).unwrap();
        success(cli(dir, &["decode", &video, name, "--password", "secret"]));
        assert!(tree(&out.join("album")) == original, "{name}");
        // Nothing else stays behind.
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1, "{name}");
        success(cli(
            dir,
            &[
                "verify",
                &video,
                "--original",
                "album",
                "--password",
                "secret",
            ],
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &str| {
            let about = fs::metadata(dir.join(path)).unwrap();
            about.permissions().mode()
        };
        assert_eq!(mode("plain/album"), mode("album"));
    }

    // Several files get a folder with the name of the video.
    success(cli(
        dir,
        &[
            "encode",
            "album/a.txt",
            "bg.mp4",
            "album/sub",
            "both.mp4",
            "--no-password",
        ],
    ));
    success(cli(dir, &["decode", "both.mp4", "x"]));
    let files = tree(&dir.join("x"));
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "a.txt",
            "bg.mp4",
            "sub",
            "sub/deep",
            "sub/deep/noise.bin",
            "sub/text.txt"
        ]
    );
    // An existing place is never touched.
    fs::create_dir(dir.join("y")).unwrap();
    fs::create_dir(dir.join("y/both")).unwrap();
    assert!(failure(cli(dir, &["decode", "both.mp4", "y"])).contains("already exists"));
    assert_eq!(fs::read_dir(dir.join("y/both")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(dir.join("y")).unwrap().count(), 1);

    // Another folder is noticed, but other dates are not.
    let file = fs::File::options()
        .write(true)
        .open(dir.join("album/a.txt"))
        .unwrap();
    file.set_modified(std::time::UNIX_EPOCH).unwrap();
    let check = || cli(dir, &["verify", "plain.mp4", "--original", "album"]);
    success(check());
    fs::write(dir.join("album/a.txt"), "hellO").unwrap();
    assert!(failure(check()).contains("the same bytes"));
    let text = failure(cli(
        dir,
        &["encode", "album", "album/v.mp4", "--no-password"],
    ));
    assert!(text.contains("cannot go inside"), "{text}");
    let text = failure(cli(
        dir,
        &[
            "encode",
            "album",
            "v.mp4",
            "--no-password",
            "--log=album/log.txt",
        ],
    ));
    assert!(text.contains("one of the files of this job"), "{text}");
}

#[test]
fn one_file_comes_out_of_a_package() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    album(dir);
    let original = tree(&dir.join("album"));
    success(cli(
        dir,
        &["encode", "album", "v.mp4", "--password", "secret"],
    ));
    success(cli(
        dir,
        &[
            "encode",
            "album",
            "s.mp4",
            "--no-password",
            "--split",
            "60000",
        ],
    ));
    let password = ["--password", "secret"];
    let list = stdout(cli(dir, &[&["info", "v.mp4"][..], &password].concat()));
    for name in ["4 files", "sub/deep/noise.bin", "a.txt", "empty/"] {
        assert!(list.contains(name), "{list}");
    }
    let parts = fs::read_dir(dir).unwrap().flatten();
    let parts = parts.filter(|file| file.file_name().to_string_lossy().starts_with("s.part"));
    let first = format!("s.part1of{}.mp4", parts.count());
    assert!(stdout(cli(dir, &["info", &first])).contains("a.txt"));

    for (number, video) in ["v.mp4", &first].into_iter().enumerate() {
        let out = format!("out{number}");
        fs::create_dir(dir.join(&out)).unwrap();
        let get = |only: &[&str]| {
            let mut arguments = vec!["decode", video, &out, "--password", "secret"];
            for path in only {
                arguments.extend(["--only", path]);
            }
            cli(dir, &arguments)
        };
        // One file is just that file.
        success(get(&["sub/deep/noise.bin"]));
        let one = tree(&dir.join(&out));
        assert_eq!(one.len(), 1);
        assert!(one[0] == ("noise.bin".to_owned(), Some(noise(150_000))));
        fs::remove_file(dir.join(&out).join("noise.bin")).unwrap();
        success(get(&["a.txt", "sub"]));
        let some = tree(&dir.join(&out).join("album"));
        let expected = original.iter();
        let expected = expected.filter(|(name, _)| name == "a.txt" || name.starts_with("sub"));
        assert!(some.iter().eq(expected));
        let text = failure(get(&["a.txt", "missing.txt"]));
        assert!(
            text.contains("there is no file or folder missing.txt"),
            "{text}"
        );
        // The parts of a split folder stay for the next attempt.
        let left = fs::read_dir(dir.join(&out)).unwrap().flatten();
        let left = left.filter(|file| !file.file_name().to_string_lossy().starts_with('.'));
        assert_eq!(left.count(), 1);
    }
    fs::write(dir.join("one.txt"), "x").unwrap();
    success(cli(dir, &["encode", "one.txt", "one.mp4", "--no-password"]));
    let text = failure(cli(dir, &["decode", "one.mp4", "o", "--only", "one.txt"]));
    assert!(text.contains("several files"), "{text}");
}

#[test]
fn scripts_get_json() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    album(dir);
    let run = |args: &[&str]| stdout(cli(dir, &[args, &["--json"]].concat()));
    let text = run(&["encode", "album", "v.mp4", "--no-password", "--verify"]);
    let size = fs::metadata(dir.join("v.mp4")).unwrap().len();
    assert!(text.starts_with("{\"ok\":true,") && text.trim_end().lines().count() == 1);
    for part in [
        &format!("\"path\":\"v.mp4\",\"size\":{size},"),
        "\"checked\":true",
        "\"frames\":",
        "\"seconds\":",
    ] {
        assert!(text.contains(part), "{text}");
    }
    let text = run(&["info", "v.mp4"]);
    for part in ["\"name\":\"album\"", "{\"path\":\"a.txt\",\"size\":5,"] {
        assert!(text.contains(part), "{text}");
    }
    let text = run(&["decode", "v.mp4", "new"]);
    assert!(
        text.contains("\"files\":[{\"path\":\"new\",\"folder\":true}]"),
        "{text}"
    );
    assert!(run(&["verify", "v.mp4"]).contains("\"healthy\":true"));
    assert!(run(&["estimate", "album"]).contains("\"video\":"));
    let output = cli(dir, &["verify", "album/a.txt", "--json"]);
    assert!(!output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with("{\"ok\":false,\"error\":\""), "{text}");
}

#[test]
fn one_video_continues_after_an_interruption() {
    use std::io::{BufRead, BufReader, Write};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    background(dir, "bg.mp4", "testsrc2");
    for (name, size, options) in [
        (
            "dense",
            2_000_000,
            &["--stealth", "bg.mp4", "--stealth-dense"][..],
        ),
        ("robust", 400_000, &["--stealth", "bg.mp4"]),
        ("web", 100_000, &["--online", "--stealth", "bg.mp4"]),
        ("grey", 400_000, &["--online"]),
    ] {
        let data = noise(size);
        let (file, video) = (format!("{name}.bin"), format!("{name}.mp4"));
        fs::write(dir.join(&file), &data).unwrap();
        let mut arguments = vec!["encode", &file, &video];
        arguments.extend(options);
        let start = |password: &str| {
            let mut child = Command::new(env!("CARGO_BIN_EXE_file2video"))
                .current_dir(dir)
                .args(&arguments)
                .args(["--threads", "1"])
                .env("FILE2VIDEO_WORKER", "1")
                .env("FILE2VIDEO_JOURNAL_FROM", "0")
                .stdin(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            writeln!(stdin, "{password}").unwrap();
            let lines = BufReader::new(child.stderr.take().unwrap()).lines();
            (child, stdin, lines.map(Result::unwrap))
        };
        let journal = dir.join(format!("{video}.file2video-partial"));
        let (mut child, stdin, _lines) = start("secret");
        // Some pictures are there, but not all.
        for _ in 0..20_000 {
            if fs::metadata(&journal).is_ok_and(|file| file.len() > 60_000) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        drop(stdin);
        assert!(journal.exists() && !dir.join(&video).exists(), "{name}");

        let (mut child, stdin, lines) = start("other");
        let text: Vec<String> = lines.collect();
        assert!(!child.wait().unwrap().success());
        assert!(text.join("\n").contains("to start again"), "{text:?}");
        drop(stdin);
        let (mut child, stdin, lines) = start("secret");
        let text: Vec<String> = lines.collect();
        assert!(child.wait().unwrap().success(), "{text:?}");
        drop(stdin);
        let ready = text
            .iter()
            .find_map(|line| line.strip_prefix("Continuing an earlier job: "))
            .unwrap();
        assert!(!ready.starts_with("0 "), "{name}: {ready}");
        assert!(!journal.exists());
        success(cli(
            dir,
            &[
                "verify",
                &video,
                "--original",
                &file,
                "--password",
                "secret",
            ],
        ));
    }
}

#[test]
fn a_job_can_pause() {
    use std::io::{BufRead, BufReader, Write};
    use std::time::{Duration, Instant};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(8_000_000);
    fs::write(dir.join("data.bin"), &data).unwrap();
    let mut child = worker(
        dir,
        &[
            "encode",
            "data.bin",
            "v.mp4",
            "--online",
            "--no-password",
            "--gentle",
        ],
    );
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin).unwrap();
    let (sender, lines) = std::sync::mpsc::channel();
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let _ = sender.send(line.unwrap());
        }
    });
    let wait = |text: &str| {
        while !lines
            .recv_timeout(Duration::from_secs(60))
            .unwrap()
            .starts_with(text)
        {}
    };
    wait("@progress");
    writeln!(stdin, "pause").unwrap();
    // Everything that was on its way comes first, and then nothing.
    let quiet = Duration::from_secs(2);
    let since = Instant::now();
    while lines.recv_timeout(quiet).is_ok() {
        assert!(
            since.elapsed() < Duration::from_secs(30),
            "it does not pause"
        );
    }
    assert!(child.try_wait().unwrap().is_none());
    writeln!(stdin, "continue").unwrap();
    assert!(child.wait().unwrap().success());
    success(cli(dir, &["verify", "v.mp4", "--original", "data.bin"]));
}

/// A picture of 32 by 20 pixels, in the format that the name asks for.
fn picture(dir: &Path, name: &str) {
    let source = ["-v", "error", "-f", "lavfi", "-i", "testsrc=size=32x20"];
    let made = Command::new("ffmpeg")
        .current_dir(dir)
        .args(source)
        .args(["-frames:v", "1", name])
        .status()
        .unwrap();
    assert!(made.success());
}

#[test]
fn files_can_be_seen_and_searched_without_restoring_them() {
    use std::io::{Read, Write};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    album(dir);
    picture(dir, "album/photo.jpg");
    success(cli(
        dir,
        &["encode", "album", "locked.mp4", "--password", "secret"],
    ));
    success(cli(
        dir,
        &[
            "encode",
            "album/a.txt",
            "one.mp4",
            "--no-password",
            "--cells",
        ],
    ));
    let before = tree(dir);
    let secret = ["--password", "secret"];
    let get = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(secret);
        let output = cli(dir, &all);
        assert!(output.status.success());
        output.stdout
    };
    let noise = fs::read(dir.join("album/sub/deep/noise.bin")).unwrap();
    assert!(get(&["view", "locked.mp4", "sub/deep/noise.bin"]) == noise);
    assert_eq!(get(&["view", "locked.mp4", "zero"]), b"");
    assert_eq!(get(&["view", "one.mp4"]), b"hello");
    assert_eq!(get(&["search", "locked.mp4", "HELL"]), b"a.txt:1: hello\n");
    assert_eq!(
        get(&["search", "locked.mp4", "Deep"]),
        b"sub/deep/noise.bin\n"
    );
    assert_eq!(get(&["search", "one.mp4", "zebra"]), b"");
    // Nothing comes out of a video that is not good.
    let wrong = cli(dir, &["view", "locked.mp4", "a.txt", "--password", "no"]);
    assert!(wrong.stdout.is_empty());
    assert!(failure(wrong).contains("authentication failed"));
    let wrong = [
        "decode",
        "locked.mp4",
        "out",
        "--only",
        "a",
        "--password",
        "no",
    ];
    assert!(failure(cli(dir, &wrong)).contains("authentication failed"));
    let output = cli(dir, &["play", "one.mp4", "--json"]);
    // Only the answer, and not also pictures.
    let answer = String::from_utf8(output.stdout.clone()).unwrap();
    assert!(
        answer.starts_with('{') && answer.contains("--json"),
        "{answer}"
    );
    assert!(!output.status.success());
    let text = failure(cli(dir, &["view", "one.mp4", "b.txt"]));
    assert!(text.contains("no file or folder b.txt"), "{text}");
    let text = failure(cli(dir, &["view", "locked.mp4", "--password", "secret"]));
    assert!(text.contains("several files"), "{text}");

    // The window asks for more at once, and gets a picture it can draw.
    let mut child = Command::new(env!("CARGO_BIN_EXE_file2video"))
        .current_dir(dir)
        .args(["view", "--", "locked.mp4", "photo.jpg", "a.txt"])
        .env("FILE2VIDEO_WORKER", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"secret\n").unwrap();
    let mut data = Vec::new();
    let mut stdout = child.stdout.take().unwrap();
    stdout.read_to_end(&mut data).unwrap();
    assert!(child.wait().unwrap().success());
    let has = |part: &[u8]| data.windows(part.len()).any(|bytes| bytes == part);
    assert!(has(b"P6\n32 20\n255\n") && has(b"a.txt\0\0\0\x05hello"));
    drop(stdin);
    // And nothing stays behind.
    assert!(tree(dir) == before);
}

#[test]
fn the_window_gets_pictures_to_play_a_video() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    background(dir, "bg.mp4", "testsrc2");
    let output = cli(dir, &["play", "bg.mp4", "--from", "0.5", "--wide", "64"]);
    let data = output.stdout.clone();
    success(output);
    let end = data.iter().position(|&byte| byte == b'\n').unwrap();
    let head = std::str::from_utf8(&data[..end]).unwrap();
    let mut numbers = head.split(' ').map(|word| word.parse::<f64>().unwrap());
    let mut next = || numbers.next().unwrap();
    let (width, height, fps, seconds) = (next(), next(), next(), next());
    assert_eq!(width, 64.0);
    let pictures = (data.len() - end - 1) as f64 / (width * height * 3.0);
    assert_eq!(pictures.fract(), 0.0);
    let expected = (seconds - 0.5) * fps;
    assert!((pictures - expected).abs() <= 2.0, "{pictures} {expected}");
}

#[test]
fn photos_take_less_room_and_do_not_change() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("album")).unwrap();
    for name in ["album/a.jpg", "album/b.jpg"] {
        let made = Command::new("ffmpeg")
            .current_dir(dir)
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("mandelbrot=size=1280x960,noise=alls=12:all_seed=3")
            .args(["-frames:v", "1", "-q:v", "2", name])
            .status()
            .unwrap();
        assert!(made.success());
    }
    fs::write(dir.join("album/c.bin"), noise(30_000)).unwrap();
    let original = tree(&dir.join("album"));
    let photo = fs::read(dir.join("album/a.jpg")).unwrap();
    let password = ["--password", "secret"];
    for (input, output, photos) in [
        ("album/a.jpg", "one.mp4", "true"),
        ("album/a.jpg", "one-off.mp4", "false"),
        ("album", "all.mp4", "true"),
        ("album", "all-off.mp4", "false"),
    ] {
        let mut arguments = vec!["encode", input, output, "--photos", photos, "--verify"];
        arguments.extend(password);
        success(cli(dir, &arguments));
    }
    let size = |name: &str| fs::metadata(dir.join(name)).unwrap().len() as f64;
    assert!(size("all.mp4") < size("all-off.mp4") * 0.92);
    success(cli(
        dir,
        &["decode", "one.mp4", "one.jpg", password[0], password[1]],
    ));
    assert!(fs::read(dir.join("one.jpg")).unwrap() == photo);
    fs::create_dir(dir.join("out")).unwrap();
    success(cli(
        dir,
        &["decode", "all.mp4", "out", password[0], password[1]],
    ));
    assert!(tree(&dir.join("out/album")) == original);
    let output = cli(dir, &["view", "all.mp4", "b.jpg", password[0], password[1]]);
    assert!(output.stdout == photo);
}

#[test]
fn an_estimate_of_the_current_folder_works() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("a.txt"), "words").unwrap();
    success(cli(temp.path(), &["estimate", "."]));
    let text = failure(cli(
        temp.path(),
        &["encode", ".", "out.mp4", "--no-password"],
    ));
    assert!(text.contains("cannot go inside"), "{text}");
}

#[test]
fn an_earlier_video_that_is_wrong_is_made_again() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(30_000_000);
    fs::write(dir.join("a.bin"), &data).unwrap();
    let encode = [
        "encode",
        "a.bin",
        "a.mp4",
        "--no-password",
        "--split",
        "1MB",
    ];
    // Stop the job when the first video is ready.
    let resume = dir.join("a.mp4.file2video-resume");
    let ready = || fs::read_to_string(&resume).is_ok_and(|text| text.contains("\ndone"));
    let mut child = worker(dir, &encode);
    let mut stdin = child.stdin.take().unwrap();
    std::io::Write::write_all(&mut stdin, b"\n").unwrap();
    while !ready() && child.try_wait().unwrap().is_none() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(ready(), "it was too fast for this test");
    let first = dir.join("a.part01of29.mp4");
    let good = fs::read(&first).unwrap();
    let mut wrong = good.clone();
    let middle = wrong.len() / 2;
    wrong[middle..middle + 50_000].fill(0);
    fs::write(&first, &wrong).unwrap();
    let verify = [&encode[..], &["--verify"]].concat();
    // Without the first video the rest is made, but the job is not ready.
    fs::remove_file(&first).unwrap();
    let text = failure(cli(dir, &verify));
    assert!(text.contains("--missing moved"), "{text}");
    // It was not checked before, so moving it is not enough.
    let text = failure(cli(dir, &[&verify[..], &["--missing", "moved"]].concat()));
    assert!(text.contains("could not be checked"), "{text}");
    let last = dir.join("a.part29of29.mp4");
    assert!(last.exists() && resume.exists());
    // All of them may have moved. That is not a problem, and the window hears
    // about it.
    let saved = fs::read(&resume).unwrap();
    let moved = dir.join("moved");
    fs::create_dir(&moved).unwrap();
    let videos: Vec<_> = names(dir)
        .into_iter()
        .filter(|name| name.starts_with("a.part"))
        .collect();
    assert_eq!(videos.len(), 28);
    for name in &videos {
        fs::rename(dir.join(name), moved.join(name)).unwrap();
    }
    // But they can also be lost, so somebody has to say that.
    let mut child = worker(dir, &encode);
    let mut stdin = child.stdin.take().unwrap();
    std::io::Write::write_all(&mut stdin, b"\n").unwrap();
    let text = failure(child.wait_with_output().unwrap());
    drop(stdin);
    assert!(text.contains("a.part01of29.mp4, "), "{text}");
    assert!(
        !text.contains("@moved") && !text.contains("@done"),
        "{text}"
    );
    assert!(fs::read(&resume).unwrap() == saved);
    // An answer about some of them says nothing about the others.
    let text = failure(cli(
        dir,
        &[&encode[..], &["--missing", "moved:1-28"]].concat(),
    ));
    assert!(
        text.contains("a.part29of29.mp4.") && !text.contains("a.part28of29.mp4, "),
        "{text}"
    );
    assert!(fs::read(&resume).unwrap() == saved);
    let confirmed = [&encode[..], &["--missing", "moved"]].concat();
    let mut child = worker(dir, &confirmed);
    let mut stdin = child.stdin.take().unwrap();
    std::io::Write::write_all(&mut stdin, b"\n").unwrap();
    let output = child.wait_with_output().unwrap();
    drop(stdin);
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}");
    assert_eq!(text.matches("@moved\t").count(), 29, "{text}");
    assert!(!text.contains("@done") && !resume.exists(), "{text}");
    fs::write(&resume, &saved).unwrap();
    let output = cli(dir, &[&confirmed[..], &["--json"]].concat());
    let answer = String::from_utf8(output.stdout).unwrap();
    assert!(answer.starts_with("{\"ok\":true"), "{answer}");
    assert_eq!(answer.matches("\"moved\":true").count(), 29, "{answer}");
    for name in &videos {
        fs::rename(moved.join(name), dir.join(name)).unwrap();
    }
    // Only the video that is lost is made again, and it fits the others.
    fs::write(&resume, &saved).unwrap();
    let before = fs::read(&last).unwrap();
    success(cli(dir, &[&encode[..], &["--missing", "again"]].concat()));
    assert!(first.exists() && !resume.exists());
    assert!(fs::read(&last).unwrap() == before);
    success(cli(dir, &["decode", "a.part01of29.mp4", "again.bin"]));
    assert!(fs::read(dir.join("again.bin")).unwrap() == data);
    fs::write(&resume, saved).unwrap();
    // One that was right the last time can be damaged since then.
    fs::write(&first, &good).unwrap();
    let mut broken = fs::read(&last).unwrap();
    let middle = broken.len() / 2;
    let end = broken.len().min(middle + 50_000);
    broken[middle..end].fill(0);
    fs::write(&last, &broken).unwrap();
    let text = failure(cli(dir, &verify));
    assert!(text.contains("a.part29of29.mp4 was made earlier"), "{text}");
    fs::remove_file(&last).unwrap();
    // Another file can have the name of a video, which is
    // noticed without --verify too.
    let second = dir.join("a.part02of29.mp4");
    let kept = fs::read(&second).unwrap();
    fs::write(&second, &good).unwrap();
    let text = failure(cli(dir, &encode));
    assert!(
        text.contains("a.part02of29.mp4 was made earlier, but"),
        "{text}"
    );
    assert!(fs::read(&second).unwrap() == good);
    fs::write(&second, &kept).unwrap();
    // It was right before, but that says nothing about what is there now.
    let third = dir.join("a.part03of29.mp4");
    fs::remove_file(&third).unwrap();
    fs::create_dir(&third).unwrap();
    let text = failure(cli(dir, &verify));
    assert!(text.contains("a.part03of29.mp4"), "{text}");
    fs::remove_dir(&third).unwrap();
    fs::write(&first, &wrong).unwrap();
    let mut child = worker(dir, &verify);
    let mut stdin = child.stdin.take().unwrap();
    std::io::Write::write_all(&mut stdin, b"\n").unwrap();
    let text = failure(child.wait_with_output().unwrap());
    drop(stdin);
    // The window must not say that it is ready.
    assert!(!text.contains("@done"), "{text}");
    assert!(text.contains("does not give the file back"), "{text}");
    // It is still there, for whoever wants to look at it.
    assert!(fs::read(&first).unwrap() == wrong);
    fs::remove_file(&first).unwrap();
    success(cli(dir, &verify));
    assert!(!resume.exists() && third.exists());
    success(cli(dir, &["decode", "a.part01of29.mp4", "back.bin"]));
    assert!(fs::read(dir.join("back.bin")).unwrap() == data);
}

/// A folder without programs, so that nothing can be downloaded either.
#[test]
fn the_window_shows_text_without_ffmpeg() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("empty")).unwrap();
    fs::write(dir.join("note.txt"), "some words").unwrap();
    success(cli(dir, &["encode", "note.txt", "v.mp4", "--no-password"]));
    let mut child = Command::new(env!("CARGO_BIN_EXE_file2video"))
        .current_dir(dir)
        .args(["view", "v.mp4", "note.txt"])
        .env("FILE2VIDEO_WORKER", "1")
        .env("FILE2VIDEO_CACHE", dir.join("empty"))
        .env("PATH", dir.join("empty"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    std::io::Write::write_all(&mut stdin, b"\n").unwrap();
    let output = child.wait_with_output().unwrap();
    drop(stdin);
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}");
    assert!(output.stdout.ends_with(b"some words"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_pipe_instead_of_a_video_does_not_block() {
    use std::os::unix::ffi::OsStrExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("data.bin"), "data").unwrap();
    let pipe = dir.join("pipe.mp4");
    let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
    // SAFETY: the name is a valid string that lives long enough.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    for arguments in [
        &["verify", "pipe.mp4"][..],
        &["info", "pipe.mp4"],
        &["view", "pipe.mp4"],
        &["search", "pipe.mp4", "word"],
        &["decode", "pipe.mp4", "back.bin"],
        &["encode", "data.bin", "pipe.mp4", "--add"],
    ] {
        let mut child = worker(dir, arguments);
        let mut stdin = child.stdin.take().unwrap();
        std::io::Write::write_all(&mut stdin, b"\n").unwrap();
        let start = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed().as_secs() > 60 {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("{arguments:?} waits for the pipe");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let text = failure(child.wait_with_output().unwrap());
        assert!(text.contains("regular file"), "{arguments:?}: {text}");
        // That was clear before anybody needed FFmpeg.
        assert!(!text.contains("FFmpeg"), "{arguments:?}: {text}");
    }
}

/// The names in a folder, also of hidden files.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn files_are_added_to_a_video() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    album(dir);
    let mut original = tree(&dir.join("album"));
    success(cli(dir, &["encode", "album", "v.mp4", "--password", "p"]));
    fs::write(dir.join("new.bin"), noise(300_000)).unwrap();
    fs::create_dir(dir.join("more")).unwrap();
    fs::write(dir.join("more/b.txt"), "more words").unwrap();
    let before = fs::read(dir.join("v.mp4")).unwrap();
    let there = names(dir);

    // Nothing happens to the video when something is wrong.
    fs::create_dir(dir.join("other")).unwrap();
    let clash = names(&dir.join("album"))[0].clone();
    fs::write(dir.join("other").join(&clash), "x").unwrap();
    let taken = format!("other/{clash}");
    for (arguments, problem) in [
        (vec!["new.bin", "v.mp4", "--password", "q"], "password"),
        (vec!["new.bin", "v.mp4", "--no-password"], "has a password"),
        (vec![taken.as_str(), "v.mp4", "--password", "p"], "already"),
        (vec!["v.mp4", "v.mp4", "--password", "p"], "itself"),
        (vec![".", "v.mp4", "--password", "p"], "cannot go inside"),
        (vec!["new.bin", "none.mp4", "--no-password"], "find"),
    ] {
        let arguments = [&["encode", "--add"], &arguments[..]].concat();
        let text = failure(cli(dir, &arguments));
        assert!(text.contains(problem), "{arguments:?}: {text}");
        assert!(fs::read(dir.join("v.mp4")).unwrap() == before);
    }
    fs::remove_dir_all(dir.join("other")).unwrap();

    success(cli(
        dir,
        &[
            "encode",
            "new.bin",
            "more",
            "v.mp4",
            "--add",
            "--password",
            "p",
        ],
    ));
    assert_eq!(names(dir), there);
    fs::create_dir(dir.join("out")).unwrap();
    success(cli(dir, &["decode", "v.mp4", "out", "--password", "p"]));
    let mut all = tree(&dir.join("out/album"));
    original.push(("new.bin".to_owned(), Some(noise(300_000))));
    original.push(("more".to_owned(), None));
    original.push(("more/b.txt".to_owned(), Some(b"more words".to_vec())));
    original.sort();
    all.sort();
    assert!(all == original);
}

#[test]
fn every_kind_of_video_stays_the_same_kind_after_adding() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    background(dir, "bg.mp4", "testsrc2");
    fs::write(dir.join("a.txt"), "first").unwrap();
    fs::write(dir.join("b.txt"), "second").unwrap();
    let kind = |name: &str| {
        let text = stdout(cli(dir, &["info", name]));
        let line = text.lines().find(|line| line.contains("Kind"));
        line.unwrap_or_else(|| panic!("{text}")).to_owned()
    };
    let stealth = ["--stealth", "bg.mp4"];
    let kinds: [(&str, &[&str], bool); 5] = [
        ("cells.mp4", &["--cells"], false),
        ("online.mp4", &["--online"], false),
        ("dense.mp4", &["--stealth-dense"], true),
        ("robust.mp4", &["--stealth-intensity", "30"], true),
        ("both.mp4", &["--online"], true),
    ];
    std::thread::scope(|scope| {
        for (name, options, hidden) in kinds {
            let kind = &kind;
            scope.spawn(move || {
                let background: &[&str] = if hidden { &stealth } else { &[] };
                let make = [&["encode", "a.txt", name, "--no-password"], background];
                success(cli(dir, &[&make.concat()[..], options].concat()));
                let before = kind(name);
                let add = ["encode", "b.txt", name, "--add"];
                if hidden {
                    let old = fs::read(dir.join(name)).unwrap();
                    let text = failure(cli(dir, &add));
                    assert!(text.contains("--stealth"), "{text}");
                    assert!(fs::read(dir.join(name)).unwrap() == old);
                }
                success(cli(dir, &[&add[..], background].concat()));
                assert_eq!(kind(name), before);
                let out = name.trim_end_matches(".mp4");
                fs::create_dir(dir.join(out)).unwrap();
                success(cli(dir, &["decode", name, out]));
                let back = dir.join(out).join(out);
                assert_eq!(fs::read(back.join("a.txt")).unwrap(), b"first");
                assert_eq!(fs::read(back.join("b.txt")).unwrap(), b"second");
            });
        }
    });
    let left = names(dir);
    let hidden = left.iter().filter(|name| name.starts_with('.')).count();
    assert_eq!(hidden, 0, "{left:?}");
}

#[test]
fn added_files_are_as_visible_as_the_others() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    background(dir, "bg.mp4", "testsrc2");
    fs::write(dir.join("a.txt"), "first").unwrap();
    let pairs = ["--stealth-dense", "--stealth-block", "4", "--h264"];
    let kinds: [(&str, &[&str], &str); 2] = [
        (
            "online.mp4",
            &["--online", "--stealth-intensity", "20"],
            "at intensity 20",
        ),
        ("pairs.mp4", &pairs, "dense"),
    ];
    for (name, options, words) in kinds {
        let stealth = ["--stealth", "bg.mp4"];
        let make = [&["encode", "a.txt", name, "--no-password"], &stealth[..]].concat();
        success(cli(dir, &[&make[..], options].concat()));
        // Also the second time.
        for more in ["b.txt", "c.txt"] {
            fs::write(dir.join(more), more).unwrap();
            let add = [&["encode", more, name, "--add"], &stealth[..]].concat();
            let done = cli(dir, &add);
            let text = String::from_utf8_lossy(&done.stderr).into_owned();
            success(done);
            assert!(text.contains(words), "{text}");
        }
    }
}

#[test]
fn two_processes_never_lose_the_work_of_each_other() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let files = ["a.txt", "b.txt", "c.txt", "d.txt"];
    for name in files {
        fs::write(dir.join(name), name).unwrap();
    }
    success(cli(dir, &["encode", "a.txt", "v.mp4", "--no-password"]));
    let data = noise(60_000);
    fs::write(dir.join("large.bin"), &data).unwrap();
    std::thread::scope(|scope| {
        for name in &files[1..] {
            scope.spawn(move || success(cli(dir, &["encode", name, "v.mp4", "--add"])));
        }
        let split = || {
            let options = ["--split", "20KB", "--no-password"];
            cli(
                dir,
                &[&["encode", "large.bin", "s.mp4"], &options[..]].concat(),
            )
        };
        let jobs = [scope.spawn(split), scope.spawn(split)];
        let done = jobs.map(|job| job.join().unwrap().status.success());
        // The second one finds the videos of the first.
        assert_eq!(done.iter().filter(|&&done| done).count(), 1);
    });
    let text = stdout(cli(dir, &["info", "v.mp4"]));
    for name in files {
        assert!(text.contains(name), "{name}: {text}");
    }
    success(cli(dir, &["decode", "s.part1of3.mp4", "back.bin"]));
    assert!(fs::read(dir.join("back.bin")).unwrap() == data);
    assert!(names(dir).iter().all(|name| !name.starts_with('.')));
}

/// On Windows, nobody can replace a video while FFmpeg reads it.
#[cfg(unix)]
#[test]
fn nothing_is_added_to_a_video_that_comes_in_between() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for (file, video) in [("a.bin", "v.mp4"), ("b.bin", "other.mp4")] {
        fs::write(dir.join(file), noise(12_000_000)).unwrap();
        success(cli(dir, &["encode", file, video, "--no-password"]));
    }
    fs::write(dir.join("more.txt"), "more").unwrap();
    let other = fs::read(dir.join("other.mp4")).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_file2video"));
    let mut child = command
        .args(["encode", "more.txt", "v.mp4", "--add"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let ready = lines.any(|line| line.unwrap().starts_with("Taking the files out"));
    assert!(ready);
    fs::rename(dir.join("other.mp4"), dir.join("v.mp4")).unwrap();
    let text: Vec<String> = lines.map(Result::unwrap).collect();
    let added = child.wait().unwrap().success();
    assert!(fs::read(dir.join("v.mp4")).unwrap() == other);
    // Normally it is noticed at once. On a very slow computer the other video
    // can come later, and then the new one gets another name.
    let mut expected = vec!["a.bin", "b.bin", "more.txt", "v.mp4"];
    if added {
        expected.insert(3, "v (2).mp4");
    }
    assert_eq!(names(dir), expected, "{text:?}");
}

#[test]
fn a_video_can_hide_in_a_background_that_comes_with_the_program() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = noise(100_000);
    fs::write(dir.join("a.bin"), &data).unwrap();
    let encode = |name: &str| {
        Command::new(env!("CARGO_BIN_EXE_file2video"))
            .current_dir(dir)
            .env("FILE2VIDEO_CACHE", dir.join("cache"))
            .args(["encode", "a.bin", name, "--no-password", "--no-download"])
            .args(["--stealth", "rain"])
            .output()
            .unwrap()
    };
    success(encode("a.mp4"));
    let made: Vec<_> = names(&dir.join("cache/backgrounds"));
    assert_eq!(made.len(), 1, "{made:?}");
    let about = fs::metadata(dir.join("cache/backgrounds").join(&made[0])).unwrap();
    // The second time it is there already.
    success(encode("b.mp4"));
    let again = fs::metadata(dir.join("cache/backgrounds").join(&made[0])).unwrap();
    assert_eq!(about.modified().unwrap(), again.modified().unwrap());
    success(cli(dir, &["decode", "b.mp4", "back.bin"]));
    assert!(fs::read(dir.join("back.bin")).unwrap() == data);
}

/// Starts `open`, and says where the files are.
fn open(dir: &Path, video: &str) -> (std::process::Child, std::path::PathBuf) {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_file2video"))
        .current_dir(dir)
        .env("FILE2VIDEO_CACHE", dir.join("cache"))
        .args(["open", video, "--password", "abc"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert!(!line.is_empty(), "the video did not open");
    (child, line.trim_end().into())
}

#[test]
fn a_video_opens_without_restoring_it() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let left = || {
        let entries = fs::read_dir(dir.join("cache/open")).unwrap();
        entries
            .filter(|entry| entry.as_ref().unwrap().path().is_dir())
            .count()
    };
    fs::create_dir_all(dir.join("photos/sub")).unwrap();
    fs::write(dir.join("photos/a.txt"), "first").unwrap();
    fs::write(dir.join("photos/sub/b.bin"), [7; 5000]).unwrap();
    for (input, video) in [("photos", "photos.mp4"), ("photos/a.txt", "a.mp4")] {
        success(cli(dir, &["encode", input, video, "--password", "abc"]));
    }
    let (mut child, path) = open(dir, "photos.mp4");
    assert_eq!(fs::read(path.join("a.txt")).unwrap(), b"first");
    assert_eq!(fs::read(path.join("sub/b.bin")).unwrap(), [7; 5000]);
    let about = fs::metadata(path.join("sub/b.bin")).unwrap();
    assert!(about.permissions().readonly());
    if cfg!(windows) {
        assert_eq!(path.as_os_str().len(), 3, "{}", path.display());
    } else {
        assert_eq!(path.file_name().unwrap(), "photos");
    }

    // Another one does not remove the first.
    let (mut other, second) = open(dir, "a.mp4");
    assert_ne!(path, second);
    assert_eq!(fs::read(second.join("a.txt")).unwrap(), b"first");
    assert!(path.join("a.txt").exists());
    assert_eq!(left(), 2);
    // Other users of this computer cannot look inside.
    #[cfg(unix)]
    for entry in fs::read_dir(dir.join("cache/open")).unwrap() {
        use std::os::unix::fs::PermissionsExt;
        let about = entry.unwrap().metadata().unwrap();
        assert!(!about.is_dir() || about.permissions().mode() & 0o777 == 0o700);
    }

    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    assert!(child.wait().unwrap().success());
    assert!(!path.join("a.txt").exists());
    assert_eq!(left(), 1);

    // A process that was stopped cannot clean up; the next one does.
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(left(), 1);
    let (mut child, path) = open(dir, "a.mp4");
    assert_eq!(left(), 1);
    #[cfg(unix)]
    {
        // As soon as it says where the files are, closing must work. Starting
        // `kill` takes longer than what can go wrong there.
        let id = child.id().try_into().unwrap();
        // SAFETY: this only sends a signal to our own process.
        assert_eq!(unsafe { libc::kill(id, libc::SIGTERM) }, 0);
    }
    #[cfg(not(unix))]
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    assert!(child.wait().unwrap().success());
    assert!(!path.join("a.txt").exists());
    assert_eq!(left(), 0);

    // Nothing stays when it goes wrong, and the window hears nothing about
    // the files that were there for a moment.
    success(cli(
        dir,
        &["encode", "photos/a.txt", "b.mp4", "--password", "x"],
    ));
    let try_both = || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_file2video"))
            .current_dir(dir)
            .env("FILE2VIDEO_CACHE", dir.join("cache"))
            .env("FILE2VIDEO_WORKER", "1")
            .args(["open", "a.mp4", "b.mp4"])
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // It stops as soon as this is closed.
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"abc\n").unwrap();
        let output = child.wait_with_output().unwrap();
        drop(stdin);
        failure(output)
    };
    let text = try_both();
    assert!(text.contains("b.mp4") && !text.contains("@done"), "{text}");
    assert_eq!(left(), 0);

    // Another user could replace the folder.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for mode in [0o777, 0o775] {
            fs::set_permissions(dir.join("cache"), fs::Permissions::from_mode(mode)).unwrap();
            let text = try_both();
            assert!(text.contains("FILE2VIDEO_CACHE"), "{text}");
        }
        // The list goes before the ordinary rights.
        #[cfg(target_os = "macos")]
        {
            let cache = dir.join("cache");
            fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
            let list = |arguments: &[&str]| {
                let done = Command::new("chmod").args(arguments).arg(&cache).status();
                assert!(done.unwrap().success());
            };
            list(&["+a", "group:everyone allow delete_child"]);
            let text = try_both();
            assert!(text.contains("FILE2VIDEO_CACHE"), "{text}");
            list(&["-N"]);
            let text = try_both();
            assert!(!text.contains("FILE2VIDEO_CACHE"), "{text}");
        }
    }
}

/// Many Linux systems give a group write access to every new folder.
#[cfg(unix)]
#[test]
fn nobody_else_can_replace_the_folder_of_an_open_video() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("a.txt"), "first").unwrap();
    success(cli(dir, &["encode", "a.txt", "a.mp4", "--no-password"]));
    let open = |name: &str, folder: &str| {
        let output = Command::new("sh")
            .current_dir(dir)
            .args(["-c", "umask 002; exec \"$0\" open a.mp4 --no-download"])
            .arg(env!("CARGO_BIN_EXE_file2video"))
            .env_remove("FILE2VIDEO_CACHE")
            .env(name, dir.join(folder))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"\n")?;
                child.wait_with_output()
            });
        success(output.unwrap());
    };
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    open("FILE2VIDEO_CACHE", "chosen");
    for folder in ["chosen", "chosen/open"] {
        assert_eq!(mode(&dir.join(folder)) & 0o022, 0, "{folder}");
    }

    // An earlier version left the usual folder open to the group. What is not
    // from this program stays.
    let cache = dir.join("usual/file2video");
    let strange = cache.join("open/strange");
    fs::create_dir_all(&strange).unwrap();
    fs::create_dir(cache.join("open/empty")).unwrap();
    fs::create_dir(cache.join("open/.file2video-empty")).unwrap();
    fs::write(strange.join("keep.txt"), "keep").unwrap();
    // Not even when they have a file with that name.
    for (folder, file) in [("project", "files"), (".file2video-notes", "keep.txt")] {
        let folder = cache.join("open").join(folder);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("lock"), "").unwrap();
        fs::write(folder.join(file), "keep").unwrap();
    }
    let unused = cache.join("open/.file2video-unused");
    fs::create_dir_all(unused.join("files")).unwrap();
    fs::write(unused.join("lock"), "").unwrap();
    for folder in [cache.join("open"), cache.clone()] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o775)).unwrap();
    }
    open("XDG_CACHE_HOME", "usual");
    assert_eq!((mode(&cache), mode(&cache.join("open"))), (0o755, 0o755));
    assert_eq!(
        names(&cache.join("open")),
        [".file2video-notes", "empty", "lock", "project", "strange"]
    );
    assert_eq!(fs::read(strange.join("keep.txt")).unwrap(), b"keep");

    // A link leads to a folder of somebody else, which stays as it is.
    let other = dir.join("other");
    fs::create_dir_all(other.join("project")).unwrap();
    fs::write(other.join("project/lock"), "").unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o775)).unwrap();
    fs::create_dir(dir.join("linked")).unwrap();
    std::os::unix::fs::symlink(&other, dir.join("linked/open")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_file2video"))
        .current_dir(dir)
        .env("FILE2VIDEO_CACHE", dir.join("linked"))
        .args(["open", "a.mp4", "--no-download"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = failure(output);
    assert!(text.contains("is a link to another place"), "{text}");
    assert_eq!(mode(&other), 0o775);
    assert!(other.join("project/lock").exists());
}

/// Only for programs with FFmpeg inside, such as those that are released.
#[cfg(bundled)]
#[test]
fn everything_works_on_a_computer_without_ffmpeg() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let data = [b"some text ".repeat(300), (0..=255).collect()].concat();
    fs::write(dir.join("in.bin"), &data).unwrap();
    fs::create_dir(dir.join("nothing")).unwrap();
    let run = |arguments: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_file2video"))
            .current_dir(dir)
            .env("PATH", dir.join("nothing"))
            .env("FILE2VIDEO_CACHE", dir.join("cache"))
            .args(["--threads", "2", "--no-download", "--gpu", "off"])
            .args(arguments.split(' '))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        success(output);
        text
    };
    // The window asks for an example before anything else.
    let text = run("encode in.bin a.ppm --no-password --preview --stealth snow");
    assert!(text.contains("Preparing the built-in FFmpeg"), "{text}");
    assert!(fs::read(dir.join("a.ppm")).unwrap().starts_with(b"P6"));
    for (name, options) in [
        ("plain", ""),
        ("cells", " --cells"),
        ("stealth", " --stealth snow"),
        ("sound", " --stealth stealth.mp4 --stealth-dense"),
        ("h264", " --stealth snow --h264"),
        ("online", " --stealth stealth.mp4 --online"),
        ("grey", " --online --h264"),
    ] {
        let text = run(&format!(
            "encode in.bin {name}.mp4 --no-password --verify{options}"
        ));
        assert!(!text.contains("Preparing"), "{text}");
        run(&format!("decode {name}.mp4 {name}.bin"));
        assert!(
            fs::read(dir.join(format!("{name}.bin"))).unwrap() == data,
            "{name}"
        );
    }
}

/// Somebody else can put another program in such a folder.
#[cfg(all(bundled, unix))]
#[test]
fn ffmpeg_never_starts_from_a_folder_of_others() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("in.txt"), "some text").unwrap();
    for name in ["nothing", "cache", "temporary"] {
        fs::create_dir(dir.join(name)).unwrap();
    }
    let run = || {
        let output = Command::new(env!("CARGO_BIN_EXE_file2video"))
            .current_dir(dir)
            .env("PATH", dir.join("nothing"))
            .env("FILE2VIDEO_CACHE", dir.join("cache"))
            .env("TMPDIR", dir.join("temporary"))
            .args(["--no-download", "--gpu", "off", "encode", "in.txt"])
            .args(["a.ppm", "--no-password", "--preview", "--stealth", "snow"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        success(output);
        text
    };
    let text = run();
    assert!(!text.contains("other users"), "{text}");
    let programs = fs::read_dir(dir.join("cache"))
        .unwrap()
        .map(|entry| entry.unwrap().path().join("ffmpeg"))
        .find(|path| path.exists())
        .unwrap();
    let bad = "#!/bin/sh\necho started > \"${0%/*}/started\"\n";
    fs::write(&programs, bad).unwrap();
    // It does leave a trace when somebody starts it like file2video would.
    let started = programs.with_file_name("started");
    let mut command = Command::new(&programs);
    success(command.env("PATH", dir.join("nothing")).output().unwrap());
    fs::remove_file(&started).unwrap();
    fs::set_permissions(dir.join("cache"), fs::Permissions::from_mode(0o777)).unwrap();
    let text = run();
    assert!(text.contains("other users can change"), "{text}");
    assert_eq!(fs::read_to_string(&programs).unwrap(), bad);
    assert!(!started.exists());
}

#[test]
fn nobody_looks_for_drivers_without_downloads() {
    let temp = tempfile::tempdir().unwrap();
    let output = cli(temp.path(), &["drivers", "--no-download"]);
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    success(output);
    assert!(!text.contains("Looking for"), "{text}");
}
