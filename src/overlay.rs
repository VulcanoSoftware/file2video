//! Puts a layer of data over a background video without showing the data to
//! a video encoder.
//!
//! FFmpeg only makes a small, clean version of the background, which becomes
//! hidden pictures in the video. The data lies on top of those, frame by
//! frame, with exactly the strengths it needs (see `vp9.rs`). Frames with
//! noise are never predicted from each other, so noise is paid for once.
//!
//! VP9 defines the result down to the last bit. So the values of a block are
//! tried here first, and changed until every wave means the right thing.

use crate::lattice::{AREA, BLOCK, Block, EVERY, Waves, forward, modulate_block, round};
use crate::video::{Prefetch, Process, Tools, local_path};
use crate::vp9::{self, Ends, Quality, SCAN};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver};

/// Waves that carry data, and how precise they must be.
pub(crate) struct Shape {
    pub size: (usize, usize),
    pub waves: Waves,
    /// The distance between two strengths with different meanings.
    pub step: f32,
    /// How far pixels may end up outside of the range.
    pub slack: f32,
    /// How far a wave may be from its goal, in steps.
    pub tolerance: f32,
    /// Between these sizes, a value is rounded to one.
    pub single: (f32, f32),
    /// Values that are this far apart mean the same, unless this is zero.
    pub cycle: i32,
    pub ends: Ends,

    /// The coarsest one first. Blocks that need it get a finer one.
    pub qualities: Vec<Quality>,
}

/// The inverse transform of VP9 in one direction, for eight lines at once.
#[inline(always)]
fn inverse(input: &[[i32; BLOCK]; BLOCK]) -> [[i32; BLOCK]; BLOCK] {
    type Line = [i32; BLOCK];
    #[inline(always)]
    fn each(a: Line, b: Line, f: impl Fn(i32, i32) -> i32) -> Line {
        let mut out = [0; BLOCK];
        for at in 0..BLOCK {
            out[at] = f(a[at], b[at]);
        }
        out
    }
    /// `a` times `x` plus `b` times `y`, which are fractions of 2^14.
    #[inline(always)]
    fn mix(a: Line, b: Line, x: i32, y: i32) -> Line {
        each(a, b, |a, b| (a * x + b * y + (1 << 13)) >> 14)
    }
    #[inline(always)]
    fn plus(a: Line, b: Line) -> Line {
        each(a, b, |a, b| a + b)
    }
    #[inline(always)]
    fn minus(a: Line, b: Line) -> Line {
        each(a, b, |a, b| a - b)
    }
    let [i0, i1, i2, i3, i4, i5, i6, i7] = *input;
    // The outer sums, then the inner ones.
    let (a4, a7) = (mix(i1, i7, 3196, -16069), mix(i1, i7, 16069, 3196));
    let (a5, a6) = (mix(i5, i3, 13623, -9102), mix(i5, i3, 9102, 13623));
    let (b0, b1) = (mix(i0, i4, 11585, 11585), mix(i0, i4, 11585, -11585));
    let (b2, b3) = (mix(i2, i6, 6270, -15137), mix(i2, i6, 15137, 6270));
    let (b4, b5) = (plus(a4, a5), minus(a4, a5));
    let (b6, b7) = (minus(a7, a6), plus(a6, a7));
    let (c0, c3) = (plus(b0, b3), minus(b0, b3));
    let (c1, c2) = (plus(b1, b2), minus(b1, b2));
    let (c5, c6) = (mix(b6, b5, 11585, -11585), mix(b5, b6, 11585, 11585));
    [
        plus(c0, b7),
        plus(c1, c6),
        plus(c2, c5),
        plus(c3, b4),
        minus(c3, b4),
        minus(c2, c5),
        minus(c1, c6),
        minus(c0, b7),
    ]
}

fn transpose(lines: &[[i32; BLOCK]; BLOCK]) -> [[i32; BLOCK]; BLOCK] {
    let mut out = [[0; BLOCK]; BLOCK];
    for x in 0..BLOCK {
        for y in 0..BLOCK {
            out[x][y] = lines[y][x];
        }
    }
    out
}

