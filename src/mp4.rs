//! Writes and reads MP4 files with one H.264 video, without FFmpeg.
//!
//! The index is in front of the video, because websites want that. Frames can
//! be written in any order and place, also by several threads.

use crate::avc::{Headers, SIDE};
use crate::vp9;
use anyhow::{Context, Result, ensure};
use std::fs::File;
use std::io;
use std::ops::Range;

/// The part of the file where a frame is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    pub offset: u64,
    pub size: u32,
}

pub struct Video {
    pub width: usize,
    pub height: usize,
    pub fps: u8,
}

/// The kind of video in the file.
#[derive(Clone, Copy)]
pub enum Codec<'a> {
    H264(&'a Headers),
    Vp9,
}

/// Writes at a place in the file, whatever other threads do.
pub fn write_at(file: &File, data: &[u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::write_all_at(file, data, offset);
    #[cfg(windows)]
    {
        let (mut data, mut offset) = (data, offset);
        while !data.is_empty() {
            let count = std::os::windows::fs::FileExt::seek_write(file, data, offset)?;
            if count == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            data = &data[count..];
            offset += count as u64;
        }
        Ok(())
    }
}

/// Reads from a place in the file, whatever other threads do.
pub fn read_at(file: &File, data: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_exact_at(file, data, offset);
    #[cfg(windows)]
    {
        let (mut data, mut offset) = (data, offset);
        while !data.is_empty() {
            let count = std::os::windows::fs::FileExt::seek_read(file, data, offset)?;
            if count == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            data = &mut data[count..];
            offset += count as u64;
        }
        Ok(())
    }
}

/// A box: its length, its name and its contents.
fn wrap(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let length = 8 + parts.iter().map(|part| part.len()).sum::<usize>();
    let mut out = Vec::with_capacity(length);
    out.extend_from_slice(&(length as u32).to_be_bytes());
    out.extend_from_slice(name);
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

/// No rotation, no zoom.
const MATRIX: [u32; 9] = [1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30];
/// Units per second.
const CLOCK: u32 = 90_000;

fn h264_settings(headers: &Headers) -> Vec<u8> {
    let sequence = &headers.sequence;
    let mut settings = vec![1, sequence[1], sequence[2], sequence[3], 0xff, 0xe1];
    settings.extend_from_slice(&(sequence.len() as u16).to_be_bytes());
    settings.extend_from_slice(sequence);
    settings.push(1);
    settings.extend_from_slice(&(headers.picture.len() as u16).to_be_bytes());
    settings.extend_from_slice(&headers.picture);
    if sequence[1] == 100 {
        settings.extend_from_slice(&[0xfd, 0xf8, 0xf8, 0]);
    }
    settings
}

/// Units per second, and how many of them a frame takes.
fn times(video: &Video) -> (u32, u32) {
    let step = CLOCK / u32::from(video.fps);
    // Rates like 7 per second do not divide the clock.
    if step * u32::from(video.fps) == CLOCK {
        (CLOCK, step)
    } else {
        (u32::from(video.fps) * 1000, 1000)
    }
}

/// Tells about the video. `table` says where the frames are, and `more` comes
/// after the video.
fn about(video: &Video, codec: Codec, frames: u64, table: &[u8], more: &[u8]) -> Vec<u8> {
    let (clock, step) = times(video);
    let long = (frames * u64::from(step)).to_be_bytes();
    let size = [(video.width as u32) << 16, (video.height as u32) << 16];

    let mut entry = vec![0; 78];
    entry[7] = 1;
    entry[24..26].copy_from_slice(&(video.width as u16).to_be_bytes());
    entry[26..28].copy_from_slice(&(video.height as u16).to_be_bytes());
    entry[28..36].copy_from_slice(&words(&[0x48_0000; 2]));
    entry[41] = 1;
    entry[75] = 24;
    entry[76..].fill(0xff);
    let entry = match codec {
        Codec::H264(headers) => {
            let settings = wrap(b"avcC", &[&h264_settings(headers)]);
            wrap(b"avc1", &[&entry, &settings])
        }
        Codec::Vp9 => {
            let level = vp9::level(video.width, video.height, video.fps);
            // Eight bits, colours at a quarter of the size, of an unknown kind.
            let settings = [1, 0, 0, 0, 0, level, 0x82, 2, 2, 2, 0, 0];
            wrap(b"vp09", &[&entry, &wrap(b"vpcC", &[&settings])])
        }
    };

    let data = wrap(
        b"dref",
        &[&words(&[0, 1]), &wrap(b"url ", &[&[0, 0, 0, 1]])],
    );
    let info = wrap(
        b"minf",
        &[
            &wrap(b"vmhd", &[&words(&[1, 0, 0])]),
            &wrap(b"dinf", &[&data]),
            &wrap(
                b"stbl",
                &[&wrap(b"stsd", &[&words(&[0, 1]), &entry]), table],
            ),
        ],
    );
    let media = wrap(
        b"mdia",
        &[
            // Version 1 has room for long videos; "und" is no language.
            &wrap(
                b"mdhd",
                &[
                    &words(&[1 << 24, 0, 0, 0, 0, clock]),
                    &long,
                    &words(&[0x55c4_0000]),
                ],
            ),
            &wrap(
                b"hdlr",
                &[&words(&[0, 0]), b"vide", &[0; 12], b"VideoHandler\0"],
            ),
            &info,
        ],
    );
    let track = wrap(
        b"trak",
        &[
            &wrap(
                b"tkhd",
                &[
                    &words(&[1 << 24 | 3, 0, 0, 0, 0, 1, 0]),
                    &long,
                    &words(&[0; 4]),
                    &words(&MATRIX),
                    &words(&size),
                ],
            ),
            &media,
        ],
    );
    let index = wrap(
        b"moov",
        &[
            &wrap(
                b"mvhd",
                &[
                    &words(&[1 << 24, 0, 0, 0, 0, clock]),
                    &long,
                    &words(&[1 << 16, 1 << 24, 0, 0]),
                    &words(&MATRIX),
                    &words(&[0, 0, 0, 0, 0, 0, 2]),
                ],
            ),
            &track,
            more,
        ],
    );
    let brands: &[u8] = match codec {
        Codec::H264(_) => b"isomiso2avc1mp41",
        Codec::Vp9 => b"isomiso2mp41",
    };
    let mut out = wrap(b"ftyp", &[b"isom", &words(&[0x200]), brands]);
    out.extend(index);
    out
}

/// The start of the file up to the first frame. Its length only depends on the
/// number of frames and key frames. `keys` counts from one; empty means that
/// every frame is a key frame.
fn start(video: &Video, codec: Codec, samples: &[Sample], keys: &[u32], end: u64) -> Vec<u8> {
    let frames = samples.len() as u32;
    let sizes: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.size.to_be_bytes())
        .collect();
    let offsets: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.offset.to_be_bytes())
        .collect();
    let mut table = [
        wrap(b"stts", &[&words(&[0, 1, frames, times(video).1])]),
        wrap(b"stsc", &[&words(&[0, 1, 1, 1, 1])]),
        wrap(b"stsz", &[&words(&[0, 0, frames]), &sizes]),
        wrap(b"co64", &[&words(&[0, frames]), &offsets]),
    ]
    .concat();
    if !keys.is_empty() {
        let count = [0, keys.len() as u32];
        table.extend(wrap(b"stss", &[&words(&count), &words(keys)]));
    }
    let mut out = about(video, codec, u64::from(frames), &table, &[]);
    let length = end.saturating_sub(out.len() as u64);
    out.extend_from_slice(&words(&[1]));
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&length.to_be_bytes());
    out
}

