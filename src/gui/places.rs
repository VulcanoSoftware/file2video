//! The parts of the window about the choice of a website, and about those
//! other than YouTube.

use super::tube::Tube;
use super::{App, Create, DANGER, Field, SUCCESS, Task, card, hint, name_of, primary};
use crate::parts::Split;
use crate::sites::{Browser, Link, Site, Sites, Visible};
use crate::video::size_text;
use crate::web::show_page;
use crate::{odysee, rumble, vk};
use clap::ValueEnum;
use eframe::egui::{self, RichText};
use std::path::PathBuf;

/// The button for a video that was made earlier.
pub const READY: &str = "Upload a video that is ready...";

impl Create {
    /// All websites that the video is for.
    pub fn places(&self) -> Sites {
        self.others.set(Site::YouTube, self.upload.is_some())
    }

    /// Those that this program uploads it to.
    pub fn targets(&self) -> Sites {
        self.sends.set(Site::YouTube, self.upload.is_some())
    }

    /// Who can see the video on a website other than YouTube.
    pub fn visible(&self, site: Site) -> Visible {
        // A program can do nothing else on Rumble.
        match site == Site::Rumble || self.public.contains(site) {
            true => Visible::Public,
            false => Visible::Unlisted,
        }
    }

    /// Chooses the websites that the video is for, with what those need.
    pub fn choose_sites(&mut self, sites: Sites) {
        let before = self.places();
        if before == sites {
            return;
        }
        // YouTube gets the video while it is being made.
        let youtube = sites.contains(Site::YouTube);
        self.upload = youtube.then(|| self.upload.unwrap_or_default());
        self.others = sites.set(Site::YouTube, false);
        let others = || self.others.iter();
        let stays = |chosen: Sites| others().filter(move |&site| chosen.contains(site));
        // Everybody can see what this program puts on Rumble, so somebody has
        // to choose that.
        let new = others()
            .filter(|&site| !before.contains(site) && site.uploads() && site != Site::Rumble);
        let (sends, public) = (
            new.chain(stays(self.sends)).collect(),
            stays(self.public).collect(),
        );
        (self.sends, self.public) = (sends, public);
        self.online = !sites.keeps();
        // Sizes that somebody chose stay.
        if !matches!(self.split, Some(Split::Size(_))) {
            self.split = (!sites.is_empty()).then_some(Split::Sites(sites));
            self.find_output();
        }
    }
}

impl App {
    /// The websites that the videos of this job go to by themselves.
    pub fn uploads_to(&self) -> Sites {
        match self.task {
            Task::Upload => self.tube.to(),
            Task::ConnectTo(site) | Task::DisconnectFrom(site) => site.into(),
            _ => self.create.targets(),
        }
    }

    /// Choosing where the video goes, with the accounts for that.
    pub fn website_card(&mut self, ui: &mut egui::Ui) -> (Option<Field>, Option<Task>) {
        card(ui, "Websites (optional)", |ui| {
            hint(
                ui,
                "Tick every website where you want the video. One video can go to several of them at the same time.",
            );
            let mut chosen = self.create.places();
            let all = Site::value_variants().iter().copied();
            let (ours, yours): (Vec<Site>, Vec<Site>) =
                all.partition(|&site| site == Site::YouTube || site.uploads());
            for (text, sites) in [
                ("file2video can upload the video to:", ours),
                ("You can upload the video yourself to:", yours),
            ] {
                ui.label(text);
                ui.columns(4, |columns| {
                    for (ui, site) in columns.iter_mut().zip(sites) {
                        let mut on = chosen.contains(site);
                        if ui.checkbox(&mut on, site.name()).changed() {
                            chosen = chosen.set(site, on);
                        }
                    }
                });
            }
            self.create.choose_sites(chosen);
            let connected = self.connected();
            if !connected.is_empty() {
                let text = format!("Connected: {}.", connected.join(", "));
                ui.label(RichText::new(text).small().color(SUCCESS));
            }
            if chosen.is_empty() {
                hint(
                    ui,
                    "Nothing ticked: the video stays on your computer. From a website you get a link, and with that link you can restore your file later. A large file can need several videos; then you need all their links.",
                );
                return (None, None);
            }
            let mut task = None;
            for site in chosen.iter() {
                ui.separator();
                ui.strong(site.name());
                // Every website has the same choices.
                ui.push_id(site.name(), |ui| {
                    task = task.or(match site {
                        Site::YouTube => self.youtube_choices(ui),
                        site => self.site_choices(ui, site),
                    });
                });
            }
            let targets = self.create.targets();
            if targets.is_empty() || !targets.iter().all(|site| self.tube.has(site)) {
                return (None, task);
            }
            ui.separator();
            let ready = ui.button(READY).clicked();
            hint(ui, &format!("That one goes to {}.", targets.names()));
            (ready.then_some(Field::Upload), task)
        })
    }

