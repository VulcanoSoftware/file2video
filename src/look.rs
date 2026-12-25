//! Looks at files in a video without restoring them. Nothing of them is
//! written to a disk, and nothing is shown before all bytes were checked.

use crate::video::{Tools, size_text};
use crate::worker;
use anyhow::{Context, Result, ensure};
use std::io::{self, Write};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

/// Somebody who gets to see the files in a video, one after another.
pub trait Eye: Send {
    fn start(&mut self, path: &str, size: u64) -> Result<()>;
    fn data(&mut self, data: &[u8]) -> Result<()>;
    fn end(&mut self) -> Result<()>;
}

pub type Shared = Arc<Mutex<dyn Eye>>;

/// For everybody who holds a `Shared`.
pub fn with<T>(eye: &Shared, work: impl FnOnce(&mut dyn Eye) -> T) -> T {
    work(&mut *eye.lock().unwrap_or_else(|error| error.into_inner()))
}

/// Everything stays in memory, so a file cannot be larger than this.
pub const LARGEST: u64 = 64 << 20;

/// Keeps files to show them.
#[derive(Default)]
pub struct View {
    pub files: Vec<(String, Zeroizing<Vec<u8>>)>,
    size: u64,
}

impl Eye for View {
    fn start(&mut self, path: &str, size: u64) -> Result<()> {
        self.size += size;
        ensure!(
            self.size <= LARGEST,
            "{path} is too large to look at ({}, and at most {} fits); restore it instead",
            size_text(size),
            size_text(LARGEST)
        );
        // No growing, which would leave copies behind.
        let room = Zeroizing::new(Vec::with_capacity(size as usize));
        self.files.push((path.to_owned(), room));
        Ok(())
    }

    fn data(&mut self, data: &[u8]) -> Result<()> {
        let (_, file) = self.files.last_mut().context("there is no file")?;
        file.extend_from_slice(data);
        Ok(())
    }

    fn end(&mut self) -> Result<()> {
        Ok(())
    }
}

/// A place where the text was found.
#[derive(Debug, PartialEq)]
pub struct Match {
    pub path: String,
    /// Counts from one; zero for the name of the file.
    pub line: u64,
    pub text: String,
}

/// Looks for text in the names and the contents of files.
pub struct Search {
    needle: String,
    pub found: Vec<Match>,
    /// There was more than fits.
    pub more: bool,
    path: String,
    line: u64,
    rest: Vec<u8>,
    /// The first bytes decide whether this is text.
    checked: bool,
    skip: bool,
}

/// Nobody reads more than this.
const MOST: usize = 1000;
/// Longer lines are searched in pieces.
const LONGEST_LINE: usize = 1 << 20;

/// The words around the first match, or nothing.
fn find(needle: &str, line: &[u8]) -> Option<String> {
    let before = if needle.is_ascii() && line.is_ascii() {
        // Most lines have no match, so this decides the speed.
        let lower = line.to_ascii_lowercase();
        memchr::memmem::find(&lower, needle.as_bytes())?
    } else {
        let text = String::from_utf8_lossy(line);
        let at = text.to_lowercase().find(needle)?;
        // A small letter can be longer than the capital.
        let ends = text.chars().scan(0, |end, letter| {
            *end += letter.to_lowercase().map(char::len_utf8).sum::<usize>();
            Some(*end)
        });
        ends.take_while(|&end| end <= at).count()
    };
    let text = String::from_utf8_lossy(line);
    let from = before.saturating_sub(50);
    let mut out: String = text.chars().skip(from).take(200).collect();
    if from > 0 {
        out.insert(0, '…');
    }
    Some(out.trim().to_owned())
}

impl Search {
    pub fn new(needle: &str) -> Result<Self> {
        ensure!(
            !needle.trim().is_empty() && !needle.contains('\n'),
            "there is nothing to look for"
        );
        Ok(Self {
            needle: needle.to_lowercase(),
            found: Vec::new(),
            more: false,
            path: String::new(),
            line: 0,
            rest: Vec::new(),
            checked: false,
            skip: false,
        })
    }

    fn look(&mut self, line: &[u8]) {
        let Some(text) = find(&self.needle, line) else {
            return;
        };
        if self.found.len() == MOST {
            self.more = true;
            return;
        }
        self.found.push(Match {
            path: self.path.clone(),
            line: self.line,
            text,
        });
    }
}