/// What makes FFmpeg write the index in the right way. A video that is
/// uploaded while it is made may not change any more once it is written, so it
/// gets a small index for every few seconds, and other videos one in front.
/// The start waits for the first sound (`delay_moov`), which it describes.
pub fn index_flags(uploading: bool) -> &'static str {
    if uploading {
        "+frag_keyframe+empty_moov+default_base_moof+delay_moov"
    } else {
        "+faststart"
    }
}

/// Writes a video from start to end, with a small index for every group of
/// frames that starts with a key frame.
pub struct Stream<'a> {
    file: &'a File,
    /// How long a frame is.
    step: u64,
    end: u64,
    /// The time of the group that is being collected.
    time: u64,
    data: Vec<u8>,
    sizes: Vec<u32>,
    /// The time and the place of every group.
    groups: Vec<(u64, u64)>,
}

impl<'a> Stream<'a> {
    pub fn new(file: &'a File, video: &Video, codec: Codec, frames: u64) -> Result<Self> {
        let step = u64::from(times(video).1);
        let table = [
            wrap(b"stts", &[&[0; 8]]),
            wrap(b"stsc", &[&[0; 8]]),
            wrap(b"stsz", &[&[0; 12]]),
            wrap(b"stco", &[&[0; 8]]),
        ]
        .concat();
        let length = (frames * step).to_be_bytes();
        // What holds for every frame: how long it is, and that others are
        // needed to show it.
        let usual = words(&[0, 1, 1, step as u32, 0, 0x0101_0000]);
        let more = wrap(
            b"mvex",
            &[
                &wrap(b"mehd", &[&words(&[1 << 24]), &length]),
                &wrap(b"trex", &[&usual]),
            ],
        );
        let start = about(video, codec, 0, &table, &more);
        let mut stream = Self {
            file,
            step,
            end: 0,
            time: 0,
            data: Vec::new(),
            sizes: Vec::new(),
            groups: Vec::new(),
        };
        stream.write(&start)?;
        Ok(stream)
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        write_at(self.file, data, self.end)
            .context("could not write the video (check free disk space)")?;
        self.end += data.len() as u64;
        Ok(())
    }