    /// The names of the websites with an account.
    fn connected(&self) -> Vec<&'static str> {
        let all = Site::value_variants().iter().copied();
        let connected = all.filter(|&site| self.tube.has(site));
        connected.map(Site::name).collect()
    }

    /// Everything about a website other than YouTube.
    fn site_choices(&mut self, ui: &mut egui::Ui, site: Site) -> Option<Task> {
        let (create, tube) = (&mut self.create, &mut self.tube);
        hint(ui, site.about().note);
        let mut sends = create.sends.contains(site);
        if site.uploads() {
            ui.radio_value(&mut sends, true, "file2video uploads it when it is ready");
            ui.radio_value(&mut sends, false, "I upload it myself");
            create.sends = create.sends.set(site, sends);
        }
        if !sends {
            hint(
                ui,
                "When the video is ready, a button here opens the page where you upload it.",
            );
            return None;
        }
        if site == Site::Rumble {
            let text = "Everybody can see the video there, with the name of the file.";
            ui.label(RichText::new(text).color(DANGER));
        } else {
            let mut visible = create.visible(site);
            who_sees_it(ui, &mut visible);
            create.public = create.public.set(site, visible == Visible::Public);
        }
        if !tube.has(site) {
            return connect(ui, tube, site).then_some(Task::ConnectTo(site));
        }
        let mut task = None;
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
        task
    }

    /// What to do with a video for a website that this program cannot upload
    /// to.
    pub fn yourself_card(&self, ui: &mut egui::Ui, videos: &[PathBuf]) {
        if self.task != Task::Create || videos.is_empty() {
            return;
        }
        let sends = self.create.sends;
        for site in self.create.others.iter() {
            if !sends.contains(site) {
                upload_yourself(ui, site, videos);
            }
        }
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
    let lacks = tube.lacks(site);
    let text = format!("Connect {}", site.name());
    ui.horizontal(|ui| {
        let button = primary(ui, &text);
        let clicked = ui.add_enabled(lacks.is_none(), button).clicked();
        if let Some(lacks) = lacks {
            hint(ui, lacks);
        }
        clicked
    })
    .inner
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
    ui.horizontal_wrapped(|ui| {
        ui.label("3. Log in, and allow it");
        let ready = vk::is_app(&tube.app);
        let button = egui::Button::new("Log in at VK");
        if ui.add_enabled(ready, button).clicked() {
            show_page(&vk::login_page(&tube.app));
        }
        let copy = egui::Button::new("Copy the link instead");
        if ui.add_enabled(ready, copy).clicked() {
            ui.ctx().copy_text(vk::login_page(&tube.app));
        }
    });
    ui.label("4. An empty page comes. Copy its whole address, and paste it here");
    secret(
        ui,
        tube,
        Site::Vk,
        "https://oauth.vk.com/blank.html#access_token=...",
    );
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
    secret(ui, tube, Site::Rumble, "40 letters and digits");
}

fn secret(ui: &mut egui::Ui, tube: &mut Tube, site: Site, example: &str) {
    ui.add(
        egui::TextEdit::singleline(&mut **tube.secrets.entry(site).or_default())
            .password(true)
            .hint_text(example)
            .desired_width(f32::INFINITY),
    );
}

/// How somebody puts the videos on a website without this program.
fn upload_yourself(ui: &mut egui::Ui, site: Site, videos: &[PathBuf]) {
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
