//! The window that opens when file2video starts without arguments, for
//! example with a double click. It only collects choices; the work happens in
//! a separate process (see `job.rs`).

mod job;

use crate::online::{self, Header};
use crate::video::{human_duration, size_text};
use crate::{details, download};
use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Margin, RichText, Stroke, Vec2};
use job::{Detail, Job, Outcome, Stage};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use zeroize::Zeroizing;

const ACCENT: Color32 = Color32::from_rgb(79, 91, 213);
const DANGER: Color32 = Color32::from_rgb(214, 69, 65);
const SUCCESS: Color32 = Color32::from_rgb(46, 160, 97);
const VIDEO_EXTENSIONS: [&str; 7] = ["mp4", "mov", "mkv", "webm", "avi", "m4v", "ts"];

static SHOWN: AtomicBool = AtomicBool::new(false);

/// Whether the window has been on the screen.
#[cfg(target_os = "linux")]
pub fn was_shown() -> bool {
    SHOWN.load(Ordering::Relaxed)
}

/// Opens the window and returns when it is closed. `file` is an optional file
/// to start with.
pub fn run(file: Option<PathBuf>) -> eframe::Result {
    #[cfg(windows)]
    release_own_console();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("file2video")
            .with_icon(icon())
            .with_inner_size([620.0, 760.0])
            .with_min_inner_size([480.0, 480.0])
            .with_drag_and_drop(true),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "file2video",
        options,
        Box::new(|creation| {
            style(&creation.egui_ctx);
            Ok(Box::new(App::new(std::env::current_exe()?, file)))
        }),
    )
}

/// Tells the user why there is no window; a double click has no terminal.
#[cfg(windows)]
pub fn report_failure(error: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("file2video")
        .set_description(format!(
            "The window could not be opened: {error}\n\nfile2video still works from a terminal; run \"file2video --help\" there."
        ))
        .show();
}

/// A double click gives a console program its own, empty console window.
/// Close it, but stay attached to a terminal the user already had open.
#[cfg(windows)]
fn release_own_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut list = [0u32; 2];
    // SAFETY: the pointer and length describe `list`; FreeConsole has no
    // preconditions.
    unsafe {
        if GetConsoleProcessList(list.as_mut_ptr(), list.len() as u32) == 1 {
            FreeConsole();
        }
    }
}

/// A play button on a rounded square, drawn here to avoid an image decoder.
fn icon() -> egui::IconData {
    const SIZE: i32 = 64;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let corner = |v: i32| (14 - v).max(v - (SIZE - 15)).max(0);
            let inside = corner(x).pow(2) + corner(y).pow(2) <= 14 * 14;
            let play = (24..=46).contains(&x) && (y - 32).abs() * 22 <= (46 - x) * 15;
            let color = match (inside, play) {
                (false, _) => Color32::TRANSPARENT,
                (true, true) => Color32::WHITE,
                (true, false) => ACCENT,
            };
            rgba.extend_from_slice(&color.to_array());
        }
    }
    egui::IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

fn style(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        use egui::{FontFamily::Proportional, FontId, TextStyle};
        style.text_styles = [
            (TextStyle::Heading, FontId::new(24.0, Proportional)),
            (TextStyle::Body, FontId::new(15.0, Proportional)),
            (TextStyle::Button, FontId::new(15.0, Proportional)),
            (TextStyle::Small, FontId::new(12.5, Proportional)),
            (
                TextStyle::Monospace,
                FontId::new(12.5, egui::FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        let dark = style.visuals.dark_mode;
        let visuals = &mut style.visuals;
        visuals.panel_fill = if dark {
            Color32::from_rgb(24, 25, 31)
        } else {
            Color32::from_rgb(244, 245, 250)
        };
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.hyperlink_color = if dark {
            Color32::from_rgb(146, 157, 255)
        } else {
            ACCENT
        };
        let text = if dark {
            Color32::from_rgb(226, 228, 238)
        } else {
            Color32::from_rgb(36, 38, 48)
        };
        for widget in [
            &mut visuals.widgets.noninteractive,
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.corner_radius = CornerRadius::same(8);
            widget.fg_stroke.color = text;
        }
        if dark {
            visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(50, 53, 66);
            visuals.widgets.inactive.bg_fill = Color32::from_rgb(62, 66, 82);
            visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(64, 68, 86);
        } else {
            // Text fields are white by default, like the cards they are on.
            visuals.extreme_bg_color = Color32::from_rgb(240, 241, 248);
            visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(232, 234, 244);
            visuals.widgets.inactive.bg_fill = Color32::from_rgb(212, 216, 232);
        }
        style.spacing.scroll = egui::style::ScrollStyle::solid();
        style.spacing.scroll.bar_width = 8.0;
    });
}

fn card_fill(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(34, 36, 45)
    } else {
        Color32::WHITE
    }
}

fn outline(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(58, 61, 74)
    } else {
        Color32::from_rgb(217, 220, 232)
    }
}

fn card<R>(ui: &mut egui::Ui, title: &str, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(card_fill(ui))
        .stroke(Stroke::new(1.0, outline(ui)))
        .corner_radius(12)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(title);
            contents(ui)
        })
        .inner
}

