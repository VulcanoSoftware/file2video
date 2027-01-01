//! Makes several videos of the queue at the same time.
//!
//! Measured in the window on 4 processor threads: small files are ready about
//! twice as fast, stealth videos 1.1 to 1.3 times. Large files with a compact video
//! only wait for the disk, and a hard disk becomes slower from two jobs, so
//! those go one by one.

use super::job::{Job, Outcome, Stage};
use super::{App, Create, Finished, Style, Task, accent, card, explain, hint, name_of};
use super::{numbers, stage_text};
use crate::worker::Phase;
use crate::{download, same_file, space};
use eframe::egui::{self, Align, Layout};
use std::path::{Path, PathBuf};
use std::time::Duration;
use zeroize::Zeroizing;

/// More makes the window hard to follow.
const MOST: usize = 4;
/// Larger files wait for the disk instead of the processor.
const LARGE: u64 = 32_000_000;
/// What a stealth video of 1920x1080 needs, with some room (460 MB measured).
const MEMORY: u64 = 700_000_000;

/// A video that is made next to the one that the window shows.
pub struct Side {
    pub create: Create,
    pub job: Job,
}

/// What the computer has.
#[derive(Clone, Copy)]
pub struct Computer {
    pub threads: usize,
    /// Free memory, if the system tells.
    pub memory: Option<u64>,
}

impl Computer {
    pub fn this() -> Self {
        Self {
            threads: std::thread::available_parallelism().map_or(1, usize::from),
            memory: space::memory(),
        }
    }

    /// How many more videos like this can be made next to `running` others.
    fn has_room(self, create: &Create, size: u64, pixels: usize, running: usize) -> bool {
        // Drawing over a video uses about two threads.
        let (threads, need) = match create.style {
            Style::Compact => (1, 50_000_000 + size),
            Style::Stealth => (2, MEMORY * pixels as u64 / (1920 * 1080)),
        };
        let small = create.style == Style::Stealth || size <= LARGE;
        let memory = self.memory.is_none_or(|free| free / 2 >= need);
        small && memory && running < (self.threads / threads).min(MOST)
    }
}

impl Create {
    /// The same choices for another file.
    fn with(&self, input: PathBuf) -> Create {
        let mut other = Create {
            input: Some(input),
            waiting: Vec::new(),
            together: false,
            background: self.background.clone(),
            password: Zeroizing::clone(&self.password),
            judged: None,
            split: None,
            output: None,
            unfinished: None,
            lost: None,
            partial: false,
            ..*self
        };
        other.name_output();
        other
    }

    /// Takes another name when one of these videos has it.
    pub fn avoid(&mut self, taken: &[PathBuf]) {
        let Some(output) = self.output.clone() else {
            return;
        };
        let stem = output.file_stem().unwrap_or_default().to_string_lossy();
        let mut free = output.clone();
        let mut number = 2;
        while taken.iter().any(|other| same_file(other, &free)) || number > 2 && free.exists() {
            free = output.with_file_name(format!("{stem} ({number}).mp4"));
            number += 1;
        }
        if free != output {
            self.output = Some(free);
            self.partial = false;
        }
    }
}

impl App {
    /// The videos that are being made next to the main one.
    pub fn taken(&self) -> Vec<PathBuf> {
        let sides = self.sides.iter();
        sides
            .filter_map(|side| side.create.output.clone())
            .collect()
    }

    /// Remembers how the job for a file ended.
    fn settled(&mut self, side: &Side, problem: Option<String>) {
        let input = side.create.input.as_deref();
        self.finished.push(Finished {
            name: input.map(name_of).unwrap_or_default(),
            sources: side.create.inputs().cloned().collect(),
            problem,
        });
    }

