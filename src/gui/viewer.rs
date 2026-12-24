//! Shows files from a video, finds text in them, and plays videos, all inside
//! the window. Other processes do the work; see `look.rs` and `play.rs`.

use super::job::{Job, Outcome};
use super::{danger, explain, hint, open_with_system, primary};
use crate::look::{self, LARGEST, Match, Shown};
use crate::play::Head;
use crate::preview;
use crate::video::{human_duration, size_text};
use eframe::egui::{self, Align, Id, Layout, Vec2};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel, sync_channel};
use std::time::{Duration, Instant};

/// The video that is looked at.
pub struct Reading<'a> {
    pub program: &'a Path,
    pub video: &'a Path,
    pub password: &'a str,
}

impl Reading<'_> {
    fn arguments(&self, command: &str) -> Vec<OsString> {
        // Nobody would understand a question here.
        vec![
            command.into(),
            "--no-download".into(),
            "--".into(),
            self.video.into(),
        ]
    }
}

/// A picture that is as large as possible, but fits.
fn fitted(texture: &egui::TextureHandle, room: Vec2) -> egui::Image<'_> {
    let size = texture.resolution_vec2();
    let scale = (room / size).min_elem().min(1.0);
    egui::Image::new(texture).fit_to_exact_size(size * scale)
}

/// The room in a window over the whole window.
fn room(ctx: &egui::Context) -> Vec2 {
    (ctx.content_rect().size() - Vec2::new(60.0, 170.0)).max(Vec2::splat(120.0))
}

enum Page {
    Text(String, bool),
    Picture(egui::TextureHandle),
    Problem(String),
}

/// Shows one file at a time.
#[derive(Default)]
pub struct Viewer {
    /// The number of the file that is on the screen.
    open: Option<usize>,
    pages: HashMap<String, Page>,
    job: Option<(Job, Receiver<Vec<u8>>, Vec<String>)>,
}

/// Pictures that are read together, so that the next one is there at once.
const AHEAD: usize = 24;
const AHEAD_SIZE: u64 = 40 << 20;
/// Files that were seen and can be shown again at once.
const BEHIND: usize = 8;

fn is_picture(path: &str) -> bool {
    const KINDS: [&str; 9] = [
        "jpg", "jpeg", "jfif", "png", "webp", "gif", "bmp", "tif", "tiff",
    ];
    let kind = path.rsplit_once('.').map_or("", |(_, kind)| kind);
    KINDS.iter().any(|known| known.eq_ignore_ascii_case(kind))
}

/// The file with this number, and the pictures behind it.
fn batch(files: &[(String, u64)], first: usize) -> Vec<String> {
    let mut left = AHEAD_SIZE.saturating_sub(files[first].1);
    let mut chosen = vec![files[first].0.clone()];
    for (path, size) in files[first + 1..].iter().filter(|file| is_picture(&file.0)) {
        if chosen.len() == AHEAD || *size > left {
            break;
        }
        left -= size;
        chosen.push(path.clone());
    }
    chosen
}

/// Whether the page of a file stays in the memory: those that were just seen,
/// and those that come next.
fn stays(path: &str, files: &[(String, u64)], open: usize) -> bool {
    let near = &files[open.saturating_sub(BEHIND)..=open];
    near.iter().any(|(file, _)| file == path) || batch(files, open).iter().any(|file| file == path)
}

impl Viewer {
    pub fn open(&mut self, index: usize) {
        self.open = Some(index);
    }

