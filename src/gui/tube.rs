//! The parts of the window about YouTube, and about links and uploads.

use super::job::{Job, Outcome};
use super::places;
use super::{App, DANGER, Field, SUCCESS, Task, card, hint, name_of, primary};
use crate::odysee;
use crate::sites::{Site, Sites, Visible};
use crate::youtube::setup::{self, STEPS};
use crate::youtube::{self, Privacy, account};
use crate::{uploads, vk};
use clap::ValueEnum;
use eframe::egui::{self, Align, Layout, RichText};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// What the window knows about accounts and uploads.
#[derive(Default)]
pub struct Tube {
    pub connected: bool,
    /// The other websites with an account.
    pub accounts: BTreeSet<Site>,
    /// What those need, while somebody types it: an address at Odysee, the
    /// number of an app at VK, and what VK or Rumble gave.
    pub email: String,
    pub app: String,
    pub secrets: BTreeMap<Site, Zeroizing<String>>,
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
    /// Whether the next `Task::Connect` copies the link to log in, instead of
    /// opening it.
    pub copy: bool,
    /// What to do next, instead of showing the result.
    pub next: Option<Task>,
    /// When the window last looked for that file.
    looked: Option<Instant>,
    /// Videos that are ready, but could not be uploaded to this website.
    pub left: Vec<(Site, PathBuf)>,
    /// Videos that a website may have, until somebody looked. Sending one
    /// again could make a second one that everybody sees.
    maybe: Vec<(Site, PathBuf)>,
    /// The videos to upload now, and where, for whom.
    sending: (Vec<PathBuf>, Vec<(Site, Privacy)>),
    /// The videos that were uploaded, and their links.
    pub links: Vec<(Site, PathBuf, String)>,
}

impl Tube {
    /// The videos that are not on this website yet, but should be.
    pub fn left(&self, site: Site) -> Vec<PathBuf> {
        let there = |path: &PathBuf| {
            let mut links = self.links.iter();
            links.any(|(on, done, _)| *on == site && done == path)
        };
        let left = self.left.iter();
        let left = left.filter(|(to, path)| *to == site && !there(path));
        left.map(|(_, path)| path.clone()).collect()
    }

    /// Whether there is an account.
    pub fn has(&self, site: Site) -> bool {
        match site {
            Site::YouTube => self.connected,
            site => self.accounts.contains(&site),
        }
    }

    /// Where `Task::Upload` sends videos.
    pub fn to(&self) -> Sites {
        self.sending.1.iter().map(|(site, _)| *site).collect()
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
    pub fn send(&mut self, videos: Vec<PathBuf>, to: Vec<(Site, Privacy)>) {
        self.sending = (videos, to);
    }

    /// What somebody still has to type before `ConnectTo` can work.
    pub fn lacks(&self, site: Site) -> Option<&'static str> {
        let secret = self.secrets.get(&site);
        let empty = secret.is_none_or(|secret| secret.trim().is_empty());
        match site {
            Site::Odysee if !self.email.contains('@') => {
                Some("Type your email address at Odysee first")
            }
            Site::Vk if !vk::is_app(&self.app) => Some("Type the number of your VK app first"),
            Site::Vk if empty => Some("Paste the address of the page of VK first"),
            Site::Rumble if empty => Some("Paste your key from Rumble first"),
            _ => None,
        }
    }

    /// The result was seen. A video that may be on a website still may.
    pub fn forget(&mut self) {
        self.links.clear();
        self.left.clear();
    }

    /// A video that one of these websites may have already.
    pub fn doubt(&self, sites: Sites, videos: &[PathBuf]) -> Option<&(Site, PathBuf)> {
        let mut maybe = self.maybe.iter();
        maybe.find(|(site, path)| sites.contains(*site) && videos.contains(path))
    }