impl Eye for Search {
    fn start(&mut self, path: &str, _: u64) -> Result<()> {
        self.path = path.to_owned();
        self.line = 0;
        self.look(path.as_bytes());
        self.line = 1;
        self.rest.clear();
        (self.checked, self.skip) = (false, false);
        Ok(())
    }

    fn data(&mut self, data: &[u8]) -> Result<()> {
        if !self.checked {
            self.checked = true;
            self.skip = data[..data.len().min(4096)].contains(&0);
        }
        if self.skip {
            return Ok(());
        }
        let mut lines = data.split(|&byte| byte == b'\n').peekable();
        while let Some(piece) = lines.next() {
            let ended = lines.peek().is_some();
            if ended && self.rest.is_empty() {
                self.look(piece);
            } else {
                self.rest.extend_from_slice(piece);
                if ended || self.rest.len() > LONGEST_LINE {
                    let line = std::mem::take(&mut self.rest);
                    self.look(&line);
                    if !ended {
                        // The text may cross the border.
                        let keep = line.len() - self.needle.len().min(line.len());
                        self.rest.extend_from_slice(&line[keep + 1..]);
                    }
                }
            }
            self.line += u64::from(ended);
        }
        Ok(())
    }

    fn end(&mut self) -> Result<()> {
        let line = std::mem::take(&mut self.rest);
        self.look(&line);
        Ok(())
    }
}

/// The FFmpeg reader for a picture. Without one, the bytes could choose any
/// reader, also one that opens other files.
fn picture_kind(data: &[u8]) -> Option<&'static str> {
    Some(match data {
        [0xff, 0xd8, 0xff, ..] => "jpeg_pipe",
        [0x89, b'P', b'N', b'G', ..] => "png_pipe",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [b'B', b'M', ..] => "bmp_pipe",
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => "tiff_pipe",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "webp_pipe",
        _ => return None,
    })
}

impl View {
    /// Whether `send` needs FFmpeg.
    pub fn has_pictures(&self) -> bool {
        let mut files = self.files.iter();
        files.any(|(_, data)| picture_kind(data).is_some())
    }
}

/// The picture in the format that `preview::read` knows, made to fit.
fn picture(tools: &Tools, data: &[u8]) -> Option<Vec<u8>> {
    const SIZE: usize = 1200;
    let kind = picture_kind(data)?;
    let mut cmd = tools.command();
    cmd.args(["-protocol_whitelist", "pipe", "-f", kind, "-i", "pipe:0"])
        .args([
            "-vf",
            &format!(
                "scale=w='min(iw,{SIZE})':h='min(ih,{SIZE})':force_original_aspect_ratio=decrease,format=rgb24"
            ),
        ])
        .args(["-frames:v", "1", "-c:v", "ppm", "-f", "image2pipe", "pipe:1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let out = std::thread::scope(|scope| {
        scope.spawn(move || {
            let _ = stdin.write_all(data);
        });
        child.wait_with_output()
    });
    let pixels = out.ok()?.stdout;
    (!pixels.is_empty()).then_some(pixels)
}