    fn load(&mut self, reading: &Reading, files: &[(String, u64)], ctx: &egui::Context) {
        let Some((path, size)) = self.open.and_then(|index| files.get(index)) else {
            return;
        };
        if let Some((job, data, paths)) = &mut self.job {
            ctx.request_repaint_after(Duration::from_millis(200));
            if let Some(outcome) = job.poll() {
                let seen = match outcome {
                    Outcome::Done { .. } => data.recv().ok().and_then(|data| look::receive(&data)),
                    Outcome::Failed { message, .. } => {
                        let problem = Page::Problem(explain(&message).1);
                        self.pages.insert(paths[0].clone(), problem);
                        None
                    }
                    Outcome::Cancelled => None,
                };
                for (path, shown) in seen.into_iter().flatten() {
                    let page = match shown {
                        Shown::Text(text, more) => Page::Text(text, more),
                        Shown::Picture(data) => match preview::read(&data) {
                            Some((size, pictures)) if !pictures.is_empty() => {
                                let image = egui::ColorImage::from_rgb(size, pictures[0]);
                                let options = egui::TextureOptions::LINEAR;
                                Page::Picture(ctx.load_texture(&path, image, options))
                            }
                            _ => Page::Problem("This picture is damaged.".to_owned()),
                        },
                        Shown::Nothing => Page::Problem(
                            "There is no preview for this kind of file. Restore it to open it."
                                .to_owned(),
                        ),
                    };
                    self.pages.insert(path, page);
                }
                let first = std::mem::take(&mut paths[0]);
                self.job = None;
                self.pages
                    .entry(first)
                    .or_insert_with(|| Page::Problem("This file could not be read.".to_owned()));
                if let Some(open) = self.open {
                    self.pages.retain(|path, _| stays(path, files, open));
                }
            }
        }
        if self.pages.contains_key(path) {
            return;
        }
        if *size > LARGEST {
            let text = format!("{} is too large to show here.", size_text(*size));
            self.pages.insert(path.clone(), Page::Problem(text));
            return;
        }
        let coming = self.job.as_ref();
        if coming.is_some_and(|(_, _, paths)| paths.contains(path)) {
            return;
        }
        // Another file is more important now.
        self.job = None;
        let paths = batch(files, self.open.unwrap_or(0));
        let mut arguments = reading.arguments("view");
        arguments.extend(paths.iter().map(OsString::from));
        match Job::start_reading(reading.program, &arguments, Some(reading.password), ctx) {
            Ok((job, mut out)) => {
                let (sender, receiver) = channel();
                std::thread::spawn(move || {
                    let mut data = Vec::new();
                    let _ = out.read_to_end(&mut data);
                    let _ = sender.send(data);
                });
                self.job = Some((job, receiver, paths));
            }
            Err(error) => {
                let problem = Page::Problem(error.to_string());
                self.pages.insert(path.clone(), problem);
            }
        }
    }

    /// Shows the open file over the rest of the window.
    pub fn show(&mut self, reading: &Reading, files: &[(String, u64)], ctx: &egui::Context) {
        self.load(reading, files, ctx);
        let Some(index) = self.open else { return };
        let Some((path, _)) = files.get(index) else {
            self.open = None;
            return;
        };
        let room = room(ctx);
        let mut close = false;
        let mut go = None;
        let response = egui::Modal::new(Id::unique("viewer")).show(ctx, |ui| {
            ui.set_width(room.x);
            ui.add(egui::Label::new(egui::RichText::new(path).strong()).truncate());
            match self.pages.get(path) {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        hint(ui, "Reading and checking the video...");
                    });
                }
                Some(Page::Picture(texture)) => {
                    ui.vertical_centered(|ui| ui.add(fitted(texture, room)));
                }
                Some(Page::Text(text, more)) => {
                    egui::ScrollArea::both()
                        .max_height(room.y)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let text = egui::RichText::new(text).monospace();
                            ui.add(egui::Label::new(text).extend());
                        });
                    if *more {
                        hint(ui, "This is only the start of the file.");
                    }
                }
                Some(Page::Problem(text)) => {
                    ui.label(text);
                }
            }
            ui.horizontal(|ui| {
                if index > 0 && ui.button("Previous").clicked() {
                    go = Some(index - 1);
                }
                if index + 1 < files.len() && ui.button("Next").clicked() {
                    go = Some(index + 1);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.add(primary(ui, "Close")).clicked();
                });
            });
        });
        ctx.input(|input| {
            if input.key_pressed(egui::Key::ArrowLeft) {
                go = index.checked_sub(1);
            } else if input.key_pressed(egui::Key::ArrowRight) && index + 1 < files.len() {
                go = Some(index + 1);
            }
        });
        if close || response.should_close() {
            self.open = None;
            // Nobody waits for the rest.
            self.job = None;
        } else if go.is_some() {
            self.open = go;
        }
    }
}

/// Finds text in the files.
#[derive(Default)]
pub struct Finder {
    job: Option<Job>,
    /// What the job looks for, or found.
    needle: String,
    found: Option<Vec<Match>>,
    problem: Option<String>,
}

