//! The parts of the window about YouTube.

use super::job::{Job, Outcome};
use super::{App, DANGER, Field, SUCCESS, Task, card, hint, name_of, primary};
use crate::parts::Split;
use crate::youtube::setup::{self, STEPS};
use crate::youtube::{self, Privacy, account};
use eframe::egui::{self, Align, Layout, RichText};
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// What the window knows about YouTube.
#[derive(Default)]
pub struct Tube {
    pub connected: bool,
    /// Whether the registration at Google of an earlier time is known.
    pub registered: bool,
    /// The step of the registration that is shown.
    pub setup: Option<usize>,
    /// Whether the help with the phone number is open.
    confirming: bool,
    /// The file from Google that comes out of that, when somebody chose it.
    pub client: Option<PathBuf>,
    /// The one that is in the folder with downloads.
    found: Option<PathBuf>,
    /// What to do next, instead of showing the result.
    pub next: Option<Task>,
    /// When the window last looked for that file.
    looked: Option<Instant>,
    /// Videos that are ready, but could not be uploaded.
    left: Vec<PathBuf>,
    /// The videos to upload now, and for whom.
    sending: (Vec<PathBuf>, Privacy),
    /// The videos that were uploaded, and their links.
    pub links: Vec<(PathBuf, String)>,
}

impl Tube {
    /// The videos that are not on YouTube yet, but should be.
    pub fn left(&self) -> Vec<PathBuf> {
        let there = |path: &PathBuf| self.links.iter().any(|(done, _)| done == path);
        let left = self.left.iter().filter(|path| !there(path));
        left.cloned().collect()
    }

    /// What has to happen before the first upload: the name of a button, and
    /// what it does. Without a task, that is showing the steps at Google.
    pub fn first(&self) -> Option<(&'static str, Option<Task>)> {
        if self.connected {
            None
        } else if self.registered {
            Some(("Connect YouTube", Some(Task::Connect)))
        } else {
            Some(("Set up YouTube", None))
        }
    }

    /// The file with the registration.
    fn file(&self) -> Option<&PathBuf> {
        self.client.as_ref().or(self.found.as_ref())
    }

    /// Shows the steps at Google.
    pub fn set_up(&mut self) {
        self.setup = Some(0);
    }

    /// Chooses what `Task::Upload` sends.
    pub fn send(&mut self, videos: Vec<PathBuf>, privacy: Option<Privacy>) {
        self.sending = (videos, privacy.unwrap_or_default());
    }

    /// The result was seen.
    pub fn forget(&mut self) {
        self.links.clear();
        self.left.clear();
    }

    /// The command for the things that only have to do with YouTube.
    pub fn arguments(&self, task: Task) -> Option<Vec<OsString>> {
        let action = match task {
            Task::Connect => "connect",
            Task::Disconnect => "disconnect",
            Task::Upload => {
                let (videos, privacy) = &self.sending;
                let mut arguments = vec!["upload".into()];
                arguments.push(format!("--privacy={privacy}").into());
                arguments.extend(videos.iter().map(|path| path.clone().into()));
                return Some(arguments);
            }
            _ => return None,
        };
        let mut arguments = vec!["youtube".into(), action.into()];
        // Without the steps, the one of the last time is used.
        if let Some(client) = self
            .file()
            .filter(|_| task == Task::Connect && self.setup.is_some())
        {
            arguments.extend(["--client".into(), client.into()]);
        }
        Some(arguments)
    }
}

/// Where restored files go when nobody chose a folder.
fn usual_folder() -> Option<PathBuf> {
    let home = || std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    setup::downloads().or_else(|| home().map(PathBuf::from).filter(|folder| folder.is_dir()))
}

/// A page that solves a problem with YouTube, and what is there.
pub fn cure(message: &str) -> Option<(&'static str, String)> {
    if message.contains(youtube::NO_CHANNEL) {
        return Some(("Make a channel", setup::CHANNEL.to_owned()));
    }
    let off = message.contains(youtube::API_OFF);
    let page = || setup::page_of(setup::API, account::project(None).as_deref());
    off.then(|| ("Turn on YouTube at Google", page()))
}