    /// Adds the next frame.
    pub fn push(&mut self, frame: &[u8], key: bool) -> Result<()> {
        if key {
            self.write_group()?;
        }
        self.sizes.push(frame.len() as u32);
        self.data.extend_from_slice(frame);
        Ok(())
    }

    fn write_group(&mut self) -> Result<()> {
        if self.sizes.is_empty() {
            return Ok(());
        }
        let number = self.groups.len() as u32 + 1;
        let index = |data: u32| {
            wrap(
                b"moof",
                &[
                    &wrap(b"mfhd", &[&words(&[0, number])]),
                    &wrap(
                        b"traf",
                        &[
                            // Places count from the start of this index.
                            &wrap(b"tfhd", &[&words(&[0x02_0000, 1])]),
                            &wrap(b"tfdt", &[&words(&[1 << 24]), &self.time.to_be_bytes()]),
                            &wrap(
                                b"trun",
                                &[
                                    // The place of the data, the first frame
                                    // is a key frame, and all sizes.
                                    &words(&[0x205, self.sizes.len() as u32, data, 0x0200_0000]),
                                    &words(&self.sizes),
                                ],
                            ),
                        ],
                    ),
                ],
            )
        };
        let length = index(0).len() as u32 + 8;
        let mut out = index(length);
        let size =
            u32::try_from(self.data.len() + 8).context("a part of the video is too large")?;
        out.extend_from_slice(&size.to_be_bytes());
        out.extend_from_slice(b"mdat");
        out.append(&mut self.data);
        self.groups.push((self.time, self.end));
        self.time += self.sizes.len() as u64 * self.step;
        self.sizes.clear();
        self.write(&out)
    }

    /// Ends the video with a list of all groups. Without it, FFmpeg has to
    /// read everything before the place where it wants to start.
    pub fn finish(mut self) -> Result<()> {
        self.write_group()?;
        let mut list = words(&[1 << 24, 1, 0, self.groups.len() as u32]);
        for (time, place) in &self.groups {
            list.extend_from_slice(&time.to_be_bytes());
            list.extend_from_slice(&place.to_be_bytes());
            list.extend_from_slice(&[1; 3]);
        }
        let list = wrap(b"tfra", &[&list]);
        // The last number is the length of this whole list.
        let length = (8 + list.len() + 16) as u32;
        let last = wrap(b"mfro", &[&words(&[0, length])]);
        self.write(&wrap(b"mfra", &[&list, &last]))
    }
}

/// Where the first frame of a new file can go.
pub fn first_offset(video: &Video, codec: Codec, frames: usize, keys: usize) -> u64 {
    let nothing = vec![Sample::default(); frames];
    start(video, codec, &nothing, &vec![0; keys], 0).len() as u64
}

/// Writes everything around the frames; `end` is the end of the last one.
pub fn finish(
    file: &File,
    video: &Video,
    codec: Codec,
    samples: &[Sample],
    keys: &[u32],
    end: u64,
) -> Result<()> {
    write_at(file, &start(video, codec, samples, keys, end), 0)
        .context("could not write the index of the video")
}