/// A button that fills the width, with its text in the middle.
fn wide(ui: &mut egui::Ui, height: f32, enabled: bool, button: egui::Button) -> egui::Response {
    let size = Vec2::new(ui.available_width(), height);
    let layout = Layout::centered_and_justified(egui::Direction::TopDown);
    ui.allocate_ui_with_layout(size, layout, |ui| ui.add_enabled(enabled, button))
        .inner
}

/// One line with fixed parts on the right; the rest fills the left.
fn line(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    let size = Vec2::new(ui.available_width(), 34.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), contents);
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().weak());
}

fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(text)
            .size(16.0)
            .strong()
            .color(Color32::WHITE),
    )
    .fill(ACCENT)
    .corner_radius(10)
}

/// Equally wide buttons of which one is chosen.
fn choices<T: Copy + PartialEq>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) {
    ui.columns(options.len(), |columns| {
        for (ui, (option, label)) in columns.iter_mut().zip(options) {
            let selected = value == option;
            let mut text = RichText::new(*label);
            if selected {
                text = text.color(Color32::WHITE);
            }
            let button = egui::Button::selectable(selected, text).frame_when_inactive(true);
            if wide(ui, 34.0, true, button).clicked() {
                *value = *option;
            }
        }
    });
}

/// A large area to drop a file on or click; returns whether it was clicked.
fn file_area(ui: &mut egui::Ui, path: Option<&Path>, empty: &str) -> bool {
    let (title, detail) = match path {
        Some(path) => (
            name_of(path),
            match std::fs::metadata(path) {
                Ok(file) => format!(
                    "{}  -  click to change",
                    crate::video::size_text(file.len())
                ),
                Err(_) => "this file can no longer be read".to_owned(),
            },
        ),
        None => (empty.to_owned(), "or click to choose".to_owned()),
    };
    let size = Vec2::new(ui.available_width(), 64.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title.clone()));
    let active = response.hovered()
        || response.has_focus()
        || ui.input(|input| !input.raw.hovered_files.is_empty());
    let color = if active { ACCENT } else { outline(ui) };
    let painter = ui.painter_at(rect);
    let inner = rect.shrink(1.0);
    if path.is_some() || active {
        painter.rect_filled(inner, 10.0, ACCENT.gamma_multiply(0.10));
    }
    painter.rect_stroke(
        inner,
        10.0,
        Stroke::new(1.5, color),
        egui::StrokeKind::Inside,
    );
    let line = |text: String, style: egui::TextStyle, color, y: f32| {
        let mut job =
            egui::text::LayoutJob::simple_singleline(text, style.resolve(ui.style()), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 24.0);
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        let at = rect.center() + Vec2::new(-galley.size().x / 2.0, y - galley.size().y / 2.0);
        painter.galley(at, galley, color);
    };
    line(
        title,
        egui::TextStyle::Body,
        ui.visuals().text_color(),
        -10.0,
    );
    line(
        detail,
        egui::TextStyle::Small,
        ui.visuals().weak_text_color(),
        13.0,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn password_field(ui: &mut egui::Ui, password: &mut String, visible: &mut bool, hint: &str) {
    line(ui, |ui| {
        ui.checkbox(visible, "Show");
        ui.add(
            egui::TextEdit::singleline(password)
                .password(!*visible)
                .hint_text(hint)
                .margin(Margin::symmetric(10, 7))
                .desired_width(f32::INFINITY),
        );
    });
}

fn location(ui: &mut egui::Ui, path: Option<&Path>, empty: &str) -> bool {
    let mut clicked = false;
    line(ui, |ui| {
        clicked = ui.button("Change...").clicked();
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let text = path.map_or(empty.to_owned(), |path| path.display().to_string());
            ui.add(egui::Label::new(text).truncate());
        });
    });
    clicked
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Names on the left, values that may wrap on the right.
fn table<'a>(ui: &mut egui::Ui, rows: impl Iterator<Item = (&'a str, &'a str)>) {
    ui.add_space(4.0);
    for (name, value) in rows {
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(130.0, 18.0),
                Layout::left_to_right(Align::Min),
                |ui| {
                    ui.set_min_width(130.0);
                    ui.weak(name);
                },
            );
            ui.add(egui::Label::new(value).wrap());
        });
    }
}

/// The groups that have details, with those.
fn groups(details: &[Detail]) -> impl Iterator<Item = (&'static str, Vec<(&str, &str)>)> {
    details::Group::ALL.into_iter().filter_map(|group| {
        let rows: Vec<_> = details
            .iter()
            .filter(|detail| detail.group == group.title())
            .map(|detail| (detail.name.as_str(), detail.value.as_str()))
            .collect();
        (!rows.is_empty()).then_some((group.title(), rows))
    })
}

/// A card for every group.
fn cards(ui: &mut egui::Ui, details: &[Detail]) {
    for (title, rows) in groups(details) {
        card(ui, title, |ui| table(ui, rows.into_iter()));
    }
}

/// All details as text, to send to somebody.
fn as_text(details: &[Detail]) -> String {
    let mut text = String::new();
    for (title, rows) in groups(details) {
        text.push_str(&format!("{title}:\n"));
        for (name, value) in rows {
            text.push_str(&format!("  {name}: {value}\n"));
        }
    }
    text
}