/// Whether other videos cannot be uploaded either, before the user does
/// something.
pub fn is_stuck(message: &str) -> bool {
    cure(message).is_some() || message.contains(account::NOT_CONNECTED)
}

/// The links that somebody typed or pasted.
pub fn links(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
}

impl App {
    /// Looks again whether there is an account.
    pub fn look_for_account(&mut self) {
        self.tube.connected = account::is_connected();
        self.tube.registered = account::has_client();
    }

    /// Handles the end of connecting or disconnecting.
    pub fn account_changed(&mut self, outcome: &Outcome) {
        let earlier = self.tube.connected;
        self.look_for_account();
        match (self.task, outcome) {
            (Task::Disconnect, _) if !self.tube.connected => {
                self.forget_phone();
            }
            (Task::Disconnect, _) => {}
            (_, Outcome::Done { .. }) => self.tube.connected = true,
            // The login worked, but something else is still missing.
            (_, Outcome::Failed { message, .. }) if cure(message).is_some() => {
                self.tube.connected = true;
            }
            // An account that stopped working is still there, but does not
            // work again.
            _ => self.tube.connected = earlier,
        }
        let tube = &mut self.tube;
        if tube.connected {
            tube.setup = None;
        }
        if tube.setup.is_none() {
            (tube.client, tube.found) = (None, None);
        }
        // Another one may work.
        tube.client = tube.client.take().filter(|path| account::is_client(path));
    }

    /// The next account can be another one, with another phone number.
    fn forget_phone(&mut self) {
        self.settings.phone = false;
        self.remember();
    }

    /// Remembers what a worker did on YouTube, however it ended.
    pub fn heard(&mut self, job: &mut Job, outcome: &Outcome) {
        self.tube.links.extend(job.take_links());
        let Outcome::Failed { message, paths, .. } = outcome else {
            return;
        };
        let lost = message.contains(account::NOT_CONNECTED);
        if lost {
            // The account is there, but does not work any more.
            self.tube.connected = false;
            self.forget_phone();
        }
        // Without an account, chosen videos do not even start.
        if message.contains(youtube::NOT_THERE) || lost && self.task == Task::Upload {
            let videos = match self.task {
                Task::Upload => &self.tube.sending.0,
                _ => paths,
            };
            let new = videos.iter().filter(|path| !self.tube.left.contains(path));
            let new: Vec<PathBuf> = new.cloned().collect();
            self.tube.left.extend(new);
        }
    }