fn number(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn long(data: &[u8], at: usize) -> Option<u64> {
    let bytes = data.get(at..at.checked_add(8)?)?;
    Some(u64::from_be_bytes(bytes.try_into().ok()?))
}

/// The contents of the first box with this name.
fn find<'a>(mut data: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    loop {
        let length = number(data, 0)? as usize;
        let whole = data.get(..length).filter(|_| length >= 8)?;
        if &whole[4..8] == name {
            return Some(&whole[8..]);
        }
        data = &data[length..];
    }
}

/// The H.264 or VP9 video in an MP4 file.
pub struct Index {
    pub vp9: bool,
    pub width: usize,
    pub height: usize,
    pub fps: f64,
    pub samples: Vec<Sample>,
}

impl Index {
    /// `None` for everything that this simple reader does not know.
    pub fn read(file: &File) -> Option<Self> {
        let end = file.metadata().ok()?.len();
        let mut at = 0;
        let data = loop {
            let mut head = [0; 16];
            read_at(file, &mut head[..8], at).ok()?;
            let (length, skip) = match number(&head, 0)? {
                1 => {
                    read_at(file, &mut head[8..], at + 8).ok()?;
                    (long(&head, 8)?, 16)
                }
                length => (u64::from(length), 8),
            };
            if length < skip || length > end - at {
                return None;
            }
            if &head[4..8] == b"moov" {
                let mut data = vec![0; usize::try_from(length - skip).ok()?];
                read_at(file, &mut data, at + skip).ok()?;
                break data;
            }
            at += length;
        };
        Self::parse(&data, end)
    }

    fn parse(data: &[u8], end: u64) -> Option<Self> {
        // The first track is the video in all files that matter here.
        let media = find(find(data, b"trak")?, b"mdia")?;
        let table = find(find(media, b"minf")?, b"stbl")?;
        let kinds = find(table, b"stsd")?.get(8..)?;
        let h264 = find(kinds, b"avc1");
        let vp9 = h264.is_none();
        let entry = h264.or_else(|| find(kinds, b"vp09"))?;
        let side = |at: usize| {
            Some(usize::from(u16::from_be_bytes([
                *entry.get(at)?,
                *entry.get(at + 1)?,
            ])))
        };
        // Frames that have their length in four bytes in front.
        if !vp9 && find(entry.get(78..)?, b"avcC")?.get(4)? & 3 != 3 {
            return None;
        }
        let header = find(media, b"mdhd")?;
        let clock = number(header, if *header.first()? == 1 { 20 } else { 12 })?;
        let step = number(find(table, b"stts")?, 12)?;

        let sizes = find(table, b"stsz")?;
        let (fixed, count) = (number(sizes, 4)?, number(sizes, 8)? as usize);
        // Every frame is in the file, so a wrong number is noticed here.
        if count as u64 > end {
            return None;
        }
        let size = |index: usize| match fixed {
            0 => number(sizes, 12 + 4 * index),
            fixed => Some(fixed),
        };
        let wide = find(table, b"co64");
        let places = match wide {
            Some(places) => places,
            None => find(table, b"stco")?,
        };
        let groups = find(table, b"stsc")?;
        let kinds = number(groups, 4)? as usize;
        let mut samples = Vec::with_capacity(count);
        let mut kind = 0;
        for chunk in 0..number(places, 4)? {
            while kind + 1 < kinds && number(groups, 8 + 12 * (kind + 1))? <= chunk + 1 {
                kind += 1;
            }
            let mut offset = match wide {
                Some(places) => long(places, 8 + 8 * chunk as usize)?,
                None => u64::from(number(places, 8 + 4 * chunk as usize)?),
            };
            for _ in 0..number(groups, 12 + 12 * kind)? {
                if samples.len() == count {
                    break;
                }
                let size = size(samples.len())?;
                if offset.checked_add(u64::from(size))? > end {
                    return None;
                }
                samples.push(Sample { offset, size });
                offset += u64::from(size);
            }
        }
        (samples.len() == count && count > 0 && step > 0).then_some(Self {
            vp9,
            width: side(24)?,
            height: side(26)?,
            fps: f64::from(clock) / f64::from(step),
            samples,
        })
    }
}

/// The picture in a frame: the part with type `kind`.
pub fn picture(sample: &[u8], kind: u8) -> Option<Range<usize>> {
    let mut at = 0;
    loop {
        let length = number(sample, at)? as usize;
        let from = at + 4;
        let end = from.checked_add(length)?;
        if sample.get(from)? & 31 == kind {
            // Cut off by damage is better than nothing.
            return Some(from..end.min(sample.len()));
        }
        at = end;
    }
}

