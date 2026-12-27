//! Plays a video for the window: small pictures on the standard output, as
//! fast as somebody reads them. There is no sound.

use crate::video::{Stream, Tools, local_path};
use anyhow::{Result, ensure};
use std::io::{self, Write};
use std::path::Path;
use std::process::Stdio;

/// More pictures than this look the same, but cost more.
const FASTEST: f64 = 30.0;

/// What comes before the pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Head {
    pub width: usize,
    pub height: usize,
    pub fps: f64,
    /// Zero when nobody knows.
    pub seconds: f64,
}

impl Head {
    /// Makes the pictures fit in `width`.
    pub fn new(video: &Stream, seconds: f64, width: usize) -> Result<Self> {
        ensure!(
            video.width > 0 && video.height > 0,
            "the video has no pictures"
        );
        let width = width.clamp(64, 1920).min(video.width).max(2);
        let height = (video.height * width).div_ceil(video.width).max(1);
        let fps = match video.fps {
            fps if fps > 0.0 => fps.min(FASTEST),
            _ => FASTEST,
        };
        Ok(Self {
            width,
            height,
            fps,
            seconds,
        })
    }

    fn line(&self) -> String {
        let Self {
            width,
            height,
            fps,
            seconds,
        } = self;
        format!("{width} {height} {fps} {seconds}\n")
    }

    pub fn read(line: &str) -> Option<Self> {
        let mut fields = line.split_whitespace();
        let head = Self {
            width: fields.next()?.parse().ok()?,
            height: fields.next()?.parse().ok()?,
            fps: fields.next()?.parse().ok()?,
            seconds: fields.next()?.parse().ok()?,
        };
        let sizes = 1..=1920;
        (sizes.contains(&head.width) && head.height > 0 && head.height < 20_000 && head.fps > 0.0)
            .then_some(head)
    }

    /// The bytes of one picture.
    pub fn size(&self) -> usize {
        self.width * self.height * 3
    }
}

pub fn play(tools: &Tools, input: &Path, video: &Stream, from: f64, width: usize) -> Result<()> {
    let known = video
        .frames
        .map(|frames| frames as f64 / video.fps.max(1e-3));
    let seconds = video.seconds.or(known).or_else(|| tools.duration(input));
    let head = Head::new(video, seconds.unwrap_or(0.0), width)?;
    let mut out = io::stdout().lock();
    out.write_all(head.line().as_bytes())?;
    out.flush()?;
    let mut cmd = tools.command();
    cmd.args(["-ss", &format!("{:.3}", from.max(0.0)), "-i"])
        .arg(local_path(input))
        .args(["-an", "-sn", "-dn", "-vf"])
        .arg(format!(
            "fps={},scale={}:{}:flags=area,format=rgb24",
            head.fps, head.width, head.height
        ))
        .args(["-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::inherit());
    tools.spawn(cmd)?.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_and_keep_their_shape() {
        let video = |width, height, fps| Stream {
            codec: "vp9".to_owned(),
            width,
            height,
            fps,
            frames: None,
            seconds: None,
        };
        let head = Head::new(&video(1920, 1080, 60.0), 12.5, 560).unwrap();
        assert_eq!((head.width, head.height, head.fps), (560, 315, 30.0));
        assert_eq!(Head::read(&head.line()), Some(head));
        let small = Head::new(&video(320, 200, 25.0), 0.0, 560).unwrap();
        assert_eq!((small.width, small.height, small.fps), (320, 200, 25.0));
        assert!(Head::new(&video(0, 0, 25.0), 0.0, 560).is_err());
        assert_eq!(Head::read("0 1 2 3"), None);
        assert_eq!(Head::read("x"), None);
    }
}
