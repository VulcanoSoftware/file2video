//! The parts of the window about websites other than YouTube.

use super::tube::Tube;
use super::{App, Create, DANGER, SUCCESS, Task, card, hint, name_of, primary};
use crate::parts::Split;
use crate::sites::{Browser, Link, Site, Visible};
use crate::video::size_text;
use crate::web::show_page;
use crate::{odysee, rumble, vk};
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
        // Everybody can see what this program puts on Rumble, so somebody has to
        // choose that.
        let sends = site.is_some_and(|site| site.uploads() && site != Site::Rumble);
        self.send = sends.then(Visible::default);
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
            Task::ConnectTo(site) | Task::DisconnectFrom(site) => site,
            _ => self
                .create
                .site
                .filter(|_| self.create.send.is_some())
                .unwrap_or(Site::YouTube),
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
            if chosen != create.site {
                // It belongs to the other website.
                tube.secret = Default::default();
            }
            create.choose_site(chosen);
            let Some(site) = chosen else { return };
            hint(ui, site.about().note);
            let mut wanted = create.send.is_some();
            if site.uploads() {
                let text = format!("Upload it to {} when it is ready", site.name());
                ui.checkbox(&mut wanted, text);
            }
            if wanted != create.send.is_some() {
                create.send = wanted.then(Visible::default);
            }
            let Some(visible) = &mut create.send else {
                hint(
                    ui,
                    "When the video is ready, a button here opens the page where you upload it.",
                );
                return;
            };
            if site == Site::Rumble {
                *visible = Visible::Public;
                let text = "Everybody can see the video there, with the name of the file.";
                ui.label(RichText::new(text).color(DANGER));
            } else {
                who_sees_it(ui, visible);
            }
            if tube.accounts.contains(&site) {
                ui.horizontal(|ui| {
                    let text = match site {
                        Site::Rumble => "Your key from Rumble is here.".to_owned(),
                        site => format!("Connected to your {} account.", site.name()),
                    };
                    ui.label(RichText::new(text).color(SUCCESS));
                    if ui.button("Disconnect").clicked() {
                        task = Some(Task::DisconnectFrom(site));
                    }
                });
                return;
            }
            if connect(ui, tube, site) {
                task = Some(Task::ConnectTo(site));
            }
        });
        task
    }

    /// What to do with a video for a website that this program cannot upload
    /// to.
    pub fn yourself_card(&self, ui: &mut egui::Ui, videos: &[PathBuf]) {
        let Some(site) = self.create.site.filter(|_| self.create.send.is_none()) else {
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

/// Asks for what a website needs, and tells whether to connect now.
pub fn connect(ui: &mut egui::Ui, tube: &mut Tube, site: Site) -> bool {
    match site {
        Site::Rumble => rumble_steps(ui, tube),
        Site::Vk => vk_steps(ui, tube),
        _ => odysee_steps(ui, tube),
    }
    let ready = tube.lacks(site).is_none();
    let text = format!("Connect {}", site.name());
    let button = primary(ui, &text);
    ui.add_enabled(ready, button).clicked()
}

fn who_sees_it(ui: &mut egui::Ui, visible: &mut Visible) {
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
}

fn odysee_steps(ui: &mut egui::Ui, tube: &mut Tube) {
    ui.horizontal(|ui| {
        ui.label("Your email address at Odysee");
        ui.add(egui::TextEdit::singleline(&mut tube.email).desired_width(230.0));
    });
    ui.horizontal(|ui| {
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
}

fn vk_steps(ui: &mut egui::Ui, tube: &mut Tube) {
    hint(
        ui,
        "VK only takes videos from programs that are registered there. You do that once, for free.",
    );
    ui.horizontal(|ui| {
        ui.label("1. Make an app of the kind \"Standalone\"");
        if ui.button("Make the app").clicked() {
            show_page(vk::NEW_APP);
        }
    });
    ui.horizontal(|ui| {
        ui.label("2. The number (ID) of that app");
        ui.add(egui::TextEdit::singleline(&mut tube.app).desired_width(130.0));
    });
    ui.horizontal(|ui| {
        ui.label("3. Log in, and allow it");
        let ready = vk::is_app(&tube.app);
        let button = egui::Button::new("Log in at VK");
        if ui.add_enabled(ready, button).clicked() {
            show_page(&vk::login_page(&tube.app));
        }
    });
    ui.label("4. An empty page comes. Copy its whole address, and paste it here");
    secret(ui, tube, "https://oauth.vk.com/blank.html#access_token=...");
    hint(
        ui,
        "That address is like a password. Do not give it to others.",
    );
}

fn rumble_steps(ui: &mut egui::Ui, tube: &mut Tube) {
    hint(
        ui,
        &format!(
            "Rumble gives a key to people who ask for it. Send an email to {} from the address of your Rumble account, and ask for an access token for the upload API. No key? Turn this off, and upload the video yourself.",
            rumble::MAIL
        ),
    );
    if ui.button("What Rumble says about it").clicked() {
        show_page(rumble::ASK);
    }
    ui.label("Your key from Rumble");
    secret(ui, tube, "40 letters and digits");
}

fn secret(ui: &mut egui::Ui, tube: &mut Tube, example: &str) {
    ui.add(
        egui::TextEdit::singleline(&mut *tube.secret)
            .password(true)
            .hint_text(example)
            .desired_width(f32::INFINITY),
    );
}
