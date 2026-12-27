//! Shows what a stealth video looks like, before anybody makes it.
//!
//! This makes a video of a second in the usual way, from a moment in the middle
//! of the background, and writes pictures with the same piece of both: on the
//! left without data, on the right with it. The pixels keep their size, because
//! a smaller picture would hide the pattern. They follow each other as fast as
//! in the video, because some patterns are only visible when they move.

use crate::video::{Tools, local_path};
use crate::{Making, StealthLayer, calibrate::Target, details};
use anyhow::{Context, Result, ensure};
use std::fs;
use std::path::Path;
use std::process::Stdio;

/// The largest piece of the picture.
const SIZE: (usize, usize) = (264, 220);
/// Pictures, and how many there are in a second.
const COUNT: usize = 30;
pub const RATE: usize = 30;

/// Writes the pictures as PPM files behind each other in one file.
pub fn make(job: &Making, output: &Path) -> Result<()> {
    let layer = job.layer.context("there is no background")?;
    let temp = tempfile::tempdir().context("could not create a folder for the preview")?;
    details::step("Making a preview");
    let moment = temp.path().join("moment.mkv");
    // The first moments of many videos are black.
    let middle = job.tools.duration(layer.background).unwrap_or(0.0) / 2.0;
    let mut cmd = job.tools.command();
    cmd.args(["-y", "-ss", &format!("{middle:.3}"), "-i"])
        .arg(local_path(layer.background))
        .args(["-an", "-sn", "-dn"])
        // The last picture stays when the background is shorter.
        .args(["-vf", &format!("fps={RATE},tpad=stop=-1:stop_mode=clone")])
        .args(["-frames:v", &COUNT.to_string(), "-c:v", "ffv1"])
        .arg(local_path(&moment))
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    job.tools.spawn(cmd)?.finish()?;

    let data = temp.path().join("data");
    let mut settings = job.settings.clone();
    settings.optimise = Some(Target::Off);
    let quiet = crate::Ctx {
        config: job.ctx.config,
        calibration: job.ctx.calibration,
        quiet: true,
    };
    let video = temp.path().join("video.mp4");
    let making = Making {
        layer: Some(StealthLayer {
            background: &moment,
            no_audio: true,
            ..layer
        }),
        password: &crate::Password::none(),
        no_password: true,
        settings,
        ctx: &quiet,
        ..*job
    };
    // The video may have more pictures in a second than the preview.
    let fps = job.settings.fps.or(job.ctx.config.fps).unwrap_or(0);
    let enough = COUNT * usize::from(fps).max(RATE) / RATE;
    // How much fits in a second depends on everything that was chosen.
    let mut size = 20_000;
    for _ in 0..3 {
        crate::generate_bytes(&data, size)?;
        let _ = fs::remove_file(&video);
        let frames = making.one(data.as_path().into(), &video)?.frames;
        if frames >= enough as u64 {
            break;
        }
        size = size * (enough as u64 + 2) / frames.max(1);
    }

    let (width, height) = job.tools.dimensions(&video)?;
    let shown = (SIZE.0.min(width), SIZE.1.min(height));
    let before = piece(job.tools, &moment, (width, height), shown)?;
    let after = piece(job.tools, &video, (width, height), shown)?;
    let mut pictures = Vec::new();
    let whole = 3 * shown.0 * shown.1;
    for (before, after) in before.chunks_exact(whole).zip(after.chunks_exact(whole)) {
        pictures.extend_from_slice(format!("P6\n{} {}\n255\n", 2 * shown.0, shown.1).as_bytes());
        for (left, right) in before
            .chunks_exact(3 * shown.0)
            .zip(after.chunks_exact(3 * shown.0))
        {
            pictures.extend_from_slice(left);
            pictures.extend_from_slice(right);
        }
    }
    fs::write(output, pictures).with_context(|| format!("could not write {}", output.display()))
}

/// The middle of the first frames of a video, which get a size of `whole`.
fn piece(
    tools: &Tools,
    video: &Path,
    (width, height): (usize, usize),
    shown: (usize, usize),
) -> Result<Vec<u8>> {
    let mut cmd = tools.command();
    cmd.arg("-i")
        .arg(local_path(video))
        .args([
            "-vf",
            &format!(
                "fps={RATE},scale={width}:{height}:flags=bicubic,crop={}:{},format=rgb24",
                shown.0, shown.1
            ),
        ])
        .args(["-frames:v", &COUNT.to_string()])
        .args(["-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null());
    let pixels = cmd.output().context("could not run FFmpeg")?.stdout;
    ensure!(
        pixels.len() >= 3 * shown.0 * shown.1,
        "could not read a picture of {}",
        video.display()
    );
    Ok(pixels)
}

/// The pictures in the file that `make` wrote: their size, and the pixels of
/// every one.
pub fn read(mut data: &[u8]) -> Option<([usize; 2], Vec<&[u8]>)> {
    let mut size = None;
    let mut pictures = Vec::new();
    while !data.is_empty() {
        let mut lines = data.splitn(4, |&byte| byte == b'\n');
        let mut line = || lines.next();
        if line()? != b"P6" {
            return None;
        }
        let (width, height) = std::str::from_utf8(line()?).ok()?.split_once(' ')?;
        let this = [width.parse::<usize>().ok()?, height.parse::<usize>().ok()?];
        line()?;
        let length = this[0].checked_mul(this[1])?.checked_mul(3)?;
        let (pixels, rest) = line()?.split_at_checked(length)?;
        if *size.get_or_insert(this) != this {
            return None;
        }
        pictures.push(pixels);
        data = rest;
    }
    Some((size?, pictures))
}