impl Finder {
    pub fn start(&mut self, reading: &Reading, needle: &str, ctx: &egui::Context) {
        *self = Self {
            needle: needle.to_owned(),
            ..Self::default()
        };
        let mut arguments = reading.arguments("search");
        arguments.push(needle.into());
        match Job::start(reading.program, &arguments, Some(reading.password), ctx) {
            Ok(job) => self.job = Some(job),
            Err(error) => self.problem = Some(error.to_string()),
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &mut self.job else { return };
        ctx.request_repaint_after(Duration::from_millis(200));
        match job.poll() {
            None => return,
            Some(Outcome::Done { .. }) => self.found = Some(job.take_found()),
            Some(Outcome::Failed { message, .. }) => self.problem = Some(explain(&message).1),
            Some(Outcome::Cancelled) => {}
        }
        self.job = None;
    }

    /// Shows the places; returns the file that somebody wants to see.
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<String> {
        self.poll(ui.ctx());
        if self.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                hint(ui, "Searching in all files...");
                if ui.button("Stop").clicked() {
                    self.job = None;
                }
            });
        }
        if let Some(problem) = &self.problem {
            ui.label(danger(problem));
        }
        let found = self.found.as_ref()?;
        let mut files: Vec<&str> = found.iter().map(|found| found.path.as_str()).collect();
        files.dedup();
        hint(
            ui,
            &match found.len() {
                0 => format!(
                    "\"{}\" is not in the names or the plain text of these files.",
                    self.needle
                ),
                count => format!(
                    "\"{}\" is in {count} {}, in {} {}.",
                    self.needle,
                    if count == 1 { "place" } else { "places" },
                    files.len(),
                    if files.len() == 1 { "file" } else { "files" },
                ),
            },
        );
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("found")
            .max_height(200.0)
            .show_rows(ui, 20.0, found.len(), |ui, rows| {
                for place in &found[rows] {
                    let text = match place.line {
                        0 => place.path.clone(),
                        line => format!("{}, line {line}: {}", place.path, place.text),
                    };
                    let link = egui::Link::new(text);
                    let shown = ui.scope(|ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        ui.add(link).clicked()
                    });
                    if shown.inner {
                        open = Some(place.path.clone());
                    }
                }
            });
        open
    }
}

enum Message {
    Head(Head),
    Picture(Vec<u8>),
}

/// Plays a video without sound.
pub struct Player {
    program: PathBuf,
    video: PathBuf,
    job: Option<Job>,
    messages: Receiver<Message>,
    head: Option<Head>,
    /// Where this started, in seconds.
    from: f64,
    /// The pictures since then.
    count: u64,
    /// When the first of them was on the screen.
    clock: Instant,
    playing: bool,
    ended: bool,
    texture: Option<egui::TextureHandle>,
    problem: Option<String>,
    /// Where the handle of the slider is while somebody drags it.
    dragged: Option<f64>,
}

impl Player {
    pub fn new(program: &Path, video: &Path, ctx: &egui::Context) -> Self {
        let mut player = Self {
            program: program.to_owned(),
            video: video.to_owned(),
            job: None,
            messages: channel().1,
            head: None,
            from: 0.0,
            count: 0,
            clock: Instant::now(),
            playing: true,
            ended: false,
            texture: None,
            problem: None,
            dragged: None,
        };
        player.start(0.0, ctx);
        player
    }