/// The pixels that a decoder makes of a clean block and its values, and how
/// far they were outside of the range.
#[inline(always)]
fn decode(clean: &[u8; AREA], values: &[i32; AREA], steps: [i32; 2]) -> (Block, i32) {
    let mut scaled = [[0; BLOCK]; BLOCK];
    for y in 0..BLOCK {
        for x in 0..BLOCK {
            scaled[y][x] = values[y * BLOCK + x] * steps[1];
        }
    }
    scaled[0][0] = values[0] * steps[0];
    // Along the lines first; the other way around rounds differently.
    let lines = inverse(&transpose(&scaled));
    let pixels = inverse(&transpose(&lines));
    let mut out = [0.0; AREA];
    let mut outside = 0;
    for at in 0..AREA {
        let value = i32::from(clean[at]) + ((pixels[at / BLOCK][at % BLOCK] + 16) >> 5);
        let inside = value.clamp(0, 255);
        outside = outside.max((value - inside).abs());
        out[at] = inside as f32;
    }
    (out, outside)
}

/// What the waves of a block must become.
pub(crate) trait Aim: Sync {
    /// Moves the strengths of the waves of a block, counted in steps, to the
    /// nearest ones with the right meaning.
    fn aim(&self, block: usize, values: &mut [f32]);
}

/// How many times to look for better values for a block.
const TRIES: usize = 96;

impl Shape {
    /// The values for all blocks of a picture, for `vp9::Picture`, and the
    /// numbers of the qualities they are for.
    pub fn values(&self, luma: &[u8], aim: &impl Aim) -> (Vec<i16>, Vec<u8>) {
        let (width, height) = self.size;
        let columns = width.div_ceil(BLOCK);
        let mut out = vec![0; columns * height.div_ceil(BLOCK) * AREA];
        let mut parts = vec![0; columns * height.div_ceil(BLOCK)];
        out.par_chunks_mut(columns * AREA)
            .zip(parts.par_chunks_mut(columns))
            .zip(luma.par_chunks_exact(width * BLOCK))
            .enumerate()
            .for_each(|(row, ((out, parts), strip))| {
                #[cfg(target_arch = "x86_64")]
                if std::arch::is_x86_feature_detected!("avx2") {
                    // SAFETY: the processor has these instructions.
                    unsafe { self.row_avx2(row, strip, aim, out, parts) };
                    return;
                }
                self.row(row, strip, aim, out, parts);
            });
        (out, parts)
    }