    /// The command for accounts, and for videos that are ready.
    pub fn arguments(&self, task: Task) -> Option<Vec<OsString>> {
        let action = match task {
            Task::Connect => "connect",
            Task::Disconnect => "disconnect",
            Task::ConnectTo(site) => {
                let mut arguments = vec![site.to_string().into(), "connect".into()];
                match site {
                    Site::Odysee => arguments.push(format!("--email={}", self.email.trim()).into()),
                    Site::Vk => arguments.push(format!("--app={}", self.app.trim()).into()),
                    _ => {}
                }
                return Some(arguments);
            }
            Task::DisconnectFrom(site) => {
                return Some(vec![site.to_string().into(), "disconnect".into()]);
            }
            Task::Upload => {
                let (videos, to) = &self.sending;
                let to = to.iter().map(|(site, privacy)| format!("{site}={privacy}"));
                let to = to.collect::<Vec<_>>().join(",");
                let mut arguments = vec!["upload".into(), format!("--to={to}").into()];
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
        if task == Task::Connect && self.copy {
            arguments.push("--no-browser".into());
        }
        Some(arguments)
    }
}

/// The buttons to connect: with the browser that opens, or with a link for
/// another one.
fn connect(ui: &mut egui::Ui, copy: &mut bool) -> Option<Task> {
    let opens = ui.add(primary(ui, "Connect YouTube")).clicked();
    let copies = ui
        .button("Copy the login link instead")
        .on_hover_text("Opens no browser. Paste the link in the browser where you want to log in, on this computer.")
        .clicked();
    *copy = copies;
    (opens || copies).then_some(Task::Connect)
}

/// Where restored files go when nobody chose a folder.
fn usual_folder() -> Option<PathBuf> {
    let home = || std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    setup::downloads().or_else(|| home().map(PathBuf::from).filter(|folder| folder.is_dir()))
}

/// A page that solves a problem with an account, and what is there.
pub fn cure(message: &str) -> Option<(&'static str, String)> {
    if message.contains(odysee::NO_CHANNEL) {
        return Some(("Make a channel", odysee::CHANNEL.to_owned()));
    }
    if message.contains(odysee::NO_ACCOUNT) {
        return Some(("Make an account", odysee::SIGN_UP.to_owned()));
    }
    if message.contains(vk::NO_RIGHT) {
        return Some(("Show my apps at VK", vk::APPS.to_owned()));
    }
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
    cure(message).is_some()
        || message.contains(account::NOT_CONNECTED)
        || Site::value_variants()
            .iter()
            .any(|&site| message.contains(&uploads::not_connected(site)))
}

/// The links that somebody typed or pasted.
pub fn links(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
}

/// The websites that did not simply get a video, and those where the account
/// does not work any more.
fn problems(message: &str) -> (Sites, Sites) {
    let all = || Site::value_variants().iter().copied();
    let refused = |site: Site| match site {
        Site::YouTube => message.contains(youtube::NOT_THERE),
        site => uploads::why_not(site, message).is_some(),
    };
    let lost = |site: Site| match site {
        Site::YouTube => message.contains(account::NOT_CONNECTED),
        site => message.contains(&uploads::not_connected(site)),
    };
    (
        all().filter(|&site| refused(site)).collect(),
        all().filter(|&site| lost(site)).collect(),
    )
}

/// Whether all videos were made, and only an upload went wrong.
pub fn is_about_uploads(message: &str) -> bool {
    let (failed, lost) = problems(message);
    message.contains(uploads::NOT_SENT) || !failed.is_empty() || !lost.is_empty()
}

impl App {
    /// Looks again whether there is an account.
    pub fn look_for_account(&mut self) {
        self.look_for_youtube();
        let sites = Site::value_variants().iter().copied();
        self.tube.accounts = sites.filter(|&site| uploads::is_connected(site)).collect();
    }

    fn look_for_youtube(&mut self) {
        self.tube.connected = account::is_connected();
        self.tube.registered = account::has_client();
    }

    /// Handles the end of connecting or disconnecting.
    pub fn account_changed(&mut self, outcome: &Outcome) {
        if let Task::ConnectTo(site) | Task::DisconnectFrom(site) = self.task {
            // An account that stopped working is still there, but does not work
            // again.
            let there = match (self.task, outcome) {
                (Task::DisconnectFrom(_), _) => uploads::is_connected(site),
                (_, Outcome::Done { .. }) => true,
                // The login worked.
                (_, Outcome::Failed { message, .. })
                    if site == Site::Odysee && message.contains(odysee::NO_CHANNEL) =>
                {
                    true
                }
                _ => self.tube.accounts.contains(&site),
            };
            if there {
                self.tube.accounts.insert(site);
                self.tube.secrets.remove(&site);
            } else {
                self.tube.accounts.remove(&site);
            }
            return;
        }
        let earlier = self.tube.connected;
        // Another website may have refused an account that is still there.
        self.look_for_youtube();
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

    /// Remembers what a worker did on websites, however it ended.
    pub fn heard(&mut self, job: &mut Job, outcome: &Outcome) {
        self.tube.links.extend(job.take_links());
        // Nobody should send those again, also after another try.
        let there = job.take_there();
        self.tube.left.retain(|left| !there.contains(left));
        for video in job.take_maybe() {
            if !self.tube.maybe.contains(&video) {
                self.tube.maybe.push(video);
            }
        }
        let links = &self.tube.links;
        self.tube.maybe.retain(|(site, path)| {
            let linked = links.iter().any(|(on, sent, _)| on == site && sent == path);
            !linked && !there.contains(&(*site, path.clone()))
        });
        let Outcome::Failed { message, paths, .. } = outcome else {
            return;
        };
        let (mut failed, lost) = problems(message);
        self.tube.accounts.retain(|&site| !lost.contains(site));
        if lost.contains(Site::YouTube) {
            // The account is there, but does not work any more.
            self.tube.connected = false;
            self.forget_phone();
        }
        let to = self.uploads_to();
        if failed.is_empty() && !lost.is_empty() && self.task == Task::Upload {
            // Without an account, chosen videos do not even start.
            failed = to;
        }
        // An account can also stop working later, next to other problems.
        for site in lost.iter().filter(|&site| to.contains(site)) {
            failed = failed.set(site, true);
        }
        let videos = match self.task {
            Task::Upload => &self.tube.sending.0,
            _ => paths,
        };
        for site in failed.iter() {
            for path in videos {
                let new = (site, path.clone());
                if !self.tube.left.contains(&new) && !there.contains(&new) {
                    self.tube.left.push(new);
                }
            }
        }
    }

    /// Everything about uploading the video to YouTube.
    pub fn youtube_choices(&mut self, ui: &mut egui::Ui) -> Option<Task> {
        let (mut setup, mut task) = (false, None);
        let (create, tube) = (&mut self.create, &mut self.tube);
        let privacy = create.upload.as_mut()?;
        hint(
            ui,
            "The video is uploaded while it is being made. You get a link, and with that link you can restore your file later.",
        );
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
        } else if tube.registered {
            hint(
                ui,
                "You log in at Google, in your own browser. file2video only gets permission to upload videos.",
            );
            ui.horizontal_wrapped(|ui| {
                task = connect(ui, &mut tube.copy);
                setup |= ui.button("Show the steps at Google again").clicked();
            });
        } else {
            hint(
                ui,
                "Before the first time, YouTube has to know you. That is free and takes a few minutes. file2video shows you every step.",
            );
            setup = ui.add(primary(ui, "Set up YouTube")).clicked();
        }
        if setup {
            self.tube.set_up();
            self.notice = None;
        }
        task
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
                crate::web::show_page(&page());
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
                let found = file.is_some();
                match file {
                    Some(file) => {
                        ui.label(RichText::new(format!("Found: {}", name_of(file))).color(SUCCESS));
                    }
                    None => hint(
                        ui,
                        "It appears here by itself when it is in your Downloads folder. You can also drop it on this window.",
                    ),
                }
                ui.horizontal_wrapped(|ui| {
                    if last && found {
                        task = connect(ui, &mut self.tube.copy);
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

    /// Chooses what `Task::Upload` sends, as somebody wants it to be seen.
    pub fn send_ready(&mut self, sites: Sites, videos: Vec<PathBuf>) {
        let create = &self.create;
        let privacy = |site| match (site, create.visible(site)) {
            (Site::YouTube, _) => create.upload.unwrap_or_default(),
            (_, Visible::Unlisted) => Privacy::Unlisted,
            (_, Visible::Public) => Privacy::Public,
        };
        let to = sites.iter().map(|site| (site, privacy(site))).collect();
        self.tube.send(videos, to);
    }

    /// Offers to send videos that are ready.
    pub fn left_cards(&mut self, ui: &mut egui::Ui) {
        for &site in Site::value_variants() {
            let mut videos = self.tube.left(site);
            videos.retain(|path| !self.tube.maybe.contains(&(site, path.clone())));
            if !videos.is_empty() {
                ui.push_id(site.name(), |ui| self.left_card(ui, site, videos));
            }
        }
    }

    /// Asks whether videos are on a website, also after somebody stopped it.
    pub fn maybe_cards(&mut self, ui: &mut egui::Ui) {
        for (site, path) in self.tube.maybe.clone() {
            ui.push_id((site.name(), &path), |ui| self.maybe_card(ui, site, &path));
        }
    }

    fn maybe_card(&mut self, ui: &mut egui::Ui, site: Site, path: &Path) {
        let name = site.name();
        card(ui, &format!("May already be on {name}"), |ui| {
            ui.strong(name_of(path));
            ui.label(format!(
                "Look at your videos on {name} first. Uploading it again could put it there twice."
            ));
            let video = (site, path.to_owned());
            ui.horizontal_wrapped(|ui| {
                if ui.add(primary(ui, &format!("Open {name}"))).clicked() {
                    crate::web::show_page(site.about().page);
                }
                let there = ui.button("It is there").clicked();
                if there {
                    self.tube.left.retain(|left| *left != video);
                }
                if ui.button("It is not there").clicked() || there {
                    self.tube.maybe.retain(|maybe| *maybe != video);
                }
            });
        });
    }

    fn left_card(&mut self, ui: &mut egui::Ui, site: Site, videos: Vec<PathBuf>) {
        let name = site.name();
        card(ui, &format!("Not on {name} yet"), |ui| {
            for path in &videos {
                ui.strong(name_of(path));
            }
            if self.tube.has(site) {
                let text = format!("Upload to {name}");
                if ui.add(primary(ui, &text)).clicked() {
                    self.send_ready(site.into(), videos);
                    self.tube.next = Some(Task::Upload);
                }
                hint(ui, "The video does not have to be made again.");
            } else if site != Site::YouTube {
                // Going back would forget these videos.
                if places::connect(ui, &mut self.tube, site) {
                    self.tube.next = Some(Task::ConnectTo(site));
                }
            } else if ui.add(primary(ui, "Connect YouTube")).clicked() {
                self.tube.next = Some(Task::Connect);
            }
        });
    }

    /// A place for links to videos on websites.
    pub fn links_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "Or from a website", |ui| {
            let restore = &mut self.restore;
            ui.add(
                egui::TextEdit::multiline(&mut restore.links)
                    .desired_rows(1)
                    .desired_width(f32::INFINITY)
                    .hint_text("Paste the link here, or the links of all parts"),
            );
            for problem in self.wrong_links() {
                ui.label(RichText::new(problem).color(DANGER));
            }
            self.login_choice(ui);
            hint(
                ui,
                "From YouTube, Odysee, Rumble, VK Video, Rutube, Bilibili or Niconico. A website needs some time for a new video. file2video waits by itself until YouTube is ready; at the others, first look whether the full quality can be chosen. The first time, file2video downloads yt-dlp to get videos, and Deno for YouTube (about 80 MB together).",
            );
        });
        let restore = &mut self.restore;
        if restore.folder.is_none() && links(&restore.links).next().is_some() {
            restore.folder = usual_folder();
        }
    }

    /// Shows the links of what was uploaded.
    pub fn uploaded_cards(&self, ui: &mut egui::Ui) {
        let sites: Sites = self.tube.links.iter().map(|(site, ..)| *site).collect();
        for site in sites.iter() {
            let links = self.tube.links.iter().filter(|(on, ..)| *on == site);
            let links: Vec<_> = links.map(|(_, path, link)| (path, link.as_str())).collect();
            card(ui, &format!("On {}", site.name()), |ui| {
                for (path, link) in &links {
                    ui.strong(name_of(path));
                    ui.horizontal(|ui| {
                        ui.label(*link);
                        if ui.button("Copy").clicked() {
                            ui.ctx().copy_text((*link).to_owned());
                        }
                        if ui.button("Open").clicked() {
                            crate::web::show_page(link);
                        }
                    });
                }
                if links.len() > 1 && ui.button("Copy all links").clicked() {
                    let links: Vec<_> = links.iter().map(|(_, link)| *link).collect();
                    ui.ctx().copy_text(links.join("\n"));
                }
                ui.label(uploads::afterwards(site));
                hint(
                    ui,
                    "Restore your file from the link once before you delete it: a website can refuse or remove a video.",
                );
            });
        }
    }
}