    fn start(&mut self, from: f64, ctx: &egui::Context) {
        (self.from, self.count, self.ended) = (from, 0, false);
        let mut arguments: Vec<OsString> = vec!["play".into(), "--no-download".into()];
        arguments.push(format!("--from={from:.3}").into());
        arguments.push(format!("--wide={}", room(ctx).x as usize).into());
        arguments.extend(["--".into(), self.video.clone().into()]);
        // A new channel, so that nothing of the old place is shown.
        let (sender, receiver) = sync_channel(8);
        self.messages = receiver;
        self.job = None;
        match Job::start_reading(&self.program, &arguments, None, ctx) {
            Ok((job, out)) => {
                self.job = Some(job);
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let mut out = BufReader::new(out);
                    let mut line = String::new();
                    let read = Read::by_ref(&mut out).take(200).read_line(&mut line);
                    let Some(head) = read.ok().and_then(|_| Head::read(&line)) else {
                        return;
                    };
                    let mut next = Message::Head(head);
                    while sender.send(next).is_ok() {
                        ctx.request_repaint();
                        let mut picture = vec![0; head.size()];
                        if out.read_exact(&mut picture).is_err() {
                            break;
                        }
                        next = Message::Picture(picture);
                    }
                });
            }
            Err(error) => self.problem = Some(error.to_string()),
        }
    }

    fn place(&self) -> f64 {
        let fps = self.head.map_or(30.0, |head| head.fps);
        self.from + self.count as f64 / fps
    }

    /// Takes the pictures that should have been on the screen by now.
    fn advance(&mut self, ctx: &egui::Context) {
        let mut picture = None;
        loop {
            let fps = self.head.map_or(30.0, |head| head.fps);
            let due = self.playing && self.clock.elapsed().as_secs_f64() * fps >= self.count as f64;
            // Also shows where a paused video is after a jump.
            if self.count > 0 && !due {
                break;
            }
            match self.messages.try_recv() {
                Ok(Message::Head(head)) => self.head = Some(head),
                Ok(Message::Picture(pixels)) => {
                    if self.count == 0 {
                        self.clock = Instant::now();
                    }
                    self.count += 1;
                    picture = Some(pixels);
                }
                Err(TryRecvError::Empty) => {
                    // The computer is not fast enough, or the job just began.
                    let shown = Duration::from_secs_f64(self.count as f64 / fps);
                    let now = Instant::now();
                    self.clock = now.checked_sub(shown).unwrap_or(now);
                    break;
                }
                Err(TryRecvError::Disconnected) => {
                    self.ended = true;
                    self.playing = false;
                    break;
                }
            }
        }
        if let (Some(pixels), Some(head)) = (picture, self.head) {
            let image = egui::ColorImage::from_rgb([head.width, head.height], &pixels);
            match &mut self.texture {
                Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                None => {
                    let options = egui::TextureOptions::LINEAR;
                    self.texture = Some(ctx.load_texture("player", image, options));
                }
            }
        }
        if let Some(outcome) = self.job.as_mut().and_then(Job::poll) {
            self.job = None;
            if let (Outcome::Failed { message, .. }, 0) = (outcome, self.count) {
                self.problem = Some(message);
            }
        }
        if self.playing {
            let fps = self.head.map_or(30.0, |head| head.fps);
            ctx.request_repaint_after(Duration::from_secs_f64(0.5 / fps));
        }
    }

    /// Continues or stops for a while.
    fn play(&mut self, playing: bool, ctx: &egui::Context) {
        if playing && self.ended {
            self.start(0.0, ctx);
        }
        self.playing = playing;
        let fps = self.head.map_or(30.0, |head| head.fps);
        let shown = Duration::from_secs_f64(self.count as f64 / fps);
        let now = Instant::now();
        self.clock = now.checked_sub(shown).unwrap_or(now);
    }

    /// Shows the player over the window; false when it can go.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        self.advance(ctx);
        let room = room(ctx);
        let mut close = false;
        let response = egui::Modal::new(Id::unique("player")).show(ctx, |ui| {
            ui.set_width(room.x);
            let name = super::name_of(&self.video);
            ui.add(egui::Label::new(egui::RichText::new(name).strong()).truncate());
            if let Some(problem) = &self.problem {
                ui.label(danger(problem));
            } else if let Some(texture) = &self.texture {
                let image = ui.vertical_centered(|ui| {
                    ui.add(fitted(texture, room).sense(egui::Sense::click()))
                });
                if image.inner.clicked() {
                    self.play(!self.playing, ctx);
                }
            } else {
                ui.spinner();
            }
            let seconds = self.head.map_or(0.0, |head| head.seconds);
            if seconds > 0.0 {
                let mut place = self.dragged.unwrap_or(self.place()).min(seconds);
                ui.spacing_mut().slider_width = room.x - 10.0;
                let slider = egui::Slider::new(&mut place, 0.0..=seconds).show_value(false);
                let slider = ui.add(slider);
                if slider.dragged() {
                    self.dragged = Some(place);
                } else if self.dragged.take().is_some() || slider.changed() {
                    self.start(place, ctx);
                }
            }
            ui.horizontal(|ui| {
                let text = if self.playing { "Pause" } else { "Play" };
                if ui.button(text).clicked() {
                    self.play(!self.playing, ctx);
                }
                let place = self.dragged.unwrap_or(self.place());
                let mut text = human_duration(place as u64);
                if seconds > 0.0 {
                    text = format!("{text} of {}", human_duration(seconds as u64));
                }
                hint(ui, &format!("{text}, without sound"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.add(primary(ui, "Close")).clicked();
                    if ui.button("Open in your own player").clicked() {
                        self.playing = false;
                        open_with_system(&self.video);
                    }
                });
            });
        });
        !(close || response.should_close())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_pictures_come_along() {
        let files = [
            ("a.JPG", 5),
            ("b.txt", 5),
            ("c.png", 6),
            ("d.png", AHEAD_SIZE),
            ("e.png", 1),
        ]
        .map(|(path, size)| (path.to_owned(), size));
        assert_eq!(batch(&files, 0), ["a.JPG", "c.png"]);
        assert_eq!(batch(&files, 1), ["b.txt", "c.png"]);
        assert_eq!(batch(&files, 3), ["d.png"]);
        assert_eq!(batch(&files, 4), ["e.png"]);

        // The rest does not stay in the memory.
        let files: Vec<_> = (0..200).map(|n| (format!("{n}.png"), 1)).collect();
        let kept = files.iter().filter(|(path, _)| stays(path, &files, 100));
        let kept: Vec<_> = kept.map(|(path, _)| path.as_str()).collect();
        assert_eq!(kept.len(), BEHIND + AHEAD);
        assert_eq!((kept[0], kept[kept.len() - 1]), ("92.png", "123.png"));
    }

    /// Runs the window until something is true.
    #[cfg(unix)]
    fn wait(mut step: impl FnMut(&egui::Context) -> bool) {
        let ctx = egui::Context::default();
        for _ in 0..500 {
            let mut done = false;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| done = step(ui.ctx()));
            output.textures_delta.clear();
            if done {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("it takes too long");
    }

    /// A program that writes these bytes, whatever it is asked.
    #[cfg(unix)]
    fn program(folder: &Path, output: &[u8], report: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(folder.join("output"), output).unwrap();
        let script = format!(
            "#!/bin/sh\nread password\ncat '{}'\nprintf '{report}' >&2\n",
            folder.join("output").display()
        );
        let path = folder.join("program");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn a_video_plays_to_the_end_and_starts_again() {
        let temp = tempfile::tempdir().unwrap();
        let mut output = b"4 2 30 0.2\n".to_vec();
        output.extend_from_slice(&[128; 4 * 2 * 3 * 6]);
        let program = program(temp.path(), &output, "@done\\tx\\n");
        let mut player = Player::new(&program, Path::new("x.mp4"), &egui::Context::default());
        wait(|ctx| player.show(ctx) && player.ended);
        assert_eq!((player.count, player.playing), (6, false));
        assert!(player.texture.is_some() && player.problem.is_none());
        player.play(true, &egui::Context::default());
        assert!(player.playing && player.count == 0);
        wait(|ctx| player.show(ctx) && player.ended);
        assert_eq!(player.count, 6);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_is_shown_and_text_is_found() {
        let temp = tempfile::tempdir().unwrap();
        let mut view = look::View::default();
        use look::Eye;
        for (path, data) in [("a.txt", "hello"), ("b.png", "no picture")] {
            view.start(path, 10).unwrap();
            view.data(data.as_bytes()).unwrap();
        }
        let tools = crate::video::Tools {
            ffmpeg: "ffmpeg".into(),
            ffprobe: None,
            threads: 0,
            gpu: crate::video::Gpu::Off,
        };
        let mut output = Vec::new();
        look::send(&tools, &view, &mut output).unwrap();
        let report = "@found\\ta.txt\\t3\\tsome words\\n@done\\tx\\n";
        let program = program(temp.path(), &output, report);
        let reading = Reading {
            program: &program,
            video: Path::new("x.mp4"),
            password: Default::default(),
        };
        let files = ["a.txt", "b.png"].map(|path| (path.to_owned(), 10));
        let mut viewer = Viewer::default();
        viewer.open(0);
        wait(|ctx| {
            viewer.show(&reading, &files, ctx);
            viewer.pages.len() == 2
        });
        assert!(matches!(&viewer.pages["a.txt"], Page::Text(text, false) if text == "hello"));

        // Nothing goes on after somebody closed it.
        let mut viewer = Viewer::default();
        viewer.open(0);
        let ctx = egui::Context::default();
        let mut frame = |events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| viewer.show(&reading, &files, ui.ctx()));
            output.textures_delta.clear();
            (viewer.open, viewer.job.is_some())
        };
        assert_eq!(frame(Vec::new()), (Some(0), true));
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        assert_eq!(frame(vec![escape]), (None, false));

        let mut finder = Finder::default();
        finder.start(&reading, "words", &egui::Context::default());
        wait(|ctx| {
            finder.poll(ctx);
            finder.job.is_none()
        });
        let found = finder.found.unwrap();
        assert_eq!((found.len(), found[0].line), (1, 3));
    }
}
