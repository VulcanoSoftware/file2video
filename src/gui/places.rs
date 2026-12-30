//! The parts of the window about websites other than YouTube.

use super::{App, Create, DANGER, SUCCESS, Task, card, hint, name_of, primary};
use crate::odysee::{self, Visible};
use crate::parts::Split;
use crate::sites::{Browser, Link, Site};
use crate::video::size_text;
use crate::web::show_page;
use clap::ValueEnum;
use eframe::egui::{self, RichText};
use std::path::PathBuf;

impl Create {
    /// Chooses the website that the video is for, with what that needs.
    pub fn choose_site(&mut self, site: Option<Site>) {
        if self.site == site {
            return;
        }
        let earlier = self.site;
        self.site = site;
        self.odysee = (site == Some(Site::Odysee)).then(Visible::default);
        self.online = site.is_some_and(|site| !site.keeps());
        // Sizes that somebody chose stay.
        if self.split.is_none() || self.split == earlier.map(Split::Site) {
            self.split = site.map(Split::Site);
            self.find_output();
        }
    }
}

impl App {
    /// The website that the videos of this job go to by themselves.
    pub fn uploads_to(&self) -> Site {
        match self.task {
            Task::Upload => self.tube.to,
            _ if self.create.odysee.is_some() => Site::Odysee,
            _ => Site::YouTube,
        }
    }

    /// Choosing another website.
    pub fn sites_card(&mut self, ui: &mut egui::Ui) -> Option<Task> {
        if self.create.upload.is_some() {
            return None;
        }
        let mut task = None;
        let (create, tube) = (&mut self.create, &mut self.tube);
        card(ui, "Another website", |ui| {
            let mut chosen = create.site;
            let text = |site: Option<Site>| site.map_or("None", Site::name);
            ui.horizontal(|ui| {
                ui.label("Make a video for");
                egui::ComboBox::from_id_salt("site")
                    .width(180.0)
                    .height(400.0)
                    .selected_text(text(chosen))
                    .show_ui(ui, |ui| {
                        let sites = Site::value_variants().iter().copied();
                        let others = sites.filter(|site| *site != Site::YouTube).map(Some);
                        for option in std::iter::once(None).chain(others) {
                            ui.selectable_value(&mut chosen, option, text(option));
                        }
                    });
            });
            create.choose_site(chosen);
            let Some(site) = chosen else { return };
            hint(ui, site.about().note);
            if site != Site::Odysee {
                hint(
                    ui,
                    "When the video is ready, a button here opens the page where you upload it.",
                );
                return;
            }
            let mut wanted = create.odysee.is_some();
            ui.checkbox(&mut wanted, "Upload it to Odysee when it is ready");
            if wanted != create.odysee.is_some() {
                create.odysee = wanted.then(Visible::default);
            }
            let Some(visible) = &mut create.odysee else {
                return;
            };
            ui.horizontal(|ui| {
                ui.label("Who can see it");
                let text = |visible| match visible {
                    Visible::Unlisted => "Only people with the link",
                    Visible::Public => "Everybody, with the name of the video",
                };
                egui::ComboBox::from_id_salt("visible")
                    .width(290.0)
                    .selected_text(text(*visible))
                    .show_ui(ui, |ui| {
                        for option in [Visible::Unlisted, Visible::Public] {
                            ui.selectable_value(visible, option, text(option));
                        }
                    });
            });
            if tube.odysee {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Connected to your Odysee account.").color(SUCCESS));
                    if ui.button("Disconnect").clicked() {
                        task = Some(Task::DisconnectOdysee);
                    }
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.label("Your email address at Odysee");
                ui.add(egui::TextEdit::singleline(&mut tube.email).desired_width(230.0));
            });
            ui.horizontal(|ui| {
                let ready = tube.email.contains('@');
                if ui
                    .add_enabled(ready, primary(ui, "Connect Odysee"))
                    .clicked()
                {
                    task = Some(Task::ConnectOdysee);
                }
                if ui.button("Make an account").clicked() {
                    show_page(odysee::SIGN_UP);
                }
                if ui.button("Make a channel").clicked() {
                    show_page(odysee::CHANNEL);
                }
            });
            hint(
                ui,
                "Odysee sends you an email with a link. Press that link, and file2video is connected. Your account needs a channel; any name is good.",
            );
        });
        task
    }

    /// What to do with a video for a website that this program cannot upload
    /// to.
    pub fn yourself_card(&self, ui: &mut egui::Ui, videos: &[PathBuf]) {
        let Some(site) = self.create.site.filter(|_| self.create.odysee.is_none()) else {
            return;
        };
        if self.task != Task::Create || videos.is_empty() {
            return;
        }
        let about = site.about();
        card(ui, &format!("Now upload it to {}", about.name), |ui| {
            for video in videos {
                let size = std::fs::metadata(video).map_or(0, |file| file.len());
                if size > about.largest {
                    let text = format!(
                        "{} is larger than {}, which {} does not accept. Go back and spread the file over smaller videos.",
                        name_of(video),
                        size_text(about.largest),
                        about.name
                    );
                    ui.label(RichText::new(text).color(DANGER));
                }
            }
            ui.label(about.note);
            if ui
                .add(primary(ui, &format!("Open {}", about.name)))
                .clicked()
            {
                show_page(about.page);
            }
            hint(
                ui,
                "Later, paste the link to the video under \"Restore a file\" to get your file back. Try that once before you delete the file.",
            );
        });
    }

    /// Choosing a browser with a login, for websites where that helps.
    pub fn login_choice(&mut self, ui: &mut egui::Ui) {
        let helps = super::tube::links(&self.restore.links)
            .any(|link| Link::parse(link).is_ok_and(|link| link.site.knows_visitors()));
        let restore = &mut self.restore;
        if !helps {
            restore.login = None;
            return;
        }
        let text = |browser: Option<Browser>| browser.map_or("Nobody", Browser::name);
        ui.horizontal(|ui| {
            ui.label("Use my login in");
            egui::ComboBox::from_id_salt("login")
                .width(140.0)
                .selected_text(text(restore.login))
                .show_ui(ui, |ui| {
                    let all = Browser::value_variants().iter().copied().map(Some);
                    for option in std::iter::once(None).chain(all) {
                        ui.selectable_value(&mut restore.login, option, text(option));
                    }
                });
        });
        hint(
            ui,
            "Some websites only show a video, or its full quality, to people who are logged in. Then log in there with your browser, and choose that browser here. This works best with Firefox.",
        );
    }

    /// The links in the text that somebody typed, and what is wrong with them.
    pub fn wrong_links(&self) -> Vec<String> {
        let links = super::tube::links(&self.restore.links).map(Link::parse);
        links
            .filter_map(|link| Some(link.err()?.to_string()))
            .collect()
    }
}