    /// Choosing to upload the video.
    pub fn upload_card(&mut self, ui: &mut egui::Ui) -> (Option<Field>, Option<Task>) {
        let (mut open, mut setup, mut task) = (None, false, None);
        let (create, tube) = (&mut self.create, &self.tube);
        card(ui, "YouTube", |ui| {
            let mut wanted = create.upload.is_some();
            ui.checkbox(&mut wanted, "Upload it to YouTube while it is being made");
            if wanted != create.upload.is_some() {
                create.upload = wanted.then(Privacy::default);
                if wanted {
                    // YouTube destroys all others, and refuses long ones.
                    create.online = true;
                    if create.split.is_none() {
                        create.split = Some(Split::YouTube);
                        create.find_output();
                    }
                }
            }
            let Some(privacy) = &mut create.upload else {
                hint(
                    ui,
                    "You get a link, and with that link you can restore your file later.",
                );
                return;
            };
            ui.horizontal(|ui| {
                ui.label("Who can see it");
                let text = |privacy| match privacy {
                    Privacy::Unlisted => "Only people with the link",
                    Privacy::Private => "Only you (cannot be restored from the link)",
                    Privacy::Public => "Everybody",
                };
                egui::ComboBox::from_id_salt("privacy")
                    .width(290.0)
                    .selected_text(text(*privacy))
                    .show_ui(ui, |ui| {
                        for option in [Privacy::Unlisted, Privacy::Private, Privacy::Public] {
                            ui.selectable_value(privacy, option, text(option));
                        }
                    });
            });
            if tube.connected {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Connected to your YouTube account.").color(SUCCESS));
                    if ui.button("Disconnect").clicked() {
                        task = Some(Task::Disconnect);
                    }
                });
                if ui.button("Upload a video that is ready...").clicked() {
                    open = Some(Field::Upload);
                }
            } else if tube.registered {
                hint(
                    ui,
                    "You log in at Google, in your own browser. file2video only gets permission to upload videos.",
                );
                ui.horizontal(|ui| {
                    if ui.add(primary(ui, "Connect YouTube")).clicked() {
                        task = Some(Task::Connect);
                    }
                    setup |= ui.button("Show the steps at Google again").clicked();
                });
            } else {
                hint(
                    ui,
                    "Before the first time, YouTube has to know you. That is free and takes a few minutes. file2video shows you every step.",
                );
                setup = ui.add(primary(ui, "Set up YouTube")).clicked();
            }
        });
        if setup {
            self.tube.set_up();
            self.notice = None;
        }
        (open, task)
    }

    /// Asks to confirm the phone number, until the user did that. Google does
    /// not tell file2video whether it is, with only the permission to upload.
    pub fn phone_card(&mut self, ui: &mut egui::Ui) {
        if self.settings.phone || !self.tube.connected {
            return;
        }
        card(ui, "Is your phone number confirmed at YouTube?", |ui| {
            ui.label(setup::WHY_PHONE);
            ui.horizontal(|ui| {
                if ui.add(primary(ui, "Help me confirm it")).clicked() {
                    self.tube.confirming = true;
                }
                if ui.button("It is confirmed").clicked() {
                    self.settings.phone = true;
                    self.remember();
                }
            });
            if self.tube.confirming {
                self.step(ui, setup::CONFIRM);
            }
        });
    }

    /// What to do in a step, and its page.
    fn step(&self, ui: &mut egui::Ui, number: usize) {
        let step = &STEPS[number];
        for (index, line) in step.lines.iter().enumerate() {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(format!("{}.", index + 1)).strong());
                ui.add(egui::Label::new(*line).wrap());
            });
        }
        let Some(page) = step.page else { return };
        // Reads the file only after a click.
        let page = || {
            let file = self.tube.file().map(PathBuf::as_path);
            setup::page_of(page, account::project(file).as_deref())
        };
        ui.horizontal(|ui| {
            if ui.add(primary(ui, "Open the page")).clicked() {
                youtube::show_page(&page());
            }
            if ui.button("Copy the link to it").clicked() {
                ui.ctx().copy_text(page());
            }
        });
        if number >= setup::REGISTER {
            hint(
                ui,
                "Google can show this page in your own language. The buttons are in the same places.",
            );
        }
    }

    /// One step of the registration at Google.
    pub fn setup_page(&mut self, ui: &mut egui::Ui) -> (Option<Field>, Option<Task>) {
        let (mut open, mut task) = (None, None);
        let Some(number) = self.tube.setup else {
            return (open, task);
        };
        let step = &STEPS[number];
        let title = format!("Step {} of {}: {}", number + 1, STEPS.len(), step.title);
        if number == 0 {
            card(ui, "Set up YouTube", |ui| {
                ui.label(setup::ABOUT);
            });
        }
        card(ui, &title, |ui| {
            if number == setup::CONFIRM {
                ui.label(setup::WHY_PHONE);
            }
            self.step(ui, number);
            if number == setup::CONFIRM
                && ui
                    .checkbox(&mut self.settings.phone, "My phone number is confirmed")
                    .changed()
            {
                self.remember();
            }
        });
        let last = number + 1 == STEPS.len();
        if number == setup::REGISTER || last {
            card(ui, "The file from Google", |ui| {
                self.look_for_client(ui.ctx());
                let file = self.tube.file();
                match file {
                    Some(file) => {
                        ui.label(RichText::new(format!("Found: {}", name_of(file))).color(SUCCESS));
                    }
                    None => hint(
                        ui,
                        "It appears here by itself when it is in your Downloads folder. You can also drop it on this window.",
                    ),
                }
                ui.horizontal(|ui| {
                    if last && file.is_some() && ui.add(primary(ui, "Connect YouTube")).clicked() {
                        task = Some(Task::Connect);
                    }
                    if ui.button("Choose the file...").clicked() {
                        open = Some(Field::Client);
                    }
                });
            });
        }
        (open, task)
    }

    /// Looks now and then whether the browser has the file.
    fn look_for_client(&mut self, ctx: &egui::Context) {
        const PAUSE: Duration = Duration::from_secs(1);
        ctx.request_repaint_after(PAUSE);
        let tube = &mut self.tube;
        if tube.looked.is_some_and(|time| time.elapsed() < PAUSE) {
            return;
        }
        tube.looked = Some(Instant::now());
        tube.found = setup::downloads().and_then(|folder| setup::find(&folder));
    }

    /// The buttons below a step.
    pub fn setup_buttons(&mut self, ui: &mut egui::Ui) {
        let Some(number) = self.tube.setup else {
            return;
        };
        if let Some(notice) = &self.notice {
            ui.label(RichText::new(notice).color(DANGER));
        }
        ui.horizontal(|ui| {
            if ui.button("Stop").clicked() {
                self.tube.setup = None;
                self.tube.client = None;
                self.notice = None;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if number + 1 < STEPS.len() && ui.add(primary(ui, "Next")).clicked() {
                    self.tube.setup = Some(number + 1);
                }
                if number > 0 && ui.button("Previous").clicked() {
                    self.tube.setup = Some(number - 1);
                }
            });
        });
    }

    /// Offers to send videos that are ready.
    pub fn left_card(&mut self, ui: &mut egui::Ui) {
        let videos = self.tube.left();
        if videos.is_empty() {
            return;
        }
        card(ui, "Not on YouTube yet", |ui| {
            for path in &videos {
                ui.strong(name_of(path));
            }
            if self.tube.connected {
                if ui.add(primary(ui, "Upload to YouTube")).clicked() {
                    self.tube.send(videos, self.create.upload);
                    self.tube.next = Some(Task::Upload);
                }
                hint(ui, "The video does not have to be made again.");
            } else if ui.add(primary(ui, "Connect YouTube")).clicked() {
                self.tube.next = Some(Task::Connect);
            }
        });
    }

    /// A place for links to videos on YouTube.
    pub fn links_card(&mut self, ui: &mut egui::Ui) {
        let restore = &mut self.restore;
        card(ui, "Or from YouTube", |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut restore.links)
                    .desired_rows(1)
                    .desired_width(f32::INFINITY)
                    .hint_text("Paste the link here, or the links of all parts"),
            );
            for link in links(&restore.links) {
                if let Err(problem) = youtube::video_id(link) {
                    ui.label(RichText::new(problem.to_string()).color(DANGER));
                }
            }
            hint(
                ui,
                "YouTube needs some time for a new video. Wait until its full quality can be chosen there. The first time, file2video downloads yt-dlp and Deno to get videos from YouTube (about 80 MB).",
            );
        });
        if restore.folder.is_none() && links(&restore.links).next().is_some() {
            restore.folder = usual_folder();
        }
    }

    /// Shows the links of what was uploaded.
    pub fn uploaded_card(&self, ui: &mut egui::Ui) {
        if self.tube.links.is_empty() {
            return;
        }
        card(ui, "On YouTube", |ui| {
            for (path, link) in &self.tube.links {
                ui.strong(name_of(path));
                ui.horizontal(|ui| {
                    ui.label(link);
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(link.clone());
                    }
                    if ui.button("Open").clicked() {
                        youtube::show_page(link);
                    }
                });
            }
            if self.tube.links.len() > 1 && ui.button("Copy all links").clicked() {
                let links = self.tube.links.iter().map(|(_, link)| link.as_str());
                ui.ctx().copy_text(links.collect::<Vec<_>>().join("\n"));
            }
            hint(
                ui,
                "Restore your file from the link once before you delete it: YouTube can refuse or remove a video. It first needs some time to process it.",
            );
        });
    }
}
