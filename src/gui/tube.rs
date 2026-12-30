//! The parts of the window about YouTube.

use super::job::{Job, Outcome};
use super::{App, DANGER, Field, SUCCESS, Task, card, hint, name_of, primary};
use crate::parts::Split;
use crate::youtube::{self, Privacy, account};
use eframe::egui::{self, RichText};
use std::path::{Path, PathBuf};

/// What the window knows about YouTube.
#[derive(Default)]
pub struct Tube {
    pub connected: bool,
    /// The file from Google, for a program that has none inside.
    pub client: Option<PathBuf>,
    /// The videos that were uploaded, and their links.
    pub links: Vec<(PathBuf, String)>,
}

/// Where restored files go when nobody chose a folder.
fn usual_folder() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let home = PathBuf::from(home);
    let downloads = home.join("Downloads");
    [downloads, home].into_iter().find(|folder| folder.is_dir())
}

/// The links that somebody typed or pasted.
pub fn links(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
}

impl App {
    /// Looks again whether there is an account.
    pub fn look_for_account(&mut self) {
        self.tube.connected = account::is_connected();
    }

    /// Remembers what a worker did on YouTube, however it ended.
    pub fn heard(&mut self, job: &mut Job, outcome: &Outcome) {
        self.tube.links.extend(job.take_links());
        if let Outcome::Failed { message, .. } = outcome
            && message.contains(account::NOT_CONNECTED)
        {
            // The account is there, but does not work any more.
            self.tube.connected = false;
        }
    }

    /// Choosing to upload the video.
    pub fn upload_card(&mut self, ui: &mut egui::Ui) -> (Option<Field>, Option<Task>) {
        let (mut open, mut task) = (None, None);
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
            } else if account::is_registered() || tube.client.is_some() {
                hint(
                    ui,
                    "You log in once, in your own browser. file2video only gets permission to upload videos.",
                );
                if ui.add(primary(ui, "Connect YouTube")).clicked() {
                    task = Some(Task::Connect);
                }
            } else {
                hint(
                    ui,
                    "This version of file2video is not registered with Google. With the file of your own client from the Google Cloud Console it still works; the README tells how.",
                );
                if ui.button("Choose the file from Google...").clicked() {
                    open = Some(Field::Client);
                }
            }
        });
        (open, task)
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

/// The command for one of the things that have nothing to do with a video.
pub fn arguments(task: Task, client: Option<&Path>) -> Option<Vec<std::ffi::OsString>> {
    let action = match task {
        Task::Connect => "connect",
        Task::Disconnect => "disconnect",
        _ => return None,
    };
    let mut arguments = vec!["youtube".into(), action.into()];
    if let Some(client) = client.filter(|_| task == Task::Connect) {
        arguments.extend(["--client".into(), client.into()]);
    }
    Some(arguments)
}