fn time_text(left: Duration) -> String {
    match left.as_secs() {
        0..=59 => "less than a minute left".to_owned(),
        seconds @ 60..=3599 => format!("about {} min left", seconds.div_ceil(60)),
        seconds => format!(
            "about {} h {:02} min left",
            seconds / 3600,
            seconds / 60 % 60
        ),
    }
}

fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            VIDEO_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
}

fn show_in_folder(path: &Path) {
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new("explorer");
        command.raw_arg(format!("/select,\"{}\"", path.display()));
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg("-R").arg(path);
        command
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(path.parent().unwrap_or(path));
        command
    };
    if let Ok(mut child) = command.spawn() {
        std::thread::spawn(move || child.wait());
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Create,
    Restore,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Style {
    Compact,
    Stealth,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Goal {
    Smallest,
    Balanced,
    Fastest,
}

/// The file a dialog is choosing.
#[derive(Clone, Copy)]
enum Field {
    Input,
    Background,
    Output,
    Video,
    Folder,
}

struct Create {
    input: Option<PathBuf>,
    style: Style,
    background: Option<PathBuf>,
    intensity: u8,
    robust: bool,
    /// Survive websites such as YouTube.
    online: bool,
    /// Leave some frames without data.
    gaps: bool,
    /// Plays on more devices.
    h264: bool,
    sound: bool,
    goal: Goal,
    password: Zeroizing<String>,
    show_password: bool,
    output: Option<PathBuf>,
}

/// What becomes of a file of `size` bytes in a video for websites, and whether
/// that is a bad idea.
fn online_estimate(size: u64, plain: bool, h264: bool) -> Option<(String, bool)> {
    let header = Header::usual(size, plain).ok()?;
    let seconds = header.frames().div_ceil(u64::from(online::FPS));
    let factor = if plain { 2.4 } else { 4.0 } * if h264 { 2.0 } else { 1.0 };
    let about = format!(
        "This file: up to {} of video and {}.",
        human_duration(seconds),
        size_text((size as f64 * factor) as u64)
    );
    if seconds > online::LONGEST {
        let text = format!("{about} That is too long for YouTube, which accepts 12 hours.");
        return Some((text, true));
    }
    // Without this option the video is hardly larger than the file.
    let large = size > 50_000_000;
    let advice = if large {
        " Only choose this if a website has to compress the video: without it, the video is two to three times smaller and ready much sooner."
    } else {
        ""
    };
    Some((about + advice, large))
}

impl Create {
    /// What still has to be chosen, or `None` when the video can be made.
    fn missing(&self) -> Option<&'static str> {
        if self.input.is_none() {
            Some("Choose a file first")
        } else if self.style == Style::Stealth && self.background.is_none() {
            Some("Choose a background video first")
        } else {
            None
        }
    }

    fn arguments(&self, calibration: &Path) -> Option<Vec<OsString>> {
        let (input, output) = (self.input.as_ref()?, self.output.as_ref()?);
        let goal = match self.goal {
            Goal::Smallest => "smallest",
            Goal::Balanced => "balanced",
            Goal::Fastest => "fastest",
        };
        let mut arguments: Vec<OsString> = vec![
            "encode".into(),
            input.into(),
            output.into(),
            "--optimise".into(),
            goal.into(),
            "--calibration".into(),
            calibration.into(),
        ];
        if self.password.is_empty() {
            arguments.push("--no-password".into());
        }
        if self.online {
            arguments.push("--online".into());
        }
        if self.h264 && (self.online || self.style == Style::Stealth) {
            arguments.push("--h264".into());
        }
        if self.style == Style::Stealth {
            arguments.extend(["--stealth".into(), self.background.as_ref()?.into()]);
            arguments.extend([
                "--stealth-intensity".into(),
                self.intensity.to_string().into(),
            ]);
            if !self.robust && !self.online {
                arguments.push("--stealth-dense".into());
                if self.gaps && self.h264 {
                    arguments.push("--stealth-gaps".into());
                }
            }
            if !self.sound {
                arguments.push("--stealth-no-audio".into());
            }
        }
        Some(arguments)
    }
}

struct Restore {
    video: Option<PathBuf>,
    folder: Option<PathBuf>,
    password: Zeroizing<String>,
    show_password: bool,
}

impl Restore {
    fn arguments(&self) -> Option<Vec<OsString>> {
        Some(vec![
            "decode".into(),
            self.video.as_ref()?.into(),
            self.folder.as_ref()?.into(),
            "--restore-name".into(),
        ])
    }
}

struct App {
    program: PathBuf,
    tab: Tab,
    create: Create,
    restore: Restore,
    dialog: Option<(Field, Receiver<Option<PathBuf>>)>,
    /// A problem with the last chosen file.
    notice: Option<String>,
    job: Option<Job>,
    outcome: Option<Outcome>,
    /// Write a log file next to the result.
    log: bool,
    log_file: Option<PathBuf>,
    confirm_close: bool,
    closing: bool,
}

impl App {
    fn new(program: PathBuf, file: Option<PathBuf>) -> App {
        let mut app = App {
            program,
            tab: Tab::Create,
            create: Create {
                input: None,
                style: Style::Compact,
                background: None,
                intensity: 40,
                robust: false,
                online: false,
                gaps: false,
                h264: false,
                sound: true,
                goal: Goal::Balanced,
                password: Zeroizing::default(),
                show_password: false,
                output: None,
            },
            restore: Restore {
                video: None,
                folder: None,
                password: Zeroizing::default(),
                show_password: false,
            },
            dialog: None,
            notice: None,
            job: None,
            outcome: None,
            log: false,
            log_file: None,
            confirm_close: false,
            closing: false,
        };
        if let Some(file) = file {
            if is_video(&file) {
                app.tab = Tab::Restore;
            }
            app.dropped(file);
        }
        app
    }

    fn choose(&mut self, field: Field, path: PathBuf) {
        self.notice = None;
        if !matches!(field, Field::Output | Field::Folder) && !path.is_file() {
            self.notice = Some(format!(
                "\"{}\" is not a file. Put a folder in a zip file first.",
                name_of(&path)
            ));
            return;
        }
        match field {
            Field::Input => {
                self.create.output = Some(crate::free_path(&path.with_extension("mp4")));
                self.create.input = Some(path);
            }
            Field::Background => self.create.background = Some(path),
            Field::Output => {
                let named = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
                let path = if named {
                    path
                } else {
                    let mut name = path.into_os_string();
                    name.push(".mp4");
                    name.into()
                };
                self.create.output = Some(crate::free_path(&path));
            }
            Field::Video => {
                self.restore.folder = path.parent().map(Path::to_owned);
                self.restore.video = Some(path);
            }
            Field::Folder => self.restore.folder = Some(path),
        }
    }

    fn dropped(&mut self, path: PathBuf) {
        let create = &self.create;
        let field = match self.tab {
            Tab::Restore => Field::Video,
            Tab::Create
                if create.style == Style::Stealth
                    && create.input.is_some()
                    && create.background.is_none()
                    && is_video(&path) =>
            {
                Field::Background
            }
            Tab::Create => Field::Input,
        };
        self.choose(field, path);
    }

    fn open_dialog(&mut self, field: Field, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.dialog.is_some() {
            return;
        }
        let near = match field {
            Field::Input => self.create.input.as_deref(),
            Field::Background => self.create.background.as_deref(),
            Field::Output => self.create.output.as_deref(),
            Field::Video => self.restore.video.as_deref(),
            Field::Folder => None,
        };
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(frame);
        if let Some(folder) = near
            .and_then(Path::parent)
            .or(self.restore.folder.as_deref())
        {
            dialog = dialog.set_directory(folder);
        }
        let (sender, receiver) = channel();
        self.dialog = Some((field, receiver));
        let ctx = ctx.clone();
        // Created on this thread, as macOS demands, but awaited elsewhere so
        // that the window keeps responding.
        macro_rules! wait_for {
            ($choice:expr) => {{
                let choice = $choice;
                std::thread::spawn(move || {
                    let chosen = pollster::block_on(choice);
                    let _ = sender.send(chosen.map(|file| file.path().to_owned()));
                    ctx.request_repaint();
                });
            }};
        }
        match field {
            Field::Input => wait_for!(dialog.set_title("Choose a file").pick_file()),
            Field::Background => wait_for!(
                dialog
                    .set_title("Choose a background video")
                    .add_filter("Videos", &VIDEO_EXTENSIONS)
                    .pick_file()
            ),
            Field::Video => wait_for!(
                dialog
                    .set_title("Choose a video")
                    .add_filter("Videos", &["mp4"])
                    .pick_file()
            ),
            Field::Folder => wait_for!(dialog.set_title("Choose a folder").pick_folder()),
            Field::Output => {
                let name = near.map_or("video.mp4".to_owned(), name_of);
                wait_for!(
                    dialog
                        .set_title("Save the video as")
                        .add_filter("MP4 video", &["mp4"])
                        .set_file_name(name)
                        .save_file()
                )
            }
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (arguments, password) = match self.tab {
            Tab::Create => {
                // Another program may have taken the name in the meantime.
                if let Some(output) = &self.create.output {
                    self.create.output = Some(crate::free_path(output));
                }
                let calibration = download::cache_dir().join(crate::calibrate::FILE_NAME);
                (self.create.arguments(&calibration), &self.create.password)
            }
            Tab::Restore => (self.restore.arguments(), &self.restore.password),
        };
        let Some(mut arguments) = arguments else {
            return;
        };
        let folder = match self.tab {
            Tab::Create => self.create.output.as_deref().and_then(Path::parent),
            Tab::Restore => self.restore.folder.as_deref(),
        };
        self.log_file = folder.filter(|_| self.log).map(|folder| {
            let read = match self.tab {
                Tab::Create => [&self.create.input, &self.create.background],
                Tab::Restore => [&self.restore.video, &None],
            };
            // The log must not end up in one of the files of this job.
            let file = folder.join(crate::log::FILE_NAME);
            if read
                .into_iter()
                .flatten()
                .any(|path| crate::same_file(path, &file))
            {
                crate::free_path(&file)
            } else {
                file
            }
        });
        if let Some(file) = &self.log_file {
            let mut argument = OsString::from("--log=");
            argument.push(file);
            arguments.push(argument);
        }
        self.notice = None;
        match Job::start(&self.program, &arguments, password, ctx) {
            Ok(job) => self.job = Some(job),
            Err(error) => {
                self.outcome = Some(Outcome::Failed {
                    message: format!("could not start: {error}"),
                    log: String::new(),
                    details: Vec::new(),
                });
            }
        }
    }

    fn create_form(&mut self, ui: &mut egui::Ui) -> Option<Field> {
        let create = &mut self.create;
        let mut open = None;
        card(ui, "File to store", |ui| {
            if file_area(ui, create.input.as_deref(), "Drop any file here") {
                open = Some(Field::Input);
            }
        });
        card(ui, "Kind of video", |ui| {
            choices(
                ui,
                &mut create.style,
                &[(Style::Compact, "Compact"), (Style::Stealth, "Stealth")],
            );
            match create.style {
                Style::Compact if create.online => hint(ui, "Looks like grey noise."),
                Style::Compact => hint(
                    ui,
                    "The smallest and fastest: the video is about 2% larger than your file. It looks like noise.",
                ),
                Style::Stealth => {
                    hint(
                        ui,
                        "Hides your file in a video you choose. The result is usually 7 to 16% larger than your file.",
                    );
                    if file_area(
                        ui,
                        create.background.as_deref(),
                        "Drop the background video here",
                    ) {
                        open = Some(Field::Background);
                    }
                    ui.label("Hidden pattern");
                    choices(
                        ui,
                        &mut create.intensity,
                        &[(25, "Subtle"), (40, "Medium"), (50, "Strong")],
                    );
                    hint(
                        ui,
                        "A stronger pattern is easier to see. A subtle one makes the video a little larger.",
                    );
                    ui.checkbox(&mut create.sound, "Keep the sound of the background video");
                    ui.add_enabled(
                        !create.online,
                        egui::Checkbox::new(
                            &mut create.robust,
                            "Extra robust, for light compression (about twice as large)",
                        ),
                    );
                }
            }
            ui.checkbox(
                &mut create.online,
                "Survives YouTube and other sites that compress videos",
            );
            if create.online || create.style == Style::Stealth {
                ui.checkbox(
                    &mut create.h264,
                    "Also plays on iPhones and in QuickTime (about twice as large)",
                );
            }
            if create.h264 && create.style == Style::Stealth {
                ui.add_enabled(
                    !create.robust && !create.online,
                    egui::Checkbox::new(
                        &mut create.gaps,
                        "Smaller again, but the pattern flickers",
                    ),
                );
            }
            if create.online {
                hint(
                    ui,
                    match create.style {
                        Style::Compact => {
                            "For small files: every MB takes about half a minute of video and 2.5 MB."
                        }
                        Style::Stealth => {
                            "For small files: every MB takes about 50 seconds of 1080p video and 4 MB. The background moves about 2 times per second."
                        }
                    },
                );
                let size = create
                    .input
                    .as_deref()
                    .and_then(|path| path.metadata().ok());
                let plain = create.style == Style::Compact;
                let estimate =
                    size.and_then(|size| online_estimate(size.len(), plain, create.h264));
                match estimate {
                    Some((text, true)) => {
                        ui.label(RichText::new(text).small().color(DANGER));
                    }
                    Some((text, false)) => hint(ui, &text),
                    None => {}
                }
            }
        });
        // The other videos are always both the smallest and the fastest.
        if create.style == Style::Stealth && create.h264 {
            card(ui, "Optimise for", |ui| {
                choices(
                    ui,
                    &mut create.goal,
                    &[
                        (Goal::Smallest, "Smallest video"),
                        (Goal::Balanced, "Balanced"),
                        (Goal::Fastest, "Fastest"),
                    ],
                );
                hint(
                    ui,
                    if create.online {
                        "Fastest saves some time and gives a larger video."
                    } else {
                        "file2video measures what works best on this computer and remembers the result."
                    },
                );
            });
        }
        card(ui, "Password (optional)", |ui| {
            password_field(
                ui,
                &mut create.password,
                &mut create.show_password,
                "No password",
            );
            hint(
                ui,
                if create.password.is_empty() {
                    "Without a password, anyone with the video can restore your file."
                } else {
                    "Your file is encrypted. It cannot be restored without this password."
                },
            );
        });
        if create.input.is_some() {
            card(ui, "Save as", |ui| {
                if location(ui, create.output.as_deref(), "") {
                    open = Some(Field::Output);
                }
            });
        }
        open
    }

    fn restore_form(&mut self, ui: &mut egui::Ui) -> Option<Field> {
        let restore = &mut self.restore;
        let mut open = None;
        card(ui, "Video made with file2video", |ui| {
            if file_area(ui, restore.video.as_deref(), "Drop the video here") {
                open = Some(Field::Video);
            }
            hint(
                ui,
                "Compact and stealth videos are recognised automatically.",
            );
        });
        card(ui, "Password", |ui| {
            password_field(
                ui,
                &mut restore.password,
                &mut restore.show_password,
                "Only if the video has one",
            );
        });
        if restore.video.is_some() {
            card(ui, "Restore to folder", |ui| {
                if location(ui, restore.folder.as_deref(), "") {
                    open = Some(Field::Folder);
                }
                hint(ui, "The file gets its original name back.");
            });
        }
        open
    }

    fn progress(&mut self, ui: &mut egui::Ui) {
        let Some(job) = &mut self.job else { return };
        let title = match self.tab {
            Tab::Create => "Creating your video",
            Tab::Restore => "Restoring your file",
        };
        card(ui, title, |ui| {
            let (fraction, text) = match job.stage() {
                Stage::Preparing(what) => (None, format!("{what}...")),
                Stage::Downloading { bytes } => (
                    None,
                    format!(
                        "Downloading FFmpeg, only needed once ({})...",
                        crate::video::size_text(*bytes)
                    ),
                ),
                Stage::Measuring { step, steps } => (
                    Some((*step as f32 - 0.5) / (*steps).max(1) as f32),
                    format!("Measuring what works best on this computer ({step} of {steps})..."),
                ),
                Stage::Working { fraction, left } => {
                    let left =
                        left.map_or(String::new(), |left| format!("  -  {}", time_text(left)));
                    (Some(*fraction), format!("{:.0}%{left}", fraction * 100.0))
                }
                Stage::Installing => (
                    None,
                    "Installing, this can take several minutes...".to_owned(),
                ),
                Stage::Finishing => (Some(1.0), "Finishing...".to_owned()),
                Stage::Cancelling => (None, "Cancelling and cleaning up...".to_owned()),
            };
            ui.add_space(4.0);
            match fraction {
                Some(fraction) => {
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .fill(ACCENT)
                            .desired_height(14.0),
                    );
                }
                None => {
                    ui.spinner();
                }
            }
            let running = crate::video::human_duration(job.running().as_secs());
            ui.label(format!("{text}  -  running for {running}"));
            let live = job.live().iter();
            table(
                ui,
                live.map(|(name, value)| (name.as_str(), value.as_str())),
            );
            ui.add_space(4.0);
            let busy = matches!(job.stage(), Stage::Cancelling | Stage::Installing);
            if ui.add_enabled(!busy, egui::Button::new("Cancel")).clicked() {
                job.cancel();
            }
        });
        cards(ui, job.details());
    }

    /// Shows how the job ended; true when the user is done with it.
    fn result(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(outcome) = &self.outcome else {
            return false;
        };
        let mut close = false;
        match outcome {
            Outcome::Done { path, .. } => card(ui, "", |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Done!").heading().color(SUCCESS));
                    ui.strong(name_of(path));
                    if let Ok(file) = std::fs::metadata(path) {
                        hint(ui, &crate::video::size_text(file.len()));
                    }
                    ui.add_space(6.0);
                    if ui
                        .add(primary("Show in folder").min_size(Vec2::new(200.0, 40.0)))
                        .clicked()
                    {
                        show_in_folder(path);
                    }
                    close = ui
                        .button(match self.tab {
                            Tab::Create => "Create another video",
                            Tab::Restore => "Restore another file",
                        })
                        .clicked();
                });
            }),
            Outcome::Cancelled => return true,
            Outcome::Failed { message, log, .. } => {
                let (title, text) = explain(message);
                card(ui, "", |ui| {
                    ui.label(RichText::new(title).heading().color(DANGER));
                    ui.label(text);
                    if !log.is_empty() {
                        ui.collapsing("Details", |ui| {
                            if ui.button("Copy").clicked() {
                                ui.ctx().copy_text(log.clone());
                            }
                            ui.add(egui::Label::new(RichText::new(log).monospace()).wrap());
                        });
                    }
                    ui.add_space(4.0);
                    close = ui.add(primary("Back")).clicked();
                });
            }
        }
        if let Outcome::Done { details, .. } | Outcome::Failed { details, .. } = outcome
            && !details.is_empty()
        {
            cards(ui, details);
            if ui.button("Copy all details").clicked() {
                ui.ctx().copy_text(as_text(details));
            }
        }
        if let Some(file) = self.log_file.as_ref().filter(|file| file.exists()) {
            card(ui, "Log file", |ui| {
                line(ui, |ui| {
                    if ui.button("Show in folder").clicked() {
                        show_in_folder(file);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(file.display().to_string()).truncate());
                    });
                });
            });
        }
        close
    }

    /// Passes on a question from the worker, such as installing a driver.
    fn permission(&mut self, ctx: &egui::Context) {
        let Some(job) = &mut self.job else { return };
        let Some(question) = job.question().cloned() else {
            return;
        };
        // Only a button answers this; a click next to it does not.
        egui::Modal::new(egui::Id::unique("permission")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.strong(&question.title);
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| ui.label(&question.detail));
            ui.horizontal(|ui| {
                if ui.add(primary("Install")).clicked() {
                    job.answer(true);
                }
                if ui.button("Not now").clicked() {
                    job.answer(false);
                }
            });
        });
    }

    fn close_question(&mut self, ctx: &egui::Context) {
        let response = egui::Modal::new(egui::Id::unique("close")).show(ctx, |ui| {
            ui.set_width(300.0);
            ui.strong("Stop and close?");
            ui.label("The current job is not finished yet and will be cancelled.");
            ui.horizontal(|ui| {
                if ui.add(primary("Stop and close")).clicked() {
                    self.closing = true;
                    if let Some(job) = &mut self.job {
                        job.cancel();
                    }
                    ui.close();
                }
                if ui.button("Keep going").clicked() {
                    ui.close();
                }
            });
        });
        if response.should_close() {
            self.confirm_close = false;
        }
    }
}