/// Whether the frame fits the way that it is stored.
pub fn check(video: &Video) -> Result<()> {
    ensure!(
        video.width.max(video.height) < 1 << 16 && video.width.min(video.height) >= SIDE,
        "{}x{} is not a possible size for a video",
        video.width,
        video.height
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avc::Kind;

    #[test]
    fn an_index_is_read_back() -> Result<()> {
        for (fps, frames) in [(30, 1), (7, 5), (60, 300)] {
            let video = Video {
                width: 640,
                height: 360,
                fps,
            };
            let headers = Headers::new(Kind::Waves, 640, 360, fps, 1000);
            let from = first_offset(&video, Codec::H264(&headers), frames, 1);
            let samples: Vec<Sample> = (0..frames as u64)
                .map(|index| Sample {
                    offset: from + (frames as u64 - 1 - index) * 10,
                    size: 1 + index as u32 % 10,
                })
                .collect();
            let file = tempfile::tempfile()?;
            let end = from + frames as u64 * 10;
            file.set_len(end)?;
            finish(&file, &video, Codec::H264(&headers), &samples, &[1], end)?;
            let index = Index::read(&file).context("not readable")?;
            assert_eq!((index.width, index.height), (640, 360));
            assert!((index.fps - f64::from(fps)).abs() < 1e-9);
            assert_eq!(index.samples, samples);
            // A file that was cut off is noticed.
            file.set_len(end - 10)?;
            assert!(Index::read(&file).is_none());
        }
        Ok(())
    }

    #[test]
    fn a_stream_never_changes_what_it_wrote() -> Result<()> {
        let video = Video {
            width: 640,
            height: 360,
            fps: 30,
        };
        let file = tempfile::tempfile()?;
        let read = || -> Result<Vec<u8>> {
            let mut data = vec![0; file.metadata()?.len() as usize];
            read_at(&file, &mut data, 0)?;
            Ok(data)
        };
        let mut stream = Stream::new(&file, &video, Codec::Vp9, 10)?;
        let mut before = read()?;
        let mut places = Vec::new();
        for number in 0..10u8 {
            stream.push(&[number; 5], number % 4 == 0)?;
            let now = read()?;
            assert!(now.starts_with(&before), "frame {number}");
            if now.len() > before.len() {
                places.push(before.len() as u64);
            }
            before = now;
        }
        places.push(before.len() as u64);
        stream.finish()?;
        let whole = read()?;
        assert!(whole.starts_with(&before));
        // The first number of every group is the length of its index.
        for (index, &place) in places.iter().enumerate() {
            let group = &whole[place as usize..];
            assert_eq!(&group[4..8], b"moof");
            let length = number(group, 0).context("no length")? as usize;
            assert_eq!(&group[length + 4..length + 8], b"mdat");
            assert_eq!(group[length + 8], index as u8 * 4);
        }
        assert_eq!(places.len(), 3);
        let end = number(&whole, whole.len() - 4).context("no end")? as usize;
        assert_eq!(&whole[whole.len() - end + 4..][..4], b"mfra");
        Ok(())
    }

    #[test]
    fn damaged_indexes_never_panic() -> Result<()> {
        let video = Video {
            width: 640,
            height: 360,
            fps: 30,
        };
        let headers = Headers::new(Kind::Raw, 640, 368, 30, 1000);
        let samples = vec![Sample { offset: 9, size: 9 }; 9];
        let data = start(&video, Codec::H264(&headers), &samples, &[], 5000);
        let index = &data[32 + 8..];
        assert!(Index::parse(index, 5000).is_some());
        for at in 0..index.len() {
            for value in [0, 1, 127, 255] {
                let mut damaged = index.to_vec();
                damaged[at] = value;
                let _ = Index::parse(&damaged, 5000);
            }
            let _ = Index::parse(&index[..at], 5000);
        }
        Ok(())
    }

    #[test]
    fn a_picture_is_found_between_other_parts() {
        let sample = [0, 0, 0, 2, 0x67, 9, 0, 0, 0, 3, 0x65, 1, 2];
        assert_eq!(picture(&sample, 5), Some(10..13));
        assert_eq!(picture(&sample[..12], 5), Some(10..12));
        assert_eq!(picture(&sample, 1), None);
    }
}