/// The start of a file, if it is text.
fn text(data: &[u8]) -> Option<&str> {
    const SHOWN: usize = 200_000;
    let start = &data[..data.len().min(SHOWN)];
    if start.contains(&0) {
        return None;
    }
    match std::str::from_utf8(start) {
        Ok(text) => Some(text),
        // Half a letter at the end.
        Err(error) if error.error_len().is_none() && data.len() > SHOWN => {
            std::str::from_utf8(&start[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

/// What the window gets to see of a file.
#[derive(Debug, PartialEq)]
pub enum Shown {
    /// The start of it, and whether there is more.
    Text(String, bool),
    /// As `preview::read` knows it.
    Picture(Vec<u8>),
    Nothing,
}

/// Writes the files for the window.
pub fn send(tools: &Tools, view: &View, mut out: impl Write) -> io::Result<()> {
    for (path, data) in &view.files {
        worker::check()?;
        let made;
        let (kind, body) = if let Some(pixels) = picture(tools, data) {
            made = pixels;
            (b'P', &made[..])
        } else if let Some(text) = text(data) {
            let kind = if text.len() < data.len() { b'M' } else { b'T' };
            (kind, text.as_bytes())
        } else {
            (b'N', &[][..])
        };
        out.write_all(&[kind])?;
        out.write_all(&(path.len() as u32).to_be_bytes())?;
        out.write_all(path.as_bytes())?;
        out.write_all(&(body.len() as u32).to_be_bytes())?;
        out.write_all(body)?;
    }
    out.flush()
}

/// Reads what `send` wrote.
pub fn receive(mut data: &[u8]) -> Option<Vec<(String, Shown)>> {
    fn take<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
        let (length, rest) = data.split_at_checked(4)?;
        let length = u32::from_be_bytes(length.try_into().ok()?) as usize;
        let (taken, rest) = rest.split_at_checked(length)?;
        *data = rest;
        Some(taken)
    }
    let mut files = Vec::new();
    while let Some((&kind, rest)) = data.split_first() {
        data = rest;
        let path = String::from_utf8(take(&mut data)?.to_vec()).ok()?;
        let body = take(&mut data)?.to_vec();
        let shown = match kind {
            b'P' => Shown::Picture(body),
            b'T' | b'M' => Shown::Text(String::from_utf8(body).ok()?, kind == b'M'),
            _ => Shown::Nothing,
        };
        files.push((path, shown));
    }
    Some(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(needle: &str, files: &[(&str, &[u8])], step: usize) -> Vec<(String, u64)> {
        let mut search = Search::new(needle).unwrap();
        for (path, data) in files {
            search.start(path, data.len() as u64).unwrap();
            for piece in data.chunks(step) {
                search.data(piece).unwrap();
            }
            search.end().unwrap();
        }
        let found = search.found.into_iter();
        found.map(|found| (found.path, found.line)).collect()
    }

    #[test]
    fn text_is_found_wherever_the_bytes_are_cut() {
        let long = [vec![b'x'; LONGEST_LINE + 3], b"Needle".to_vec()].concat();
        let files: [(&str, &[u8]); 5] = [
            ("a/needle.txt", b"one\ntwo NEEDLE\n\nthe needle"),
            ("b.bin", b"\0needle"),
            ("c", b"needl\ne"),
            ("d", "caf\u{c9} needle\n\u{df}".as_bytes()),
            ("long", &long),
        ];
        let all = [
            ("a/needle.txt", 0),
            ("a/needle.txt", 2),
            ("a/needle.txt", 4),
            ("d", 1),
            ("long", 1),
        ]
        .map(|(path, line)| (path.to_owned(), line));
        for step in [3, 7, 1 << 19, 1 << 22] {
            // One byte at a time says nothing about a file that is not text.
            assert_eq!(search("Needle", &files, step), all, "{step}");
        }
        assert_eq!(search("CAFÉ", &files, 5), [("d".to_owned(), 1)]);
        assert!(Search::new(" ").is_err());
    }

    #[test]
    fn matches_show_the_words_around_them() {
        let line = format!("{}here{}", "é".repeat(100), "z".repeat(500));
        let text = find("here", line.as_bytes()).unwrap();
        assert!(text.starts_with('…') && text.contains("éhere"));
        assert_eq!(text.chars().count(), 201);
        assert_eq!(find("b", b"  abc\r").unwrap(), "abc");
        // The sign for kelvin is a capital k, and the small letter of the
        // Turkish capital i has two parts.
        assert_eq!(find("k", "20 \u{212a}".as_bytes()).unwrap(), "20 \u{212a}");
        let line = format!("{}Here", "\u{130}".repeat(200));
        let text = find("here", line.as_bytes()).unwrap();
        assert!(text.ends_with("\u{130}Here"), "{text}");
        assert_eq!(text.chars().count(), 55);
    }

    #[test]
    fn the_window_gets_what_was_sent() {
        let mut view = View::default();
        let long = "é".repeat(150_000);
        for (path, data) in [
            ("a", &b"text"[..]),
            ("b", b"\0\x01"),
            ("c", long.as_bytes()),
        ] {
            view.start(path, data.len() as u64).unwrap();
            view.data(data).unwrap();
        }
        assert!(view.start("huge", LARGEST).is_err());
        let tools = Tools {
            ffmpeg: "ffmpeg".into(),
            ffprobe: None,
            threads: 0,
            gpu: crate::video::Gpu::Off,
        };
        let mut out = Vec::new();
        send(&tools, &view, &mut out).unwrap();
        let files = receive(&out).unwrap();
        assert_eq!(files[0], ("a".into(), Shown::Text("text".into(), false)));
        assert_eq!(files[1], ("b".into(), Shown::Nothing));
        assert_eq!(files[2].1, Shown::Text("é".repeat(100_000), true));
        assert!(receive(&out[..out.len() - 1]).is_none());
    }
}