    /// Follows the other jobs, and starts more when there is room.
    pub fn follow_sides(&mut self, ctx: &egui::Context) {
        for mut job in std::mem::take(&mut self.leaving) {
            // Also wakes up to stop a worker that ignores a cancellation.
            ctx.request_repaint_after(Duration::from_millis(500));
            match job.poll() {
                Some(outcome) => self.heard(&mut job, &outcome),
                None => self.leaving.push(job),
            }
        }
        let mut index = 0;
        while index < self.sides.len() {
            let Some(outcome) = self.sides[index].job.poll() else {
                index += 1;
                continue;
            };
            let mut side = self.sides.remove(index);
            self.heard(&mut side.job, &outcome);
            self.settled(
                &side,
                match outcome {
                    Outcome::Done { .. } => None,
                    Outcome::Failed { message, .. } => Some(explain(&message).1),
                    Outcome::Cancelled => Some("It was cancelled.".to_owned()),
                },
            );
        }
        // Only the main job can ask something. One that is being cancelled must
        // stay the main one, because its end stops the others too.
        let asks = |job: &Job| job.question().is_some();
        let stays = |job: &Job| asks(job) || matches!(job.stage(), Stage::Cancelling);
        if self.job.as_ref().is_some_and(|job| !stays(job))
            && let Some(index) = self.sides.iter().position(|side| asks(&side.job))
        {
            self.show_side(index);
        }
        while self.start_side(ctx) {}
    }

    /// Makes another job the main one. The old main job goes to its place.
    pub fn show_side(&mut self, index: usize) {
        let mut side = self.sides.remove(index);
        let create = &mut self.create;
        std::mem::swap(&mut create.input, &mut side.create.input);
        std::mem::swap(&mut create.output, &mut side.create.output);
        std::mem::swap(&mut create.partial, &mut side.create.partial);
        create.unfinished = None;
        // The time says nothing when others worked too.
        self.crowded = true;
        if let Some(job) = self.job.replace(side.job) {
            side.job = job;
            self.sides.insert(index, side);
        }
    }

    /// Starts the next file of the queue, if that makes everything faster.
    fn start_side(&mut self, ctx: &egui::Context) -> bool {
        let Some(job) = &self.job else { return false };
        // The first job may still have to download or measure something.
        let ready = !self.finished.is_empty()
            || matches!(job.stage(), Stage::Working { .. } | Stage::Finishing);
        let create = &self.create;
        if !ready
            || self.task != Task::Create
            || create.together
            || create.split.is_some()
            || create.unfinished.is_some()
            || job.is_paused()
            || matches!(job.stage(), Stage::Cancelling | Stage::Installing)
            // One log for one job, and one job for a computer that is in use.
            || self.log
            || self.gentle
            || self.closing
        {
            return false;
        }
        // A file that disappeared gets its message from the main job.
        let Some(next) = create.waiting.first().filter(|path| path.exists()) else {
            return false;
        };
        let mut other = create.with(next.clone());
        let pixels = match self.facts.background(create, ctx) {
            Some((width, height)) => width * height,
            None if create.style == Style::Compact => 0,
            None => return false,
        };
        let running = self.sides.len() + 1;
        let sizes = [create, &other].map(|create| self.facts.size(create, ctx));
        // A large file next to a small one also reads and writes all the time.
        let Some(size) = sizes[0].zip(sizes[1]).map(|(a, b)| a.max(b)) else {
            return false;
        };
        if !self.computer.has_room(create, size, pixels, running) {
            return false;
        }
        // An earlier job that stopped can only continue as the main one.
        if other.unfinished.is_some() || other.partial {
            return false;
        }
        let mut taken = self.taken();
        taken.extend(create.output.clone());
        other.avoid(&taken);
        let calibration = download::cache_dir().join(crate::calibrate::FILE_NAME);
        let Some(arguments) = other.arguments(&calibration) else {
            return false;
        };
        let Ok(job) = Job::start(&self.program, &arguments, Some(&other.password), ctx) else {
            return false;
        };
        self.crowded = true;
        self.create.waiting.remove(0);
        self.sides.push(Side { create: other, job });
        self.computer.memory = space::memory();
        true
    }