    /// The frame that draws the waves over the hidden picture, of which `luma`
    /// is the brightness.
    pub fn draw(&self, luma: &[u8], aim: &impl Aim) -> Vec<u8> {
        let (values, parts) = self.values(luma, aim);
        vp9::overlay(&vp9::Picture {
            width: self.size.0,
            height: self.size.1,
            qualities: &self.qualities,
            parts: &parts,
            count: AREA,
            ends: self.ends,
            values: &values,
        })
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn row_avx2(
        &self,
        row: usize,
        strip: &[u8],
        aim: &impl Aim,
        out: &mut [i16],
        parts: &mut [u8],
    ) {
        self.row(row, strip, aim, out, parts);
    }

    /// The values for one row of blocks.
    #[inline(always)]
    fn row(&self, row: usize, strip: &[u8], aim: &impl Aim, out: &mut [i16], parts: &mut [u8]) {
        let width = self.size.0;
        let across = width / BLOCK;
        let blocks = out.as_chunks_mut::<AREA>().0[..across].iter_mut();
        for (column, (out, part)) in blocks.zip(parts).enumerate() {
            let mut clean = [0; AREA];
            let lines = strip.chunks_exact(width);
            for (y, line) in lines.enumerate() {
                let line = &line[column * BLOCK..][..BLOCK];
                for x in 0..BLOCK {
                    clean[y * BLOCK + x] = line[x];
                }
            }
            let mut values = [0; AREA];
            for (index, quality) in self.qualities.iter().enumerate() {
                let right;
                (values, right) = self.block(&clean, *quality, aim, row * across + column);
                *part = index as u8;
                if right {
                    break;
                }
            }
            for at in 0..AREA {
                out[at] = values[usize::from(SCAN[at]) % AREA] as i16;
            }
        }
    }

    /// How far the waves of a block are from their goals.
    #[inline(always)]
    fn look(&self, aim: &impl Aim, number: usize, block: &Block) -> [f32; AREA] {
        let Waves { frequencies, reach } = self.waves;
        let count = frequencies.len();
        let per_step = 1.0 / self.step;
        let mut found = [0.0; AREA];
        forward(block, frequencies, reach, &mut found[..count]);
        for value in &mut found {
            *value *= per_step;
        }
        let mut distances = found;
        aim.aim(number, &mut distances[..count]);
        for at in 0..AREA {
            distances[at] -= found[at];
        }
        distances
    }

    /// The values for one block, and whether all waves are right.
    #[inline(always)]
    fn block(
        &self,
        clean: &[u8; AREA],
        quality: Quality,
        aim: &impl Aim,
        number: usize,
    ) -> ([i32; AREA], bool) {
        let frequencies = self.waves.frequencies;
        let count = frequencies.len();
        let steps = quality.steps();
        let worth = steps.map(|step| step as f32 / 8.0);
        let worth = |place: usize| worth[usize::from(place > 0)];
        let first = frequencies.iter().position(|&place| place == 0);
        let mut values = [0; AREA];
        let mut pixels = [0.0; AREA];
        for at in 0..AREA {
            pixels[at] = f32::from(clean[at]);
        }
        let distances = self.look(aim, number, &pixels);
        let mut wanted = [0; AREA];
        for at in 0..AREA {
            wanted[at] = round(distances[at] * (self.step / worth(1)));
            // One step takes the fewest bits.
            let size = (distances[at] * (self.step / worth(1))).abs();
            if size > self.single.0 && size < self.single.1 {
                wanted[at] = distances[at].signum() as i32;
            }
        }
        for at in 0..count {
            values[frequencies[at]] = wanted[at];
        }
        if let Some(at) = first {
            values[0] = round(distances[at] * (self.step / worth(0)));
        }
        let (mut block, outside) = decode(clean, &values, steps);
        if outside as f32 > self.slack {
            // Very dark or bright: the whole block has to move.
            let mut moved = *clean;
            let place = (BLOCK, 0);
            modulate_block(
                &mut moved,
                place,
                self.waves,
                (self.step, self.slack),
                |values| {
                    aim.aim(number, values);
                },
            );
            let change = std::array::from_fn(|at| f32::from(moved[at]) - f32::from(clean[at]));
            let mut strengths = [0.0; AREA];
            forward(&change, &EVERY, BLOCK, &mut strengths);
            for (&place, strength) in EVERY.iter().zip(strengths) {
                let exact = strength / worth(place);
                values[place] = if frequencies.contains(&place) || exact.abs() > 0.6 {
                    round(exact)
                } else {
                    0
                };
            }
            block = decode(clean, &values, steps).0;
        }

        // The rounding of the pixels moves every wave a little, so one that is
        // nearly halfway between two meanings may be wrong. Another value for
        // one wave rounds differently for all; keep what gets better.
        let wrong = |distances: &[f32; AREA]| {
            let mut sum = 0;
            for distance in distances {
                sum += u32::from(distance.abs() > self.tolerance);
            }
            sum as usize
        };
        let mut distances = self.look(aim, number, &block);
        let mut left = wrong(&distances);
        let mut random = 0x9e37_79b9u32;
        let mut next = |below: usize| {
            random = random.wrapping_mul(0x2c1b_3c6d).wrapping_add(0x297a_2d39);
            (random >> 16) as usize % below
        };
        // One of the wrong ones moves to the other side of its goal.
        let turn = |values: &mut [i32; AREA], distances: &[f32; AREA], mut skip: usize| {
            for (distance, &place) in distances.iter().zip(frequencies) {
                if distance.abs() > self.tolerance {
                    if skip == 0 {
                        let change = round(distance * self.step / worth(place));
                        let least = distance.signum() as i32;
                        values[place] += if change == 0 { least } else { change };
                        return;
                    }
                    skip -= 1;
                }
            }
        };
        for attempt in 0..TRIES {
            if left == 0 {
                break;
            }
            let mut other = values;
            if attempt >= 4 && self.cycle > 0 {
                // A value that is a whole cycle away means the same, and is
                // only a little larger when it was one.
                let place = frequencies[next(count)];
                if other[place].abs() != 1 {
                    continue;
                }
                other[place] -= other[place] * self.cycle;
            } else {
                turn(&mut other, &distances, next(left));
            }
            let mut seen = self.look(aim, number, &decode(clean, &other, steps).0);
            let mut still = wrong(&seen);
            if still == 1 && attempt >= 4 {
                turn(&mut other, &seen, 0);
                seen = self.look(aim, number, &decode(clean, &other, steps).0);
                still = wrong(&seen);
            }
            if still < left || still == left && attempt < 4 {
                (values, distances, left) = (other, seen, still);
            }
        }
        (values, left == 0)
    }
}

/// The clean background, both as hidden frames and as brightness.
pub(crate) struct Clean {
    frames: Receiver<io::Result<Vec<u8>>>,
    luma: Prefetch,
    length: usize,
    // The programs stop when this goes away.
    _encoder: Process,
    _decoder: Process,
}

/// The quality of the background (CRF). The noise of the data hides more than
/// this loses.
pub(crate) const QUALITY: u8 = 40;
/// What the user sees as the encoder.
pub(crate) const NAME: &str = "libvpx-vp9 for the background, built in for the data";

/// How the background is stored.
pub(crate) struct Economy<'a> {
    /// Frames per second, which may be a fraction.
    pub rate: &'a str,
    pub crf: u8,
    /// The most bits per second.
    pub limit: u64,
    /// Frames between two key frames.
    pub interval: u32,
}

