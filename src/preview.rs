//! Shows what a stealth video looks like, before anybody makes it.
//!
//! This makes a very short video in the usual way, from a moment in the middle
//! of the background, and writes a picture with the same piece of both: on the
//! left without data, on the right with it. The pixels keep their size, because
//! a smaller picture would hide the pattern.

use crate::video::{Tools, local_path};
use crate::{Making, StealthLayer, calibrate::Target, details};
use anyhow::{Context, Result, ensure};
use std::fs;
use std::path::Path;
use std::process::Stdio;

/// The largest piece of the picture.
const SIZE: (usize, usize) = (264, 220);

/// Writes the picture as a PPM file.
pub fn make(job: &Making, output: &Path) -> Result<()> {
    let layer = job.layer.context("there is no background")?;
    let temp = tempfile::tempdir().context("could not create a folder for the preview")?;
    details::step("Making a preview");
    let still = temp.path().join("still.mkv");
    // The first moments of many videos are black.
    let middle = job.tools.duration(layer.background).unwrap_or(0.0) / 2.0;
    let mut cmd = job.tools.command();
    cmd.args(["-y", "-ss", &format!("{middle:.3}"), "-i"])
        .arg(local_path(layer.background))
        .args(["-an", "-sn", "-dn", "-frames:v", "1"])
        // A second in which nothing moves.
        .args(["-vf", "loop=29:1:0,setpts=N/30/TB", "-r", "30"])
        .args(["-frames:v", "30", "-c:v", "ffv1"])
        .arg(local_path(&still))
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    job.tools.spawn(cmd)?.finish()?;

    let data = temp.path().join("data");
    crate::generate_bytes(&data, 20_000)?;
    let mut settings = job.settings.clone();
    settings.optimise = Some(Target::Off);
    let quiet = crate::Ctx {
        config: job.ctx.config,
        calibration: job.ctx.calibration,
        quiet: true,
    };
    let video = temp.path().join("video.mp4");
    Making {
        layer: Some(StealthLayer {
            background: &still,
            no_audio: true,
            ..layer
        }),
        password: &crate::Password::none(),
        no_password: true,
        settings,
        ctx: &quiet,
        ..*job
    }
    .one(data.as_path().into(), &video)?;

    let (width, height) = job.tools.dimensions(&video)?;
    let shown = (SIZE.0.min(width), SIZE.1.min(height));
    let before = piece(job.tools, &still, (width, height), shown)?;
    let after = piece(job.tools, &video, (width, height), shown)?;
    let mut picture = format!("P6\n{} {}\n255\n", 2 * shown.0, shown.1).into_bytes();
    for (left, right) in before
        .chunks_exact(3 * shown.0)
        .zip(after.chunks_exact(3 * shown.0))
    {
        picture.extend_from_slice(left);
        picture.extend_from_slice(right);
    }
    fs::write(output, picture).with_context(|| format!("could not write {}", output.display()))
}

/// The middle of the first frame of a video, which gets a size of `whole`.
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
                "scale={width}:{height}:flags=bicubic,crop={}:{},format=rgb24",
                shown.0, shown.1
            ),
        ])
        .args(["-frames:v", "1", "-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null());
    let pixels = cmd.output().context("could not run FFmpeg")?.stdout;
    ensure!(
        pixels.len() == 3 * shown.0 * shown.1,
        "could not read a picture of {}",
        video.display()
    );
    Ok(pixels)
}

/// Reads the file that `make` wrote: the width, the height and the pixels.
pub fn read(data: &[u8]) -> Option<(usize, usize, &[u8])> {
    let mut lines = data.splitn(4, |&byte| byte == b'\n');
    let mut line = || lines.next();
    if line()? != b"P6" {
        return None;
    }
    let (width, height) = std::str::from_utf8(line()?).ok()?.split_once(' ')?;
    let (width, height) = (width.parse::<usize>().ok()?, height.parse::<usize>().ok()?);
    line()?;
    let pixels = line()?;
    let size = width.checked_mul(height)?.checked_mul(3)?;
    (pixels.len() == size).then_some((width, height, pixels))
}