    /// Stops the other jobs; their files wait again.
    pub fn stop_sides(&mut self) {
        let mut files = Vec::new();
        for mut side in std::mem::take(&mut self.sides) {
            // It can be ready since the last time that somebody looked.
            let outcome = side.job.poll();
            let ended = outcome.is_some();
            self.heard(
                &mut side.job,
                outcome.as_ref().unwrap_or(&Outcome::Cancelled),
            );
            if !ended {
                side.job.cancel();
            }
            let problem = match outcome {
                Some(Outcome::Done { .. }) => None,
                Some(Outcome::Failed { message, .. }) => Some(explain(&message).1),
                _ if side.job.is_ready() => None,
                _ => {
                    files.extend(side.create.input.take());
                    self.leaving.push(side.job);
                    continue;
                }
            };
            self.settled(&side, problem);
            if !ended {
                self.leaving.push(side.job);
            }
        }
        self.create.waiting.splice(0..0, files);
    }

    pub fn show_sides(&self, ui: &mut egui::Ui) {
        let on_site = super::uploading(self.uploads_to().names());
        if self.sides.is_empty() {
            return;
        }
        card(ui, "At the same time", |ui| {
            for side in &self.sides {
                let name = side.create.input.as_deref().unwrap_or(Path::new(""));
                let (fraction, text) = stage_text(&side.job);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(
                        egui::ProgressBar::new(fraction.unwrap_or(0.0))
                            .fill(accent(ui))
                            .desired_width(180.0)
                            .desired_height(10.0),
                    );
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(name_of(name)).truncate());
                    });
                });
                let doing = match side.job.phase() {
                    Phase::Make => "",
                    Phase::Check => "Reading it back  -  ",
                    Phase::Upload => &format!("{on_site}  -  "),
                };
                hint(ui, &format!("{doing}{text}"));
                ui.push_id(name, |ui| {
                    ui.collapsing("All numbers", |ui| {
                        let (work, over) = match side.job.phase() {
                            Phase::Make => (side.job.main(), false),
                            Phase::Check => (side.job.check(), false),
                            Phase::Upload => (side.job.main(), true),
                        };
                        numbers(ui, work, over);
                        for (site, tube) in side.job.tubes() {
                            ui.strong(super::uploading(site.name()));
                            numbers(ui, &tube.work, false);
                        }
                    });
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computer_gets_as_much_as_it_can_do() {
        let mut create = App::new("file2video".into(), None).create;
        let room = |create: &Create, threads, memory, size| {
            let computer = Computer { threads, memory };
            (1..9)
                .find(|&count| !computer.has_room(create, size, 1920 * 1080, count))
                .unwrap()
        };
        let plenty = Some(64_000_000_000);
        create.style = Style::Compact;
        assert_eq!(room(&create, 4, plenty, 1000), 4);
        assert_eq!(room(&create, 32, None, 1000), MOST);
        assert_eq!(room(&create, 1, plenty, 1000), 1);
        assert_eq!(room(&create, 4, plenty, 1_000_000_000), 1);
        create.style = Style::Stealth;
        assert_eq!(room(&create, 4, plenty, 1_000_000_000), 2);
        assert_eq!(room(&create, 16, plenty, 1000), MOST);
        assert_eq!(room(&create, 2, plenty, 1000), 1);
        assert_eq!(room(&create, 16, Some(1_000_000_000), 1000), 1);
    }

    #[test]
    fn two_videos_never_get_the_same_name() {
        let temp = tempfile::tempdir().unwrap();
        let path = |name: &str| temp.path().join(name);
        std::fs::write(path("a (2).mp4"), "").unwrap();
        let mut create = App::new("file2video".into(), None).create;
        create.output = Some(path("a.mp4"));
        create.avoid(&[path("b.mp4")]);
        assert_eq!(create.output, Some(path("a.mp4")));
        create.avoid(&[path("a.mp4")]);
        assert_eq!(create.output, Some(path("a (3).mp4")));
    }
}