impl Clean {
    pub fn start(
        tools: &Tools,
        path: &Path,
        (width, height): (usize, usize),
        economy: &Economy,
    ) -> Result<Self> {
        let mut cmd = tools.command();
        let scale = format!("scale={width}:{height}:flags=bicubic,setsar=1,format=yuv420p");
        cmd.args(["-stream_loop", "-1", "-i"])
            .arg(local_path(path))
            .args(["-an", "-sn", "-dn", "-vf", &scale, "-r", economy.rate])
            .args(tools.frame_sync_cfr_args()?)
            .stdin(Stdio::null());
        cmd.args(["-c:v", "libvpx-vp9", "-pix_fmt", "yuv420p"])
            .args(["-deadline", "realtime", "-cpu-used", "8"])
            .args(["-crf", &economy.crf.to_string()])
            .args(["-b:v", &economy.limit.to_string()])
            .args(["-g", &economy.interval.to_string()])
            .args(["-error-resilient", "default", "-lag-in-frames", "0"])
            .args(["-auto-alt-ref", "0", "-aq-mode", "0"])
            .args(["-row-mt", "1", "-tile-columns", "2"])
            .args(["-threads:v", &tools.threads.to_string()])
            .args(["-flush_packets", "1", "-f", "ivf", "pipe:1"])
            .stdout(Stdio::piped());
        let mut encoder = tools.spawn(cmd)?;
        let coded = encoder
            .child
            .stdout
            .take()
            .context("missing FFmpeg stdout")?;
        let mut cmd = tools.command();
        let frame_sync = tools.frame_sync_args()?;
        cmd.args(["-threads", &tools.threads.to_string()])
            .args(["-f", "ivf", "-i", "pipe:0", "-an"])
            .args(["-vf", "format=yuv420p,extractplanes=y"])
            .args(frame_sync)
            .args(["-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut decoder = tools.spawn(cmd)?;
        let luma = decoder
            .child
            .stdout
            .take()
            .context("missing FFmpeg stdout")?;
        let mut pipe = decoder.child.stdin.take().context("missing FFmpeg stdin")?;

        // The brightness arrives later than the frame it belongs to, so there
        // is no limit here; the pipes hold back the encoder.
        let (ready, frames) = mpsc::channel();
        std::thread::spawn(move || {
            let mut coded = io::BufReader::with_capacity(1 << 20, coded);
            let mut relay = || -> io::Result<()> {
                let mut head = [0; 32];
                coded.read_exact(&mut head)?;
                pipe.write_all(&head)?;
                loop {
                    let mut head = [0; 12];
                    coded.read_exact(&mut head)?;
                    let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
                    let mut frame = vec![0; size as usize];
                    coded.read_exact(&mut frame)?;
                    let hidden = vp9::hide(&frame, width)
                        .ok_or_else(|| io::Error::other("unknown kind of VP9 stream"))?;
                    if ready.send(Ok(hidden)).is_err() {
                        return Ok(());
                    }
                    pipe.write_all(&head)?;
                    pipe.write_all(&frame)?;
                    pipe.flush()?;
                }
            };
            if let Err(error) = relay() {
                let _ = ready.send(Err(error));
            }
        });
        Ok(Self {
            frames,
            luma: Prefetch::new(luma),
            length: width * height,
            _encoder: encoder,
            _decoder: decoder,
        })
    }

    /// The next picture: the hidden frame and its brightness.
    pub fn next(&mut self) -> Result<(Vec<u8>, Vec<u8>)> {
        let frame = self
            .frames
            .recv()
            .context("the background encoder stopped")?
            .context("could not read the encoded background")?;
        let mut luma = vec![0; self.length];
        self.luma
            .read_exact(&mut luma)
            .context("could not read the encoded background")?;
        Ok((frame, luma))
    }
}

/// The start of a simple file with VP9 frames.
fn ivf_head((width, height): (usize, usize), fps: u8) -> Result<Vec<u8>> {
    ensure!(width.max(height) < 1 << 16, "the video is too large");
    let mut head = b"DKIF\0\0\x20\0VP90".to_vec();
    head.extend_from_slice(&(width as u16).to_le_bytes());
    head.extend_from_slice(&(height as u16).to_le_bytes());
    head.extend_from_slice(&u32::from(fps).to_le_bytes());
    head.extend_from_slice(&1u32.to_le_bytes());
    head.extend_from_slice(&[0; 8]);
    Ok(head)
}

/// Sends finished frames to FFmpeg, which adds the sound and writes the MP4.
pub(crate) struct Muxer {
    pipe: io::BufWriter<std::process::ChildStdin>,
    process: Process,
    frames: u64,
}

impl Muxer {
    /// `sound` is a video that repeats until the frames end.
    pub fn start(
        tools: &Tools,
        (width, height): (usize, usize),
        fps: u8,
        sound: Option<&Path>,
        output: &Path,
    ) -> Result<Self> {
        let mut cmd = tools.command();
        cmd.args(["-y", "-f", "ivf", "-i", "pipe:0"]);
        if let Some(path) = sound {
            cmd.args(["-stream_loop", "-1", "-i"])
                .arg(local_path(path))
                .args(["-map", "0:v", "-map", "1:a:0?", "-shortest"])
                .args(["-c:a", "aac", "-b:a", "192k"]);
        }
        cmd.args(["-c:v", "copy", "-movflags", "+faststart", "-f", "mp4"])
            .arg(local_path(output))
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
        let mut process = tools.spawn(cmd)?;
        let pipe = process.child.stdin.take().context("missing FFmpeg stdin")?;
        let mut pipe = io::BufWriter::with_capacity(1 << 20, pipe);
        pipe.write_all(&ivf_head((width, height), fps)?)?;
        Ok(Self {
            pipe,
            process,
            frames: 0,
        })
    }

    pub fn push(&mut self, frame: &[u8]) -> Result<()> {
        let mut send = || {
            self.pipe.write_all(&(frame.len() as u32).to_le_bytes())?;
            self.pipe.write_all(&self.frames.to_le_bytes())?;
            self.pipe.write_all(frame)
        };
        send().context("could not send a frame to FFmpeg")?;
        self.frames += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<u64> {
        let pipe = self.pipe.into_inner().map_err(|error| error.into_error());
        match pipe {
            Ok(pipe) => drop(pipe),
            Err(error) => return Err(self.process.explain(error.into())),
        }
        self.process.finish()?;
        Ok(self.frames)
    }
}

/// Lays data over the background and writes the video. Returns the number of
/// frames.
///
/// `feed` gets a function that takes the data of one picture after the other,
/// and `draw` makes the frame of one from the data and the brightness below.
/// Every picture stays for `hold` frames.
pub(crate) fn lay<T: Send + Sync>(
    mut clean: Clean,
    mut muxer: Muxer,
    hold: u32,
    draw: impl Fn(&T, &[u8]) -> Vec<u8> + Sync + Send,
    mut show: impl FnMut(u64) -> Result<()> + Send,
    feed: impl FnOnce(&mut dyn FnMut(T) -> Result<()>) -> Result<()>,
) -> Result<u64> {
    let batch = rayon::current_num_threads().max(2);
    std::thread::scope(|scope| -> Result<u64> {
        let (pictures, incoming) = mpsc::sync_channel::<T>(2 * batch);
        let (prepared, batches) = mpsc::sync_channel(1);
        let (finished, frames) = mpsc::sync_channel::<Vec<Vec<u8>>>(1);
        // Collects what belongs together.
        let collector = scope.spawn(move || -> Result<()> {
            loop {
                let mut group = Vec::with_capacity(batch);
                for data in incoming.iter().take(batch) {
                    let (frame, luma) = clean.next()?;
                    group.push((data, frame, luma));
                }
                if group.is_empty() || prepared.send(group).is_err() {
                    return Ok(());
                }
            }
        });
        let drawer = scope.spawn(move || {
            for group in batches {
                let frames = group
                    .par_iter()
                    .map(|(data, frame, luma)| vp9::bundle(&[frame, &draw(data, luma)]))
                    .collect();
                if finished.send(frames).is_err() {
                    return;
                }
            }
        });
        let writer = scope.spawn(move || -> Result<u64> {
            for group in frames {
                for frame in &group {
                    muxer.push(frame)?;
                    for _ in 1..hold {
                        muxer.push(&vp9::AGAIN)?;
                    }
                }
                show(muxer.frames)?;
            }
            muxer.finish()
        });
        let fed = feed(&mut |data| {
            ensure!(
                pictures.send(data).is_ok(),
                "the video could not be written"
            );
            Ok(())
        });
        drop(pictures);
        // The first one that failed knows why.
        let collected = collector.join().expect("a thread stopped");
        drawer.join().expect("a thread stopped");
        let written = writer.join().expect("a thread stopped")?;
        collected?;
        fed?;
        Ok(written)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lattice::Grid;
    use std::process::Command;

    /// The brightness of a video that FFmpeg reads.
    fn read(packets: &[Vec<u8>], (width, height): (usize, usize)) -> Vec<u8> {
        let mut data = ivf_head((width, height), 30).unwrap();
        for (packet, time) in packets.iter().zip(0u64..) {
            data.extend_from_slice(&(packet.len() as u32).to_le_bytes());
            data.extend_from_slice(&time.to_le_bytes());
            data.extend_from_slice(packet);
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ivf");
        std::fs::write(&path, data).unwrap();
        let output = Command::new("ffmpeg")
            .args(["-v", "warning", "-i"])
            .arg(&path)
            .args([
                "-vf",
                "format=yuv420p,extractplanes=y",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
        output.stdout
    }

    struct Thirds;

    impl Aim for Thirds {
        fn aim(&self, block: usize, values: &mut [f32]) {
            for (value, at) in values.iter_mut().zip(0..) {
                let goal = ((block * 7 + at * at * 5) % 11 % 3) as f32;
                *value = goal + 3.0 * ((*value - goal) / 3.0).round();
            }
        }
    }

    /// Compares what FFmpeg makes of a frame over grey with what is expected.
    fn check(size: (usize, usize), luma: &[u8], intensity: i16) {
        let shape = Grid::thirds(size.0, size.1, intensity).unwrap().shape();
        let (values, parts) = shape.values(luma, &Thirds);
        let data = shape.draw(luma, &Thirds);
        let seen = read(&[vp9::bundle(&[&vp9::grey(size.0, size.1), &data])], size);
        assert_eq!(seen.len(), luma.len());
        let across = size.0.div_ceil(BLOCK);
        for (block, coded) in values.as_chunks::<AREA>().0.iter().enumerate() {
            let mut values = [0; AREA];
            for (value, &place) in coded.iter().zip(&SCAN) {
                values[usize::from(place)] = i32::from(*value);
            }
            let quality = shape.qualities[usize::from(parts[block])];
            let (pixels, _) = decode(&[128; AREA], &values, quality.steps());
            let (row, column) = (block / across * BLOCK, block % across * BLOCK);
            for (at, pixel) in pixels.iter().enumerate() {
                let (x, y) = (column + at % BLOCK, row + at / BLOCK);
                if x < size.0 && y < size.1 {
                    let seen = f32::from(seen[y * size.0 + x]);
                    assert_eq!(seen, *pixel, "{size:?}, {intensity}, block {block}");
                }
            }
        }
    }

    #[test]
    fn decoders_make_exactly_the_same_pixels() {
        check((200, 104), &vec![128; 200 * 104], 40);
        // Hard edges need large values and several qualities, and every size
        // is divided in another way.
        let sizes = (0..18).map(|at| (330 + 26 * at, 290 + 14 * (at * 5 % 18)));
        sizes.collect::<Vec<_>>().into_par_iter().for_each(|size| {
            let mut random = 7u32;
            let luma: Vec<u8> = (0..size.0 * size.1)
                .map(|at| {
                    let (x, y) = (at % size.0, at / size.0);
                    random = random.wrapping_mul(0x2c1b_3c6d).wrapping_add(0x297a_2d39);
                    match (x / 40 + y / 24) % 3 {
                        0 => 100,
                        1 => (random >> 31) as u8 * 255,
                        _ => (random >> 24) as u8,
                    }
                })
                .collect();
            for intensity in [5, 12, 40] {
                check(size, &luma, intensity);
            }
        });
    }
}