/// A title and advice for the errors people run into most.
fn explain(message: &str) -> (&'static str, String) {
    if message.contains(crate::PASSWORD_NEEDED) {
        return (
            "This video has a password",
            "Go back, type the password and try again.".to_owned(),
        );
    }
    if message.contains("authentication failed") {
        return (
            "Wrong password",
            "The password is not correct, or the video is damaged. Go back and try again."
                .to_owned(),
        );
    }
    if message.contains("not a stealth file2video video") {
        return (
            "No hidden file found",
            "This video was not made with file2video, or a site or app compressed it again and destroyed the data.".to_owned(),
        );
    }
    ("Something went wrong", message.to_owned())
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        SHOWN.store(true, Ordering::Relaxed);
        let ctx = ui.ctx().clone();
        if let Some((field, receiver)) = &self.dialog
            && let Ok(chosen) = receiver.try_recv()
        {
            let field = *field;
            self.dialog = None;
            if let Some(path) = chosen {
                self.choose(field, path);
            }
        }
        if let Some(job) = &mut self.job {
            // Also wakes up to stop a worker that ignores a cancellation.
            ctx.request_repaint_after(Duration::from_millis(500));
            if let Some(outcome) = job.poll() {
                self.job = None;
                self.confirm_close = false;
                self.outcome = match outcome {
                    Outcome::Cancelled => None,
                    outcome => Some(outcome),
                };
                if self.closing {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if self.job.is_some() && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = !self.closing;
        }
        let idle = self.job.is_none() && self.outcome.is_none();
        let dropped = ctx.input(|input| {
            let files = &input.raw.dropped_files;
            files.first().map(|file| file.path().to_owned())
        });
        if let Some(path) = dropped.filter(|_| idle) {
            self.dropped(path);
        }

        let margin = Margin::symmetric(20, 14);
        let panel = egui::Frame::new()
            .fill(ui.visuals().panel_fill)
            .inner_margin(margin);
        egui::Panel::top("header")
            .frame(panel)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("file2video");
                    hint(ui, "Turn any file into a video, and back.");
                });
                let before = self.tab;
                ui.add_enabled_ui(idle, |ui| {
                    choices(
                        ui,
                        &mut self.tab,
                        &[
                            (Tab::Create, "Create a video"),
                            (Tab::Restore, "Restore a file"),
                        ],
                    );
                });
                if self.tab != before {
                    self.notice = None;
                }
            });
        if idle {
            egui::Panel::bottom("action").frame(panel).show(ui, |ui| {
                if let Some(notice) = &self.notice {
                    ui.label(RichText::new(notice).color(DANGER));
                }
                ui.checkbox(&mut self.log, "Write a log file (for finding problems)")
                    .on_hover_text(format!(
                        "Saved as {} in the same folder as the result. Passwords are never logged.",
                        crate::log::FILE_NAME
                    ));
                let (label, missing) = match self.tab {
                    Tab::Create => ("Create video", self.create.missing()),
                    Tab::Restore => (
                        "Restore file",
                        self.restore
                            .video
                            .is_none()
                            .then_some("Choose a video first"),
                    ),
                };
                let button = primary(missing.unwrap_or(label));
                if wide(ui, 46.0, missing.is_none(), button).clicked() {
                    self.start(&ctx);
                }
            });
        }
        let mut open = None;
        egui::CentralPanel::default().frame(panel).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    if self.job.is_some() {
                        self.progress(ui);
                    } else if self.outcome.is_some() {
                        if self.result(ui) {
                            let done = matches!(self.outcome.take(), Some(Outcome::Done { .. }));
                            if done {
                                match self.tab {
                                    Tab::Create => {
                                        self.create.input = None;
                                        self.create.output = None;
                                    }
                                    Tab::Restore => self.restore.video = None,
                                }
                            }
                        }
                    } else {
                        open = match self.tab {
                            Tab::Create => self.create_form(ui),
                            Tab::Restore => self.restore_form(ui),
                        };
                    }
                });
        });
        if let Some(field) = open {
            self.open_dialog(field, &ctx, frame);
        }
        if self.confirm_close {
            self.close_question(&ctx);
        } else {
            self.permission(&ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_warns_before_making_a_very_long_video() {
        let (text, warn) = online_estimate(1_000_000, false, false).unwrap();
        assert!(!warn && text.contains("53s"), "{text}");
        let (text, warn) = online_estimate(1 << 30, false, false).unwrap();
        assert!(
            warn && text.contains("3h") && text.contains("without it"),
            "{text}"
        );
        let (text, warn) = online_estimate(8_000_000_000, false, false).unwrap();
        assert!(warn && text.contains("too long for YouTube"), "{text}");
    }
    use std::fs;

    fn app(dir: &Path) -> App {
        fs::write(dir.join("notes.txt"), "text").unwrap();
        fs::write(dir.join("game.mp4"), "video").unwrap();
        App::new("file2video".into(), None)
    }

    #[test]
    fn dropped_files_land_where_they_belong() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        app.dropped(dir.to_owned());
        assert!(app.notice.is_some() && app.create.input.is_none());
        app.dropped(dir.join("notes.txt"));
        assert!(app.notice.is_none());
        assert_eq!(app.create.output, Some(dir.join("notes.mp4")));
        app.create.style = Style::Stealth;
        assert!(app.create.missing().is_some());
        app.dropped(dir.join("game.mp4"));
        assert_eq!(app.create.input, Some(dir.join("notes.txt")));
        assert_eq!(app.create.background, Some(dir.join("game.mp4")));
        assert!(app.create.missing().is_none());
        // An existing file is never the default destination.
        app.dropped(dir.join("game.mp4"));
        assert_eq!(app.create.output, Some(dir.join("game (2).mp4")));

        let app = App::new("file2video".into(), Some(dir.join("game.mp4")));
        assert!(app.tab == Tab::Restore);
        assert_eq!(app.restore.folder.as_deref(), Some(dir));
    }

    #[test]
    fn arguments_are_accepted_by_the_command_line() {
        use clap::Parser;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        app.dropped(dir.join("notes.txt"));
        app.create.background = Some(dir.join("game.mp4"));
        for style in [Style::Compact, Style::Stealth] {
            for goal in [Goal::Smallest, Goal::Balanced, Goal::Fastest] {
                for (flag, online) in [(false, false), (true, false), (false, true), (true, true)] {
                    app.create.online = online;
                    app.create.style = style;
                    app.create.goal = goal;
                    app.create.robust = flag;
                    app.create.gaps = !flag;
                    app.create.h264 = goal == Goal::Fastest;
                    app.create.sound = flag;
                    app.create.password = Zeroizing::new(if flag { "secret" } else { "" }.into());
                    let arguments = app.create.arguments(&dir.join("calibration")).unwrap();
                    assert!(!arguments.contains(&"secret".into()));
                    assert_eq!(arguments.contains(&"--no-password".into()), !flag);
                    assert_eq!(arguments.contains(&"--online".into()), online);
                    let h264 = app.create.h264 && (online || style == Style::Stealth);
                    assert_eq!(arguments.contains(&"--h264".into()), h264);
                    let program = OsString::from("file2video");
                    crate::Cli::try_parse_from(std::iter::once(program).chain(arguments)).unwrap();
                }
            }
        }
        app.choose(Field::Video, dir.join("game.mp4"));
        let arguments = app.restore.arguments().unwrap();
        let program = OsString::from("file2video");
        crate::Cli::try_parse_from(std::iter::once(program).chain(arguments)).unwrap();
    }

    /// Draws the window and clicks on a label, as soon as it is there.
    #[cfg(unix)]
    fn click(app: &mut App, ctx: &egui::Context, label: &str) {
        style(ctx);
        let mut window = eframe::Frame::_new_kittest();
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Default::default(),
                    egui::vec2(620.0, 760.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut window));
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(clipped.shape.visual_bounding_rect().center())
                    }
                    _ => None,
                })
        };
        let mut pos = None;
        for _ in 0..500 {
            // The first frame with a new dialog only measures it.
            if pos.is_some() {
                pos = frame(vec![]);
                break;
            }
            pos = frame(vec![]);
            std::thread::sleep(Duration::from_millis(10));
        }
        let pos = pos.expect("the button is visible");
        frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_close_question_reacts_to_clicks() {
        let temp = tempfile::tempdir().unwrap();
        for (label, closing) in [("Stop and close", true), ("Keep going", false)] {
            let mut app = app(temp.path());
            app.confirm_close = true;
            let ctx = egui::Context::default();
            // Like the real worker, `cat` waits until its input is closed.
            app.job = Some(Job::start(Path::new("cat"), &[], "", &ctx).unwrap());
            click(&mut app, &ctx, label);
            assert_eq!(
                (app.confirm_close, app.closing),
                (false, closing),
                "{label}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_worker_gets_an_answer_to_its_question() {
        let temp = tempfile::tempdir().unwrap();
        let script = r#"read password; printf '@ask\tInstall it?\tDetails\n' >&2; read answer; echo "Error: $answer" >&2"#;
        for (label, answer) in [("Install", "yes"), ("Not now", "no")] {
            let mut app = app(temp.path());
            let ctx = egui::Context::default();
            let arguments = ["-c".into(), script.into()];
            app.job = Some(Job::start(Path::new("sh"), &arguments, "", &ctx).unwrap());
            click(&mut app, &ctx, label);
            let outcome = (0..500).find_map(|_| {
                std::thread::sleep(Duration::from_millis(10));
                app.outcome
                    .take()
                    .or_else(|| app.job.as_mut().and_then(Job::poll))
            });
            let Some(Outcome::Failed { message, .. }) = outcome else {
                panic!("the worker did not stop");
            };
            assert_eq!(message, answer);
        }
    }

    #[test]
    fn numbers_read_naturally() {
        assert_eq!(crate::video::size_text(12), "12 bytes");
        assert_eq!(crate::video::size_text(953 * 1024 * 1024), "953.0 MB");
        assert_eq!(time_text(Duration::from_secs(61)), "about 2 min left");
        assert_eq!(
            time_text(Duration::from_secs(3900)),
            "about 1 h 05 min left"
        );
    }
}
