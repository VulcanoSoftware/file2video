//! The window that opens when file2video starts without arguments, for
//! example with a double click. It only collects choices; the work happens in
//! a separate process (see `job.rs`).

mod finish;
mod forecast;
mod graph;
mod job;
mod places;
mod secret;
mod side;
mod theme;
mod tour;
mod tube;
mod viewer;

use crate::odysee;
use crate::online::{self, Header};
use crate::parts::{self, Split};
use crate::scenery::SCENES;
use crate::sites::{Browser, Site, Sites};
use crate::uploads::Fate;
use crate::video::{human_duration, size_text};
use crate::worker::Phase;
use crate::youtube::{self, Privacy, account};
use crate::{details, download, journal, preview, uploads, vk};
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Stroke, Vec2};
use forecast::Facts;
use graph::Graph;
use job::{Detail, Job, Outcome, Stage, Work};
use secret::Strength;
use side::{Computer, Side};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use theme::{Look, Settings};
use tour::Tour;
use tube::Tube;
use viewer::{Finder, Player, Reading, Viewer};
use zeroize::Zeroizing;

const DANGER: Color32 = Color32::from_rgb(214, 69, 65);
const SUCCESS: Color32 = Color32::from_rgb(46, 160, 97);
const VIDEO_EXTENSIONS: [&str; 7] = ["mp4", "mov", "mkv", "webm", "avi", "m4v", "ts"];

/// Time to change your mind.
const SHUT_DOWN_AFTER: Duration = Duration::from_secs(60);

static SHOWN: AtomicBool = AtomicBool::new(false);

/// Whether the window has been on the screen.
#[cfg(target_os = "linux")]
pub fn was_shown() -> bool {
    SHOWN.load(Ordering::Relaxed)
}

/// Opens the window and returns when it is closed. `file` is an optional file
/// to start with.
pub fn run(file: Option<PathBuf>) -> eframe::Result {
    // Something may be left after a crash.
    std::thread::spawn(crate::disk::tidy);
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
            let folder = download::cache_dir();
            let settings = Settings::load(&folder);
            settings.look.apply(&creation.egui_ctx);
            // Somebody who opens a file wants to do something with it first.
            let tour = (!settings.toured && file.is_none()).then(Tour::default);
            let mut app = App::new(std::env::current_exe()?, file);
            app.settings = settings;
            app.look_for_account();
            app.settings_folder = Some(folder);
            app.tour = tour;
            Ok(Box::new(app))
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
                (true, false) => theme::ACCENT,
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

fn accent(ui: &egui::Ui) -> Color32 {
    ui.visuals().selection.bg_fill
}

fn outline(ui: &egui::Ui) -> Color32 {
    ui.visuals().window_stroke.color
}

fn card<R>(ui: &mut egui::Ui, title: &str, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let marked = tour::marks(ui, title).filter(|_| !title.is_empty());
    let stroke = match marked {
        Some(_) => Stroke::new(3.0, accent(ui)),
        None => Stroke::new(1.0, outline(ui)),
    };
    let shown = egui::Frame::new()
        .fill(ui.visuals().window_fill)
        .stroke(stroke)
        .corner_radius(12)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(title);
            contents(ui)
        });
    if marked == Some(true) {
        shown.response.scroll_to_me(Some(Align::Min));
    }
    shown.inner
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

fn danger(text: &str) -> RichText {
    RichText::new(text).color(DANGER)
}

fn primary<'a>(ui: &egui::Ui, text: &'a str) -> egui::Button<'a> {
    let color = ui.visuals().selection.stroke.color;
    egui::Button::new(RichText::new(text).size(16.0).strong().color(color))
        .fill(accent(ui))
        .corner_radius(10)
}

/// Equally wide buttons of which one is chosen.
fn choices<T: Copy + PartialEq>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) {
    ui.columns(options.len(), |columns| {
        for (ui, (option, label)) in columns.iter_mut().zip(options) {
            let selected = value == option;
            let mut text = RichText::new(*label);
            if selected {
                text = text.color(ui.visuals().selection.stroke.color);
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
    let scene = path.and_then(crate::scenery::named);
    let (title, detail) = match path {
        Some(path) if scene.is_some() => (
            scene_title(path).to_owned(),
            "made by file2video  -  click to choose your own".to_owned(),
        ),
        Some(path) => (
            name_of(path),
            match std::fs::metadata(path) {
                Ok(file) if file.is_dir() => "a folder  -  click to change".to_owned(),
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
    let color = if active { accent(ui) } else { outline(ui) };
    let painter = ui.painter_at(rect);
    let inner = rect.shrink(1.0);
    if path.is_some() || active {
        painter.rect_filled(inner, 10.0, accent(ui).gamma_multiply(0.10));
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

/// The name of a background that comes with the program.
fn scene_title(path: &Path) -> &'static str {
    let mut all = SCENES.iter();
    let found = all.find(|(_, name, _)| path == Path::new(name));
    found.map_or("", |(_, _, title)| title)
}

/// Buttons for the backgrounds that come with the program.
fn scenes(ui: &mut egui::Ui, background: &mut Option<PathBuf>) {
    ui.horizontal(|ui| {
        ui.label("Or use:");
        for (_, name, title) in SCENES {
            let chosen = background.as_deref() == Some(Path::new(name));
            if ui.add(egui::Button::new(title).selected(chosen)).clicked() {
                *background = Some(name.into());
            }
        }
    });
}

/// Moves the file at `from` to the place of the one at `to`.
fn reorder<T>(files: &mut Vec<T>, from: usize, to: usize) {
    if from < files.len() && to < files.len() {
        let file = files.remove(from);
        files.insert(to, file);
    }
}

/// Six dots to drag a file by. The arrow keys move it too. Returns the new
/// place.
fn handle(ui: &mut egui::Ui, index: usize, path: &Path) -> Option<usize> {
    let sense = egui::Sense::click_and_drag();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(18.0, 26.0), egui::Sense::hover());
    // The focus follows the file.
    let response = ui.interact(rect, egui::Id::unique(("queue", path)), sense);
    response.widget_info(|| {
        let text = format!("Move {}", name_of(path));
        egui::WidgetInfo::labeled(egui::Role::Button, true, text)
    });
    let color = if response.hovered() || response.has_focus() {
        accent(ui)
    } else {
        ui.visuals().weak_text_color()
    };
    for x in [-3.0, 3.0] {
        for y in [-6.0, 0.0, 6.0] {
            let at = rect.center() + Vec2::new(x, y);
            ui.painter().circle_filled(at, 1.6, color);
        }
    }
    if response.drag_started() {
        response.request_focus();
    }
    response.dnd_set_drag_payload(index);
    let mut to = None;
    if response.has_focus() {
        let arrows = egui::EventFilter {
            vertical_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, arrows));
        ui.input(|input| {
            if input.key_pressed(egui::Key::ArrowUp) {
                to = index.checked_sub(1);
            } else if input.key_pressed(egui::Key::ArrowDown) {
                to = Some(index + 1);
            }
        });
    }
    response
        .on_hover_cursor(egui::CursorIcon::Grab)
        .on_hover_text("Drag this to change the order, or use the arrow keys.");
    to
}

/// All files when there are several, each with a button to leave it out. They
/// can be dragged, unless the order does not matter. Returns whether another
/// file is the first one now.
fn queue(
    ui: &mut egui::Ui,
    first: &mut Option<PathBuf>,
    more: &mut Vec<PathBuf>,
    ordered: bool,
    about: &str,
) -> bool {
    if more.is_empty() {
        return false;
    }
    let mut files: Vec<PathBuf> = first.iter().chain(more.iter()).cloned().collect();
    let mut remove = None;
    let mut change = None;
    egui::ScrollArea::vertical()
        .id_salt("queue")
        .max_height(180.0)
        .show(ui, |ui| {
            for (index, path) in files.iter().enumerate() {
                let row = ui.scope(|ui| {
                    line(ui, |ui| {
                        if ui.button("Remove").clicked() {
                            remove = Some(index);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            if ordered {
                                let to = handle(ui, index, path);
                                change = change.or(to.map(|to| (index, to)));
                            }
                            ui.weak(format!("{}.", index + 1));
                            ui.add(egui::Label::new(name_of(path)).truncate());
                        });
                    });
                });
                // Not a widget of its own, or the button would not work.
                let id = ui.scope_id().with(("row", index));
                let row = ui.interact(row.response.rect, id, egui::Sense::hover());
                if let Some(from) = row.dnd_hover_payload::<usize>() {
                    let rect = row.rect;
                    let y = if *from < index {
                        rect.bottom()
                    } else {
                        rect.top()
                    };
                    let mark = Stroke::new(3.0, accent(ui));
                    ui.painter().hline(rect.x_range(), y, mark);
                }
                if let Some(from) = row.dnd_release_payload::<usize>() {
                    change = Some((*from, index));
                }
            }
        });
    hint(ui, about);
    match (remove, change) {
        (Some(index), _) => {
            files.remove(index);
        }
        (None, Some((from, to))) => reorder(&mut files, from, to),
        (None, None) => return false,
    }
    let before = first.take();
    *more = files.split_off(files.len().min(1));
    *first = files.pop();
    *first != before
}

fn own_color(ui: &mut egui::Ui, color: &mut Color32) {
    let mut parts = [color.r(), color.g(), color.b()];
    if ui.color_edit_button_srgb(&mut parts).changed() {
        *color = Color32::from_rgb(parts[0], parts[1], parts[2]);
    }
}

/// A round button for one colour.
fn swatch(ui: &mut egui::Ui, chosen: &mut Color32, color: Color32, name: &str) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::click());
    let selected = *chosen == color;
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, name));
    let painter = ui.painter();
    if selected || response.hovered() || response.has_focus() {
        let ring = Stroke::new(2.0, ui.visuals().text_color());
        painter.circle_stroke(rect.center(), 12.0, ring);
    }
    painter.circle_filled(rect.center(), 9.0, color);
    if response.on_hover_text(name).clicked() {
        *chosen = color;
    }
}

fn split_text(split: Option<Split>) -> String {
    match split {
        None => "one video".to_owned(),
        Some(Split::Sites(sites)) => format!("videos that {} accepts", sites.names()),
        Some(Split::Size(size)) => format!("videos with {} each", size_text(size)),
    }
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

/// How far a job is, and what it is doing.
fn stage_text(job: &Job) -> (Option<f32>, String) {
    match job.stage() {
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
            let left = left.map_or(String::new(), |left| format!("  -  {}", time_text(left)));
            (Some(*fraction), format!("{:.0}%{left}", fraction * 100.0))
        }
        Stage::Waiting(wait) => match wait.usual {
            None => (None, "Waiting for YouTube".to_owned()),
            Some(usual) => match usual.checked_sub(wait.passed) {
                None => (
                    None,
                    "Longer than usual, so it can be ready any moment".to_owned(),
                ),
                Some(left) => (
                    Some(wait.passed.as_secs_f32() / usual.as_secs_f32()),
                    format!("{} (an estimate)", time_text(left)),
                ),
            },
        },
        Stage::Installing => (
            None,
            "Installing, this can take several minutes...".to_owned(),
        ),
        Stage::Finishing => (Some(1.0), "Finishing...".to_owned()),
        Stage::Cancelling => (None, "Cancelling and cleaning up...".to_owned()),
    }
}

/// The title above an upload.
fn uploading(names: impl std::fmt::Display) -> String {
    format!("Uploading to {names}")
}

/// The numbers and the graph of a part of a job. When it is `over`, only what
/// is still true.
fn numbers(ui: &mut egui::Ui, work: &Work, over: bool) {
    let rows = work.rows.iter();
    let rows = rows.filter(|(name, _)| !over || !name.ends_with(details::NOW));
    table(
        ui,
        rows.map(|(name, value)| (name.as_str(), value.as_str())),
    );
    if work.graph.is_ready() {
        ui.add_space(6.0);
        work.graph.show(ui);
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

pub fn is_video(path: &Path) -> bool {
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
    {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new("explorer");
        command.raw_arg(format!("/select,\"{}\"", path.display()));
        run_alone(command);
    }
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("open");
        command.arg("-R").arg(path);
        run_alone(command);
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    open_with_system(path.parent().unwrap_or(path));
}

/// Opens a file with the program that the user chose for it.
fn open_with_system(path: &Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut command = Command::new(program);
    command.arg(path);
    run_alone(command);
}

fn run_alone(mut command: Command) {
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

/// What the worker is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Task {
    Create,
    Restore,
    /// Restore without writing the file.
    Check,
    /// Show the files until somebody closes them.
    Open,
    /// Tell what is in a video.
    Describe,
    /// Put more files in a video.
    Add,
    /// Log in at YouTube.
    Connect,
    Disconnect,
    /// Log in at another website.
    ConnectTo(Site),
    DisconnectFrom(Site),
    /// Send videos to a website that are ready.
    Upload,
}

/// How a file from the queue ended.
struct Finished {
    name: String,
    /// The files that went into it.
    sources: Vec<PathBuf>,
    problem: Option<String>,
}

/// The file a dialog is choosing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Field {
    Input,
    /// More files for the queue.
    AddInput,
    AddFolder,
    AddVideo,
    /// More files for a video that exists.
    PackFiles,
    PackFolder,
    /// The background of that video.
    PackBackground,
    Background,
    Output,
    Video,
    Folder,
    /// Who this program is at Google.
    Client,
    /// Videos to send to a website.
    Upload,
}

struct Create {
    input: Option<PathBuf>,
    /// The files after this one.
    waiting: Vec<PathBuf>,
    /// All files go into one video.
    together: bool,
    style: Style,
    background: Option<PathBuf>,
    intensity: u8,
    robust: bool,
    /// Survive websites such as YouTube.
    online: bool,
    /// Who can see the video on YouTube, if it goes there.
    upload: Option<Privacy>,
    /// The other websites that the video is for.
    others: Sites,
    /// Those that this program uploads it to, and where everybody can see it.
    sends: Sites,
    public: Sites,
    /// Leave some frames without data.
    gaps: bool,
    /// Plays on more devices.
    h264: bool,
    sound: bool,
    goal: Goal,
    password: Zeroizing<String>,
    show_password: bool,
    /// The last password that was judged, because that takes a while.
    judged: Option<(Zeroizing<String>, Strength)>,
    split: Option<Split>,
    /// Read the video back afterwards.
    verify: bool,
    /// Show what the hidden pattern looks like.
    example: bool,
    output: Option<PathBuf>,
    /// An earlier job for this file.
    unfinished: Option<parts::Unfinished>,
    /// What to do when some of its videos are gone.
    lost: Option<parts::Fate>,
    /// An earlier job left a part of this video.
    partial: bool,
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
    /// The kinds of videos that take about the same time per byte.
    fn kind(&self) -> String {
        let mut kind = match (self.style, self.online, self.robust) {
            (Style::Compact, true, _) => "online-grey",
            (Style::Compact, false, _) => "compact",
            (Style::Stealth, true, _) => "online-stealth",
            (Style::Stealth, false, true) => "stealth-robust",
            (Style::Stealth, false, false) => "stealth",
        }
        .to_owned();
        if self.h264 && kind != "compact" {
            kind.push_str("-h264");
        }
        if self.verify {
            kind.push_str("-verify");
        }
        kind
    }

    /// Whether several files go into one video.
    fn is_package(&self) -> bool {
        self.together && !self.waiting.is_empty()
    }

    /// Everything that the next video gets.
    fn inputs(&self) -> impl Iterator<Item = &PathBuf> {
        let more = if self.together {
            &self.waiting[..]
        } else {
            &[]
        };
        self.input.iter().chain(more)
    }

    /// Prepares for another first file.
    fn start_with(&mut self) {
        // The split of another file that was not finished.
        if self.unfinished.take().is_some() {
            self.split = None;
        }
        self.name_output();
    }

    /// Chooses the usual name for the video.
    fn name_output(&mut self) {
        let Some(input) = &self.input else { return };
        self.output = Some(if self.is_package() {
            input.with_file_name("files.mp4")
        } else if input.is_dir() {
            input.with_file_name(format!("{}.mp4", name_of(input)))
        } else {
            input.with_extension("mp4")
        });
        self.find_output();
    }

    /// Forgets an earlier job for this video.
    fn start_over(&mut self) {
        let Some(output) = &self.output else { return };
        let journal = journal::path_for(output);
        let stays = std::fs::remove_file(&journal).is_err() && journal.exists();
        if self.unfinished.is_some() || stays {
            let stem = output.file_stem().unwrap_or_default().to_string_lossy();
            self.output = Some(output.with_file_name(format!("{stem} (new).mp4")));
        }
        self.find_output();
    }

    /// Chooses a name that is free, and looks for an earlier job.
    fn find_output(&mut self) {
        self.unfinished = None;
        self.lost = None;
        self.partial = false;
        let Some(output) = &self.output else { return };
        let input = self.input.as_deref().filter(|_| !self.is_package());
        if self.input.is_some()
            && let Some(unfinished) = parts::unfinished(input, output)
        {
            self.split = Some(unfinished.split);
            self.unfinished = Some(unfinished);
            return;
        }
        self.output = Some(match self.split {
            Some(_) => parts::free_output(output),
            None => crate::free_path(output),
        });
        let output = self.output.as_deref();
        self.partial = output.is_some_and(|output| journal::path_for(output).exists());
    }

    /// What the worker needs to draw an example.
    fn example_arguments(&self, output: &Path, calibration: &Path) -> Option<Vec<OsString>> {
        let background = self.background.as_ref()?;
        let example = Create {
            // Not used, but there has to be one.
            input: Some(self.input.as_ref().unwrap_or(background).clone()),
            waiting: Vec::new(),
            together: false,
            background: Some(background.clone()),
            password: Zeroizing::default(),
            judged: None,
            split: None,
            unfinished: None,
            verify: false,
            upload: None,
            others: Sites::default(),
            sends: Sites::default(),
            public: Sites::default(),
            output: Some(output.to_owned()),
            ..*self
        };
        let mut arguments = example.arguments(calibration)?;
        // Nobody would understand a question about it.
        arguments.extend(["--preview".into(), "--no-download".into()]);
        Some(arguments)
    }

    /// Asks what happened to videos of an earlier job that are gone. This is
    /// next to the button, because it does not work without an answer.
    fn ask_about_lost(&mut self, ui: &mut egui::Ui) {
        let gone = self.unfinished.as_ref().map_or(0, |job| job.gone.len());
        if gone == 0 {
            return;
        }
        ui.label(
            RichText::new(format!(
                "Videos that were made earlier and are not in their place any more: {gone}. Your file cannot be restored without them."
            ))
            .color(DANGER),
        );
        ui.horizontal(|ui| {
            for (choice, name) in [
                (parts::Fate::Moved, "I moved them"),
                (parts::Fate::Again, "Make them again"),
            ] {
                ui.radio_value(&mut self.lost, Some(choice), name);
            }
        });
    }

    /// What still has to be chosen, or `None` when the video can be made.
    fn missing(&self) -> Option<&'static str> {
        if self.input.is_none() {
            Some("Choose a file first")
        } else if self.style == Style::Stealth && self.background.is_none() {
            Some("Choose a background video first")
        } else if self.lost.is_none()
            && self
                .unfinished
                .as_ref()
                .is_some_and(|job| !job.gone.is_empty())
        {
            Some("Say what happened to the videos that are gone")
        } else {
            None
        }
    }

    fn arguments(&self, calibration: &Path) -> Option<Vec<OsString>> {
        let output = self.output.as_ref().filter(|_| self.input.is_some())?;
        let goal = match self.goal {
            Goal::Smallest => "smallest",
            Goal::Balanced => "balanced",
            Goal::Fastest => "fastest",
        };
        let mut arguments: Vec<OsString> = vec!["encode".into()];
        arguments.extend(self.inputs().map(OsString::from));
        arguments.extend([
            output.into(),
            "--optimise".into(),
            goal.into(),
            "--calibration".into(),
            calibration.into(),
        ]);
        if self.password.is_empty() {
            arguments.push("--no-password".into());
        }
        if let Some(split) = &self.split {
            arguments.extend(["--split".into(), split.to_string().into()]);
            if let (Some(fate), Some(earlier)) = (self.lost, &self.unfinished) {
                // Another one can disappear after the answer.
                let answer = parts::Missing::new(fate, earlier);
                arguments.extend(["--missing".into(), answer.to_string().into()]);
            }
        }
        if self.verify {
            arguments.push("--verify".into());
        }
        if self.online {
            arguments.push("--online".into());
        }
        if let Some(privacy) = self.upload {
            arguments.push(format!("--youtube={privacy}").into());
        }
        for site in self.others.iter() {
            arguments.push(match self.sends.contains(site) {
                // Everybody can see those.
                true if site == Site::Rumble => "--rumble".into(),
                true => format!("--{site}={}", self.visible(site)).into(),
                false => format!("--site={site}").into(),
            });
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
    /// More videos: parts of the same file, or of others.
    more: Vec<PathBuf>,
    /// Links to videos on websites.
    links: String,
    /// The browser with a login for those.
    login: Option<Browser>,
    /// The files to restore, for the next job; empty means all.
    only: Vec<String>,
    /// The files to put in the video, for the next job.
    extra: Vec<PathBuf>,
    /// What a stealth video hides its files in.
    background: Option<PathBuf>,
    folder: Option<PathBuf>,
    password: Zeroizing<String>,
    show_password: bool,
}

impl Restore {
    fn arguments(&self, task: Task) -> Option<Vec<OsString>> {
        if task == Task::Add {
            let mut arguments: Vec<OsString> = vec!["encode".into(), "--add".into()];
            if self.password.is_empty() {
                arguments.push("--no-password".into());
            }
            if let Some(background) = &self.background {
                arguments.push("--stealth".into());
                arguments.push(background.into());
            }
            arguments.extend(self.extra.iter().map(OsString::from));
            arguments.push(self.video.as_ref()?.into());
            return Some(arguments);
        }
        let command = match task {
            Task::Check => "verify",
            Task::Open => "open",
            Task::Describe => "info",
            _ => "decode",
        };
        let mut arguments: Vec<OsString> = vec![command.into()];
        arguments.extend(self.video.iter().map(OsString::from));
        if task != Task::Describe {
            arguments.extend(self.more.iter().map(OsString::from));
            arguments.extend(tube::links(&self.links).map(OsString::from));
            let login = self.login.filter(|_| !self.links.trim().is_empty());
            arguments.extend(login.map(|browser| format!("--login-from={browser}").into()));
        }
        if arguments.len() == 1 {
            return None;
        }
        if task == Task::Restore {
            arguments.push(self.folder.as_ref()?.into());
            arguments.push("--restore-name".into());
            let only = self.only.iter();
            arguments.extend(only.map(|path| format!("--only={path}").into()));
        }
        Some(arguments)
    }
}

/// The files in a video with several files, and which of them are wanted.
#[derive(Default)]
struct Contents {
    picked: BTreeSet<usize>,
    filter: String,
    /// The file, when the video has only one.
    single: Option<(String, u64)>,
    viewer: Viewer,
    finder: Finder,
}

/// Buttons to put more files in the video.
fn more_files(ui: &mut egui::Ui, background: &mut Option<PathBuf>, hidden: bool) -> Option<Field> {
    let mut open = None;
    card(ui, "Put more files in this video", |ui| {
        if hidden {
            if location(ui, background.as_deref(), "Choose a background video") {
                open = Some(Field::PackBackground);
            }
            scenes(ui, background);
        }
        ui.horizontal(|ui| {
            let ready = !hidden || background.is_some();
            for (text, field) in [
                ("Add files to it...", Field::PackFiles),
                ("Add a folder to it...", Field::PackFolder),
            ] {
                if ui.add_enabled(ready, egui::Button::new(text)).clicked() {
                    open = Some(field);
                }
            }
        });
        hint(
            ui,
            "This makes the video again with everything in it, and checks that. Only then the old video goes away.",
        );
    });
    open
}

/// A command cannot be longer than this on Windows.
const LONGEST_CHOICE: usize = 20_000;

/// The shortest way to say which files are wanted: whole folders where
/// possible. Nothing means everything.
fn choice(files: &[(String, u64)], picked: &BTreeSet<usize>) -> Vec<String> {
    if picked.len() == files.len() {
        return Vec::new();
    }
    if let (Some(&only), 1) = (picked.first(), picked.len()) {
        return vec![files[only].0.clone()];
    }
    let folders = |path: &str| -> Vec<String> {
        let ends = path.match_indices('/').map(|(at, _)| at);
        ends.map(|end| path[..end].to_owned()).collect()
    };
    let mut missing = BTreeMap::new();
    for (index, (path, _)) in files.iter().enumerate() {
        for folder in folders(path) {
            *missing.entry(folder).or_insert(0) += u32::from(!picked.contains(&index));
        }
    }
    let chosen: BTreeSet<String> = picked
        .iter()
        .map(|&index| {
            let path = &files[index].0;
            let whole = folders(path)
                .into_iter()
                .find(|folder| missing[folder] == 0);
            whole.unwrap_or_else(|| path.clone())
        })
        .collect();
    chosen.into_iter().collect()
}

impl Contents {
    /// Shows the files; returns what to restore after a click.
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        files: &[(String, u64)],
        reading: &Reading,
    ) -> Option<Vec<String>> {
        let mut chosen = None;
        card(ui, "Files in this video", |ui| {
            line(ui, |ui| {
                let ready = !self.filter.trim().is_empty();
                let button = ui
                    .add_enabled(ready, egui::Button::new("Search in the files"))
                    .on_hover_text("Finds the text inside the files too, if they are plain text.");
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Search")
                        .margin(Margin::symmetric(10, 7))
                        .desired_width(f32::INFINITY),
                );
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if button.clicked() || ready && enter {
                    self.finder.start(reading, self.filter.trim(), ui.ctx());
                }
            });
            let search = self.filter.to_lowercase();
            let shown: Vec<usize> = (0..files.len())
                .filter(|&index| {
                    search.is_empty() || files[index].0.to_lowercase().contains(&search)
                })
                .collect();
            egui::ScrollArea::vertical()
                .id_salt("contents")
                .max_height(260.0)
                .show_rows(ui, 34.0, shown.len(), |ui, rows| {
                    for &index in &shown[rows] {
                        let (path, size) = &files[index];
                        let mut picked = self.picked.contains(&index);
                        line(ui, |ui| {
                            if ui.button("Look").clicked() {
                                self.viewer.open(index);
                            }
                            ui.weak(size_text(*size));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.checkbox(&mut picked, "");
                                ui.add(egui::Label::new(path).truncate());
                            });
                        });
                        if picked {
                            self.picked.insert(index);
                        } else {
                            self.picked.remove(&index);
                        }
                    }
                });
            if let Some(path) = self.finder.show(ui) {
                let index = files.iter().position(|(name, _)| *name == path);
                self.viewer.open(index.unwrap_or(0));
            }
            let only = choice(files, &self.picked);
            let long = only.iter().map(|path| path.len() + 12).sum::<usize>() > LONGEST_CHOICE;
            let (text, ready) = match self.picked.len() {
                0 => ("Pick the files that you want back".to_owned(), false),
                1 => ("Restore this file".to_owned(), true),
                count => (format!("Restore these {count} files"), !long),
            };
            if wide(ui, 40.0, ready, primary(ui, &text)).clicked() {
                chosen = Some(only);
            }
            hint(
                ui,
                if long {
                    "These are too many separate files. Pick whole folders, or restore everything."
                } else {
                    "The whole video is still read, to check that nothing in it was changed."
                },
            );
        });
        self.viewer.show(reading, files, ui.ctx());
        chosen
    }

    /// For a video with one file.
    fn show_single(&mut self, ui: &mut egui::Ui, reading: &Reading) {
        let Some(file) = &self.single else { return };
        card(ui, "File in this video", |ui| {
            line(ui, |ui| {
                if ui.button("Look").clicked() {
                    self.viewer.open(0);
                }
                ui.weak(size_text(file.1));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(&file.0).truncate());
                });
            });
        });
        self.viewer
            .show(reading, std::slice::from_ref(file), ui.ctx());
    }
}

/// A picture of the hidden pattern, which follows the choices.
#[derive(Default)]
struct Example {
    /// The choices of the user, and since when.
    wanted: Option<(Vec<OsString>, Instant)>,
    /// The choices of the picture that is there or being made.
    started: Vec<OsString>,
    job: Option<(Job, PathBuf)>,
    folder: Option<tempfile::TempDir>,
    count: u32,
    /// They follow each other like in the video.
    pictures: Vec<egui::TextureHandle>,
    /// Only show the first one.
    still: bool,
    problem: Option<String>,
}

impl Example {
    /// Makes a new picture some time after the last change.
    fn follow(&mut self, program: &Path, create: &Create, ctx: &egui::Context) {
        const PATIENCE: Duration = Duration::from_millis(250);
        let calibration = download::cache_dir().join(crate::calibrate::FILE_NAME);
        // The place of the picture is different every time.
        let Some(choices) = create.example_arguments(Path::new("example"), &calibration) else {
            return;
        };
        let since = match &self.wanted {
            Some((wanted, since)) if *wanted == choices => *since,
            _ => {
                let now = Instant::now();
                self.wanted = Some((choices.clone(), now));
                now
            }
        };
        if self.started != choices {
            if since.elapsed() < PATIENCE {
                ctx.request_repaint_after(PATIENCE);
            } else {
                self.started = choices;
                self.problem = self.start(program, create, &calibration, ctx).err();
            }
        }
        if let Some((job, path)) = &mut self.job {
            ctx.request_repaint_after(Duration::from_millis(200));
            let Some(outcome) = job.poll() else { return };
            let path = std::mem::take(path);
            self.job = None;
            let data = std::fs::read(&path).unwrap_or_default();
            let _ = std::fs::remove_file(path);
            match (outcome, preview::read(&data)) {
                (Outcome::Done { .. }, Some((size, pictures))) => {
                    let options = egui::TextureOptions::NEAREST;
                    self.pictures = pictures
                        .into_iter()
                        .map(|pixels| {
                            let image = egui::ColorImage::from_rgb(size, pixels);
                            ctx.load_texture("example", image, options)
                        })
                        .collect();
                }
                (Outcome::Failed { message, .. }, _) => self.problem = Some(message),
                _ => self.problem = Some("there is no picture".to_owned()),
            }
        }
    }

    fn start(
        &mut self,
        program: &Path,
        create: &Create,
        calibration: &Path,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        self.job = None;
        let folder = match &self.folder {
            Some(folder) => folder,
            None => {
                let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
                self.folder.insert(folder)
            }
        };
        self.count += 1;
        let path = folder.path().join(format!("{}.ppm", self.count));
        let arguments = create
            .example_arguments(&path, calibration)
            .unwrap_or_default();
        let job = Job::start(program, &arguments, None, ctx).map_err(|error| error.to_string())?;
        self.job = Some((job, path));
        Ok(())
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        let number = match self.pictures.len() {
            0 => 0,
            _ if self.still => 0,
            count => {
                let time = ui.input(|input| input.time);
                let next = Duration::from_secs_f64(1.0 / preview::RATE as f64);
                ui.ctx().request_repaint_after(next);
                (time * preview::RATE as f64) as usize % count
            }
        };
        if let Some(problem) = &self.problem {
            ui.label(RichText::new(problem).small().color(DANGER));
        } else if let Some(picture) = self.pictures.get(number) {
            let size = picture.resolution_vec2();
            let scale = (ui.available_width() / size.x).min(1.0);
            let image = egui::Image::new(picture).fit_to_exact_size(size * scale);
            let image = match self.job.is_some() {
                true => image.tint(Color32::GRAY),
                false => image,
            };
            ui.add(image);
            hint(
                ui,
                "A piece of the background at its real size: left without your file, right with it.",
            );
            let mut moves = !self.still;
            ui.checkbox(&mut moves, "Let it move");
            self.still = !moves;
        } else {
            ui.horizontal(|ui| {
                ui.spinner();
                hint(ui, "Making an example...");
            });
        }
    }
}

struct App {
    program: PathBuf,
    settings: Settings,
    /// Tests remember nothing.
    settings_folder: Option<PathBuf>,
    tour: Option<Tour>,
    player: Option<Player>,
    /// Choosing the colours.
    painting: bool,
    tab: Tab,
    create: Create,
    restore: Restore,
    dialog: Option<(Field, Receiver<Option<Vec<PathBuf>>>)>,
    /// A problem with the last chosen file.
    notice: Option<String>,
    /// The link that was copied last, when somebody wants that instead of a
    /// browser that opens.
    copied: Option<String>,
    job: Option<Job>,
    /// More videos of the queue that are made at the same time.
    sides: Vec<Side>,
    /// Jobs that were cancelled next to the main one, until they stop. What
    /// they uploaded can still come.
    leaving: Vec<Job>,
    /// Whether the time of the job says nothing, because others worked too.
    crowded: bool,
    computer: Computer,
    task: Task,
    outcome: Option<Outcome>,
    /// The speed of the last job.
    graphs: Vec<(String, Graph)>,
    /// The files from the queue that were handled.
    finished: Vec<Finished>,
    /// The size of what goes into the video that is being made.
    size: Option<u64>,
    contents: Contents,
    tube: Tube,
    /// Somebody chose files from `contents` to restore.
    restore_picked: bool,
    /// What somebody wants to choose to put in the video.
    pack: Option<Field>,
    /// Leave most of the computer to other programs.
    gentle: bool,
    /// Turn the computer off when everything worked.
    shut_down: bool,
    /// When that happens.
    shut_down_at: Option<Instant>,
    shut_down_problem: Option<String>,
    /// Does that. Tests use something else.
    power_off: fn() -> Result<(), String>,
    /// Opens a folder. Tests use something else.
    show: fn(&Path),
    facts: Facts,
    example: Example,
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
            settings: Settings::default(),
            settings_folder: None,
            tour: None,
            painting: false,
            player: None,
            graphs: Vec::new(),
            tab: Tab::Create,
            create: Create {
                input: None,
                waiting: Vec::new(),
                together: false,
                style: Style::Compact,
                background: None,
                intensity: 40,
                robust: false,
                online: false,
                upload: None,
                others: Sites::default(),
                sends: Sites::default(),
                public: Sites::default(),
                gaps: false,
                h264: false,
                sound: true,
                goal: Goal::Balanced,
                password: Zeroizing::default(),
                show_password: false,
                judged: None,
                split: None,
                verify: false,
                example: false,
                output: None,
                unfinished: None,
                lost: None,
                partial: false,
            },
            restore: Restore {
                video: None,
                more: Vec::new(),
                links: String::new(),
                login: None,
                only: Vec::new(),
                extra: Vec::new(),
                background: None,
                folder: None,
                password: Zeroizing::default(),
                show_password: false,
            },
            dialog: None,
            notice: None,
            copied: None,
            job: None,
            sides: Vec::new(),
            leaving: Vec::new(),
            crowded: false,
            computer: Computer::this(),
            task: Task::Create,
            outcome: None,
            finished: Vec::new(),
            size: None,
            contents: Contents::default(),
            tube: Tube::default(),
            restore_picked: false,
            pack: None,
            gentle: false,
            shut_down: false,
            shut_down_at: None,
            shut_down_problem: None,
            power_off: finish::power_off,
            show: open_with_system,
            facts: Facts::new(&download::cache_dir()),
            example: Example::default(),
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
        let fits = match field {
            Field::Output | Field::Folder => true,
            Field::Input
            | Field::AddInput
            | Field::AddFolder
            | Field::PackFiles
            | Field::PackFolder => path.is_file() || path.is_dir(),
            Field::AddVideo
            | Field::Background
            | Field::PackBackground
            | Field::Video
            | Field::Client
            | Field::Upload => path.is_file(),
        };
        if !fits {
            self.notice = Some(format!("\"{}\" is not a file.", name_of(&path)));
            return;
        }
        if field == Field::Client && !account::is_client(&path) {
            self.notice = Some(format!(
                "\"{}\" is not the file from Google. Choose \"Desktop app\" there, and download the file again.",
                name_of(&path)
            ));
            return;
        }
        match field {
            Field::Input => {
                self.create.input = Some(path);
                self.create.start_with();
            }
            Field::AddInput | Field::AddFolder if self.create.input.is_none() => {
                self.choose(Field::Input, path)
            }
            Field::AddInput | Field::AddFolder => {
                let create = &mut self.create;
                if create.input.as_ref() != Some(&path) && !create.waiting.contains(&path) {
                    create.waiting.push(path);
                    if create.together && create.waiting.len() == 1 {
                        create.name_output();
                    }
                }
            }
            Field::AddVideo if self.restore.video.is_none() => self.choose(Field::Video, path),
            Field::AddVideo => {
                let restore = &mut self.restore;
                if restore.video.as_ref() != Some(&path) && !restore.more.contains(&path) {
                    restore.more.push(path);
                }
            }
            Field::PackFiles | Field::PackFolder => self.restore.extra.push(path),
            Field::PackBackground => self.restore.background = Some(path),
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
                self.create.output = Some(path);
                self.create.find_output();
            }
            Field::Video => {
                self.restore.folder = path.parent().map(Path::to_owned);
                self.restore.video = Some(path);
                self.restore.background = None;
            }
            Field::Folder => self.restore.folder = Some(path),
            Field::Client => self.tube.client = Some(path),
            Field::Upload => self.send_ready(self.create.targets(), vec![path]),
        }
    }

    /// Handles files that were dropped or chosen together. The first one takes
    /// the place of what was there.
    fn choose_all(&mut self, field: Field, paths: Vec<PathBuf>) {
        let more = match field {
            Field::Input => {
                self.create.waiting.clear();
                Field::AddInput
            }
            Field::Video => {
                self.restore.more.clear();
                Field::AddVideo
            }
            field => field,
        };
        let mut notice = None;
        for (index, path) in paths.into_iter().enumerate() {
            self.choose(if index == 0 { field } else { more }, path);
            notice = notice.or(self.notice.take());
        }
        self.notice = notice;
    }

    fn dropped_all(&mut self, mut paths: Vec<PathBuf>) {
        if self.tube.setup.is_some() {
            if !paths.is_empty() {
                self.choose(Field::Client, paths.remove(0));
            }
            return;
        }
        match paths.len() {
            0 => {}
            1 => self.dropped(paths.remove(0)),
            _ => self.choose_all(
                match self.tab {
                    Tab::Create => Field::Input,
                    Tab::Restore => Field::Video,
                },
                paths,
            ),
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
        self.choose_all(field, vec![path]);
    }

    fn open_dialog(&mut self, field: Field, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.dialog.is_some() {
            return;
        }
        let near = match field {
            Field::Input | Field::AddInput | Field::AddFolder => self.create.input.as_deref(),
            Field::Background => self.create.background.as_deref(),
            Field::Output => self.create.output.as_deref(),
            Field::Video | Field::AddVideo | Field::PackFiles | Field::PackFolder => {
                self.restore.video.as_deref()
            }
            Field::PackBackground => self
                .restore
                .background
                .as_deref()
                .or(self.create.background.as_deref()),
            Field::Upload => self.create.output.as_deref(),
            Field::Folder | Field::Client => None,
        };
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(frame);
        if let Some(folder) = near
            .and_then(Path::parent)
            .filter(|folder| !folder.as_os_str().is_empty())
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
            ($choice:expr) => {
                wait_for!($choice, |file: rfd::FileHandle| vec![
                    file.path().to_owned()
                ])
            };
            ($choice:expr, $paths:expr) => {{
                let choice = $choice;
                std::thread::spawn(move || {
                    let chosen = pollster::block_on(choice);
                    let _ = sender.send(chosen.map($paths));
                    ctx.request_repaint();
                });
            }};
        }
        let all = |files: Vec<rfd::FileHandle>| {
            let paths = files.iter().map(|file| file.path().to_owned());
            paths.collect::<Vec<_>>()
        };
        match field {
            Field::Input | Field::AddInput | Field::PackFiles => {
                wait_for!(dialog.set_title("Choose files").pick_files(), all)
            }
            Field::Background | Field::PackBackground => wait_for!(
                dialog
                    .set_title("Choose a background video")
                    .add_filter("Videos", &VIDEO_EXTENSIONS)
                    .pick_file()
            ),
            Field::Video | Field::AddVideo | Field::Upload => wait_for!(
                dialog
                    .set_title("Choose videos")
                    .add_filter("Videos", &["mp4", "mkv", "webm"])
                    .pick_files(),
                all
            ),
            Field::Client => wait_for!(
                dialog
                    .set_title("Choose the file from Google")
                    .add_filter("JSON", &["json"])
                    .pick_file()
            ),
            Field::Folder | Field::AddFolder | Field::PackFolder => {
                wait_for!(dialog.set_title("Choose a folder").pick_folder())
            }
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

    /// Everything is ready: shows how it ended, also to somebody who does
    /// something else.
    fn settle(&mut self, outcome: Outcome, ctx: &egui::Context) {
        let failed = self.finished.iter().any(|file| file.problem.is_some());
        let worked = matches!(outcome, Outcome::Done { .. }) && !failed;
        self.outcome = Some(outcome);
        if self.task == Task::Describe {
            return;
        }
        if ctx.input(|input| input.viewport().focused) == Some(false) {
            let attention = egui::UserAttentionType::Informational;
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(attention));
            finish::notify(match (worked, self.task) {
                (false, _) => "Something did not work. Open the window to see what.",
                (true, Task::Create | Task::Add) => "Your video is ready.",
                (true, Task::Check) => "The video is healthy.",
                (true, Task::Upload) => "Your video is uploaded.",
                (true, _) => "Your file is restored.",
            });
        }
        // After a problem somebody may want to try something else.
        if std::mem::take(&mut self.shut_down) && worked && !self.closing {
            self.shut_down_at = Some(Instant::now() + SHUT_DOWN_AFTER);
        }
    }

    /// Handles the end of a job, and starts with the next file of the queue.
    fn ended(&mut self, outcome: Outcome, took: Option<Duration>, ctx: &egui::Context) {
        if matches!(
            self.task,
            Task::Connect | Task::Disconnect | Task::ConnectTo(_) | Task::DisconnectFrom(_)
        ) {
            self.account_changed(&outcome);
            if let Outcome::Failed { .. } = outcome {
                self.settle(outcome, ctx);
            }
            return;
        }
        let create = &mut self.create;
        if let Outcome::Cancelled = outcome {
            // Parts that are ready stay.
            create.find_output();
            self.stop_sides();
            self.shut_down = false;
            return;
        }
        if self.task != Task::Create {
            self.settle(outcome, ctx);
            return;
        }
        let input = create.input.clone().unwrap_or_default();
        let whole = create.unfinished.is_none() && !create.partial && !self.crowded;
        if let (Outcome::Done { .. }, Some(took), Some(size), true) =
            (&outcome, took, self.size, whole)
        {
            self.facts.learn(&create.kind(), size, took);
        }
        self.finished.push(Finished {
            name: match &create.output {
                Some(output) if create.is_package() => name_of(output),
                _ => name_of(&input),
            },
            sources: create.inputs().cloned().collect(),
            problem: match &outcome {
                Outcome::Failed { message, .. } => Some(explain(message).1),
                _ => None,
            },
        });
        if self.closing {
            self.stop_sides();
            self.settle(outcome, ctx);
            return;
        }
        if create.waiting.is_empty() && !self.sides.is_empty() {
            self.show_side(0);
            return;
        }
        // The other files stay, for when that is solved.
        let stuck = matches!(&outcome, Outcome::Failed { message, .. } if tube::is_stuck(message));
        if create.waiting.is_empty() || create.together || stuck {
            self.stop_sides();
            self.settle(outcome, ctx);
            return;
        }
        let next = create.waiting.remove(0);
        self.choose(Field::Input, next.clone());
        match self.notice.take() {
            // The file disappeared in the meantime.
            Some(problem) => {
                self.create.input = Some(next);
                let failed = Outcome::Failed {
                    message: problem,
                    paths: Vec::new(),
                    log: String::new(),
                    details: Vec::new(),
                };
                self.ended(failed, None, ctx);
            }
            None => self.start(Task::Create, ctx),
        }
    }

    fn start(&mut self, task: Task, ctx: &egui::Context) {
        self.task = task;
        self.contents = Contents::default();
        self.size = self.facts.size(&self.create, ctx);
        let account = self.tube.arguments(task);
        // Another button that connects opens the browser again.
        self.copied = std::mem::take(&mut self.tube.copy).then(String::new);
        let nothing = Zeroizing::default();
        let (arguments, password) = match self.tab {
            _ if account.is_some() => match task {
                Task::ConnectTo(site) => {
                    (account, self.tube.secrets.get(&site).unwrap_or(&nothing))
                }
                _ => (account, &nothing),
            },
            Tab::Create => {
                // Another program may have taken the name in the meantime.
                let (earlier, lost) = (self.create.unfinished.clone(), self.create.lost);
                self.create.find_output();
                // The answer was about these videos, and not about others.
                if self.create.unfinished == earlier {
                    self.create.lost = lost;
                }
                let taken = self.taken();
                self.create.avoid(&taken);
                self.crowded = !taken.is_empty();
                let calibration = download::cache_dir().join(crate::calibrate::FILE_NAME);
                (self.create.arguments(&calibration), &self.create.password)
            }
            Tab::Restore => (self.restore.arguments(task), &self.restore.password),
        };
        let Some(mut arguments) = arguments else {
            return;
        };
        self.restore.only.clear();
        let added = std::mem::take(&mut self.restore.extra);
        if self.gentle {
            arguments.push("--gentle".into());
        }
        let folder = match self.tab {
            Tab::Create => self.create.output.as_deref().and_then(Path::parent),
            Tab::Restore => self.restore.folder.as_deref(),
        };
        self.log_file = folder.filter(|_| self.log).map(|folder| {
            let (create, restore) = (&self.create, &self.restore);
            let read: Vec<&PathBuf> = match self.tab {
                // Also of the other videos of this queue.
                Tab::Create => {
                    let ready = self.finished.iter().flat_map(|file| &file.sources);
                    let files = create.input.iter().chain(&create.waiting);
                    files.chain(&create.background).chain(ready).collect()
                }
                Tab::Restore => {
                    let videos = restore.video.iter().chain(&restore.more);
                    videos.chain(&added).chain(&restore.background).collect()
                }
            };
            // The log must not end up in one of the files of this job.
            let file = folder.join(crate::log::FILE_NAME);
            if read.into_iter().any(|path| crate::same_file(path, &file)) {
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
        match Job::start(&self.program, &arguments, Some(password), ctx) {
            Ok(job) => self.job = Some(job),
            Err(error) => {
                self.shut_down = false;
                self.outcome = Some(Outcome::Failed {
                    message: format!("could not start: {error}"),
                    paths: Vec::new(),
                    log: String::new(),
                    details: Vec::new(),
                });
            }
        }
    }

    fn create_form(&mut self, ui: &mut egui::Ui) -> (Option<Field>, Option<Task>) {
        // A job that was cancelled has no result to show them with.
        self.uploaded_cards(ui);
        self.maybe_cards(ui);
        let create = &mut self.create;
        let mut open = None;
        card(ui, "Files to store", |ui| {
            if file_area(
                ui,
                create.input.as_deref(),
                "Drop any files or folders here",
            ) {
                open = Some(Field::Input);
            }
            let before = create.is_package();
            let another = queue(
                ui,
                &mut create.input,
                &mut create.waiting,
                !create.together,
                if create.together {
                    "They come back together, in a folder with the name of the video."
                } else {
                    "Every file or folder becomes its own video, with the same choices."
                },
            );
            if !create.waiting.is_empty() {
                ui.checkbox(&mut create.together, "Put everything in one video");
            }
            if another {
                create.start_with();
            } else if create.is_package() != before {
                create.name_output();
            }
            ui.horizontal(|ui| {
                if create.input.is_some() && ui.button("Add files...").clicked() {
                    open = Some(Field::AddInput);
                }
                let text = match create.input {
                    Some(_) => "Add a folder...",
                    None => "Choose a folder...",
                };
                if ui.button(text).clicked() {
                    open = Some(Field::AddFolder);
                }
            });
        });
        // Above the kind, because it decides which kinds are possible.
        let (client, task) = self.website_card(ui);
        if self.create.upload.is_some() {
            self.phone_card(ui);
        }
        open = open.or(client);
        let create = &mut self.create;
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
                    scenes(ui, &mut create.background);
                    ui.label("Hidden pattern");
                    choices(
                        ui,
                        &mut create.intensity,
                        &[(25, "Subtle"), (40, "Medium"), (50, "Strong")],
                    );
                    ui.horizontal(|ui| {
                        ui.spacing_mut().slider_width = 260.0;
                        ui.add(egui::Slider::new(&mut create.intensity, 5..=50));
                        ui.label("strength");
                    });
                    hint(
                        ui,
                        "A stronger pattern is easier to see. A subtle one makes the video a little larger.",
                    );
                    if create.background.is_some() {
                        ui.checkbox(&mut create.example, "Show an example");
                        if create.example {
                            self.example.follow(&self.program, create, ui.ctx());
                            self.example.show(ui);
                        }
                    }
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
            ui.add_enabled(
                create.places().is_empty(),
                egui::Checkbox::new(
                    &mut create.online,
                    "Survives YouTube and other sites that compress videos",
                ),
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
                let size = self.facts.size(create, ui.ctx());
                let plain = create.style == Style::Compact;
                let estimate = size
                    .filter(|_| create.input.is_some())
                    .and_then(|size| online_estimate(size, plain, create.h264));
                match estimate {
                    Some((text, true)) if create.split.is_none() => {
                        ui.label(RichText::new(text).small().color(DANGER));
                    }
                    // The card below has the numbers.
                    _ => {}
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
            if !create.password.is_empty() {
                let known = create
                    .judged
                    .as_ref()
                    .filter(|(password, _)| *password == create.password);
                let strength = match known {
                    Some((_, strength)) => *strength,
                    None => {
                        let strength = Strength::of(&create.password);
                        create.judged = Some((create.password.clone(), strength));
                        strength
                    }
                };
                let (text, part) = strength.show();
                let color = match strength {
                    Strength::VeryWeak | Strength::Weak => DANGER,
                    Strength::Fair => Color32::from_rgb(201, 138, 28),
                    _ => SUCCESS,
                };
                ui.horizontal(|ui| {
                    ui.add(
                        egui::ProgressBar::new(part)
                            .fill(color)
                            .desired_width(160.0)
                            .desired_height(8.0),
                    );
                    ui.label(RichText::new(text).small().color(color));
                });
            }
            ui.horizontal(|ui| {
                if ui.button("Make a strong one").clicked()
                    && let Ok(password) = secret::generate()
                {
                    create.password = password;
                    create.show_password = true;
                }
                if !create.password.is_empty() && ui.button("Copy password").clicked() {
                    ui.ctx().copy_text(create.password.to_string());
                }
            });
            hint(
                ui,
                if create.password.is_empty() {
                    "Without a password, anyone with the video can restore your file."
                } else {
                    "Your file is encrypted. It cannot be restored without this password, so keep it somewhere safe."
                },
            );
        });
        card(ui, "Extra", |ui| {
            ui.checkbox(
                &mut create.verify,
                "Check the video afterwards, by reading it back",
            )
            .on_hover_text("After that you can delete the file safely. It takes extra time.");
            let places = create.places();
            let limit = (!places.is_empty()).then_some(places);
            let own = limit.unwrap_or(Site::YouTube.into());
            if matches!(create.split, Some(Split::Sites(sites)) if sites != own || !create.online && !sites.keeps())
            {
                create.split = None;
            }
            let before = create.split;
            // A website refuses files that are too large, so there one video is
            // no choice.
            create.split = create.split.or(limit.map(Split::Sites));
            ui.horizontal(|ui| {
                ui.label("Spread a large file over");
                egui::ComboBox::from_id_salt("split")
                    .width(230.0)
                    .selected_text(split_text(create.split))
                    .show_ui(ui, |ui| {
                        let sizes = [500 << 20, 1 << 30, 2 << 30, 4 << 30, 10 << 30];
                        let options = limit
                            .is_none()
                            .then_some(None)
                            .into_iter()
                            .chain(
                                (create.online || own.keeps()).then_some(Some(Split::Sites(own))),
                            )
                            .chain(sizes.map(|size| Some(Split::Size(size))));
                        for option in options {
                            ui.selectable_value(&mut create.split, option, split_text(option));
                        }
                    });
            });
            if create.split.is_some() {
                hint(
                    ui,
                    "When a job stops halfway, the parts that are ready stay. Choose the same file again to continue.",
                );
            }
            if create.split != before {
                create.find_output();
            }
            if let Some((done, count)) = create.unfinished.as_ref().map(|job| (job.done, job.count))
            {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Continues an earlier job: {done} of {count} videos are ready."
                        ))
                        .color(SUCCESS),
                    );
                    if ui.button("Start over").clicked() {
                        create.start_over();
                    }
                });
            } else if create.partial {
                ui.label(
                    RichText::new(
                        "An earlier job for this video was stopped halfway. With the same file, password and choices it continues there.",
                    )
                    .color(SUCCESS),
                );
                if ui.button("Start over").clicked() {
                    create.start_over();
                }
            }
        });
        if create.input.is_some() {
            let forecast = self.facts.forecast(create, ui.ctx());
            card(ui, "What to expect", |ui| match forecast {
                Some(forecast) => {
                    let rows = forecast.rows();
                    table(ui, rows.iter().map(|(name, value)| (*name, value.as_str())));
                }
                None => hint(ui, "Known when everything is chosen."),
            });
            card(ui, "Save as", |ui| {
                if !create.waiting.is_empty() && !create.together {
                    hint(ui, "Every video goes next to its file, with the same name.");
                } else if location(ui, create.output.as_deref(), "") {
                    open = Some(Field::Output);
                }
            });
        }
        (open, task)
    }

    fn restore_form(&mut self, ui: &mut egui::Ui) -> (Option<Field>, Option<Task>) {
        let mut task = None;
        let restore = &mut self.restore;
        let mut open = None;
        card(ui, "Videos made with file2video", |ui| {
            if file_area(
                ui,
                restore.video.as_deref(),
                "Drop the video or videos here",
            ) {
                open = Some(Field::Video);
            }
            if restore.video.is_some() {
                queue(
                    ui,
                    &mut restore.video,
                    &mut restore.more,
                    true,
                    "The parts of a file are put together, in any order.",
                );
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Add videos...").clicked() {
                        open = Some(Field::AddVideo);
                    }
                    if let Some(video) = &restore.video
                        && ui.button("Play it").clicked()
                    {
                        self.player = Some(Player::new(&self.program, video, ui.ctx()));
                    }
                    if restore.more.is_empty() && ui.button("What is in it?").clicked() {
                        task = Some(Task::Describe);
                    }
                    if ui
                        .button(if cfg!(windows) {
                            "Open as a drive"
                        } else {
                            "Open as a folder"
                        })
                        .on_hover_text(
                            "Shows the files, read-only, until you close them. They are unpacked in a private folder and removed afterwards.",
                        )
                        .clicked()
                    {
                        task = Some(Task::Open);
                    }
                    if ui
                        .button("Only check it")
                        .on_hover_text("Reads the whole video, but does not write the file.")
                        .clicked()
                    {
                        task = Some(Task::Check);
                    }
                });
            }
            hint(
                ui,
                "Compact and stealth videos are recognised automatically.",
            );
        });
        self.links_card(ui);
        let restore = &mut self.restore;
        card(ui, "Password", |ui| {
            password_field(
                ui,
                &mut restore.password,
                &mut restore.show_password,
                "Only if the video has one",
            );
        });
        if restore.video.is_some() || !restore.links.trim().is_empty() {
            card(ui, "Restore to folder", |ui| {
                if location(ui, restore.folder.as_deref(), "") {
                    open = Some(Field::Folder);
                }
                hint(ui, "The file gets its original name back.");
            });
        }
        (open, task)
    }

    fn progress(&mut self, ui: &mut egui::Ui) {
        let on_site = self.uploads_to();
        let Some(job) = &mut self.job else { return };
        if let Some(path) = job.open().map(Path::to_owned) {
            card(ui, "Your video is open", |ui| {
                ui.label(path.display().to_string());
                hint(
                    ui,
                    "You can read, play and copy the files, but not change them. They are removed as soon as you close them here; the video stays.",
                );
                ui.horizontal(|ui| {
                    if ui.add(primary(ui, "Show the files")).clicked() {
                        (self.show)(&path);
                    }
                    if ui.button("Close").clicked() {
                        job.cancel();
                    }
                });
            });
            return;
        }
        let connecting = format!("Connecting {}", on_site.names());
        let disconnecting = format!("Disconnecting {}", on_site.names());
        let several = on_site.iter().count() > 1;
        let on_site = uploading(on_site.names());
        let mut title = match self.task {
            Task::Create => "Creating your video",
            Task::Restore => "Restoring your file",
            Task::Check => "Checking your video",
            Task::Open => "Opening your video",
            Task::Add => "Adding the files",
            Task::Describe => "Looking into your video",
            Task::Connect => "Connecting YouTube",
            Task::Disconnect => "Disconnecting YouTube",
            Task::ConnectTo(_) => &connecting,
            Task::DisconnectFrom(_) => &disconnecting,
            Task::Upload => &on_site,
        }
        .to_owned();
        let waiting = match self.create.together {
            true => 0,
            false => self.create.waiting.len(),
        };
        let files = self.finished.len() + 1 + self.sides.len() + waiting;
        if self.task == Task::Create && files > 1 {
            let input = self.create.input.as_deref().map(name_of);
            title = format!(
                "File {} of {files}: {}",
                self.finished.len() + 1,
                input.unwrap_or_default()
            );
        }
        let phase = job.phase();
        match phase {
            Phase::Make => {}
            Phase::Check if files > 1 => title = format!("Reading back your video. {title}"),
            Phase::Upload if files > 1 => title = format!("{on_site}. {title}"),
            Phase::Check => "Reading back your video".clone_into(&mut title),
            Phase::Upload => title.clone_from(&on_site),
        }
        let wait = match job.stage() {
            Stage::Waiting(wait) => Some(wait.clone()),
            _ => None,
        };
        if wait.is_some() {
            "YouTube is still working on this video".clone_into(&mut title);
        }
        card(ui, &title, |ui| {
            if wait.is_some() {
                ui.label(
                    "YouTube needs time for a new video, and only has a small version now, which cannot give your file back. The download starts by itself as soon as the full quality is there. Leave file2video open until then.",
                );
            }
            if phase == Phase::Check {
                hint(
                    ui,
                    "Your video is made. This compares every byte in it with your file, so that you know for sure that you get your file back.",
                );
            }
            if let Some(item) = job.item() {
                ui.label(format!(
                    "Video {} of {}: {}",
                    item.number,
                    item.count,
                    name_of(&item.path)
                ));
            }
            let (fraction, text) = stage_text(job);
            ui.add_space(4.0);
            match fraction {
                Some(fraction) => {
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .fill(accent(ui))
                            .desired_height(14.0),
                    );
                }
                None if job.is_paused() => {}
                None => {
                    ui.spinner();
                }
            }
            let text = match job.is_paused() {
                true => "Paused".to_owned(),
                false => text,
            };
            let running = crate::video::human_duration(job.running().as_secs());
            ui.label(format!("{text}  -  running for {running}"));
            if let Some(page) = job.page() {
                if let Some(copied) = &mut self.copied {
                    if copied != page {
                        page.clone_into(copied);
                        ui.ctx().copy_text(page.to_owned());
                    }
                    ui.label(RichText::new("The link is copied. Paste it in the browser where you want to log in, on this computer.").color(SUCCESS));
                }
                ui.horizontal(|ui| {
                    let again = self.copied.is_some();
                    if !again {
                        hint(ui, "No page, or another browser?");
                    }
                    let text = if again {
                        "Copy it again"
                    } else {
                        "Copy the link"
                    };
                    if ui.button(text).clicked() {
                        ui.ctx().copy_text(page.to_owned());
                    }
                    if again && ui.button("Open it in my browser").clicked() {
                        crate::web::show_page(page);
                    }
                });
            }
            if let Some(wait) = &wait {
                let rows = wait.rows.iter();
                table(
                    ui,
                    rows.map(|(name, value)| (name.as_str(), value.as_str())),
                );
                hint(
                    ui,
                    "YouTube does not tell how far it is. The time is estimated from the length and the size of the video, and from how long it took the last times.",
                );
            }
            match phase {
                Phase::Make if wait.is_some() => {}
                Phase::Make => numbers(ui, job.main(), false),
                Phase::Check => numbers(ui, job.check(), false),
                Phase::Upload if several => {}
                Phase::Upload => {
                    for tube in job.tubes().values() {
                        numbers(ui, &tube.work, false);
                    }
                }
            }
            ui.add_space(4.0);
            let busy = matches!(job.stage(), Stage::Cancelling | Stage::Installing);
            ui.horizontal(|ui| {
                let pause = if job.is_paused() { "Continue" } else { "Pause" };
                if ui.add_enabled(!busy, egui::Button::new(pause)).clicked() {
                    job.pause(!job.is_paused());
                    for side in &mut self.sides {
                        side.job.pause(job.is_paused());
                    }
                }
                if ui.add_enabled(!busy, egui::Button::new("Cancel")).clicked() {
                    job.cancel();
                }
                if wait.is_some()
                    && ui
                        .button("Do not wait")
                        .on_hover_text(
                            "Downloads the version that is there now. It probably does not give your file back.",
                        )
                        .clicked()
                {
                    job.hurry();
                }
            });
            if !matches!(
                self.task,
                Task::Describe
                    | Task::Open
                    | Task::Connect
                    | Task::Disconnect
                    | Task::ConnectTo(_)
                    | Task::DisconnectFrom(_)
            ) {
                ui.checkbox(
                    &mut self.shut_down,
                    "Shut the computer down when everything is ready",
                )
                .on_hover_text(
                    "Only when it all worked. You get a minute to stop it. Save your work in other programs first.",
                );
            }
        });
        if let Some(job) = &self.job {
            let apart = several || phase != Phase::Upload;
            for (site, tube) in job.tubes().iter().filter(|_| apart) {
                card(ui, &uploading(site.name()), |ui| {
                    if let Some(fraction) = tube.fraction {
                        ui.add_space(4.0);
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .fill(accent(ui))
                                .desired_height(14.0),
                        );
                    }
                    numbers(ui, &tube.work, false);
                });
            }
            // What was busy before this.
            for (own, title, work) in [
                (Phase::Check, "The video was read back", job.check()),
                (Phase::Make, "The video is made", job.main()),
            ] {
                if own != phase && !work.rows.is_empty() {
                    card(ui, title, |ui| numbers(ui, work, true));
                }
            }
        }
        self.show_sides(ui);
        if let Some(job) = &self.job {
            cards(ui, job.details());
        }
    }

    /// Shows how the job ended; true when the user is done with it. Can also
    /// choose files to restore.
    fn result(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(outcome) = &self.outcome else {
            return false;
        };
        let mut close = false;
        if let Some(problem) = &self.shut_down_problem {
            let text = format!("The computer could not be shut down: {problem}");
            ui.label(RichText::new(text).color(DANGER));
        }
        let failed = self.finished.iter().filter(|file| file.problem.is_some());
        let failed = failed.count();
        if self.finished.len() > 1 {
            let title = match failed {
                0 => format!("All {} files are ready", self.finished.len()),
                _ => format!("{failed} of {} files did not work", self.finished.len()),
            };
            card(ui, &title, |ui| {
                for file in &self.finished {
                    match &file.problem {
                        None => ui.label(RichText::new(&file.name).color(SUCCESS)),
                        Some(problem) => {
                            let text = format!("{}: {problem}", file.name);
                            ui.label(RichText::new(text).color(DANGER))
                        }
                    };
                }
            });
        }
        let there = format!("Your video is on {}", self.uploads_to().names());
        match outcome {
            Outcome::Done { paths, .. } => card(ui, "", |ui| {
                ui.vertical_centered(|ui| {
                    let title = match self.task {
                        Task::Create | Task::Restore | Task::Add => "Done!",
                        Task::Check => "The video is healthy",
                        Task::Open => "The video was open",
                        Task::Describe => "Inside this video",
                        // These end without this page.
                        Task::Connect
                        | Task::Disconnect
                        | Task::ConnectTo(_)
                        | Task::DisconnectFrom(_) => "Ready",
                        Task::Upload => &there,
                    };
                    ui.label(RichText::new(title).heading().color(SUCCESS));
                    for path in paths {
                        ui.strong(name_of(path));
                        if let Ok(file) = std::fs::metadata(path)
                            && file.is_file()
                        {
                            hint(ui, &crate::video::size_text(file.len()));
                        }
                    }
                    ui.add_space(6.0);
                    if let Some(path) = paths.first() {
                        if ui
                            .add(primary(ui, "Show in folder").min_size(Vec2::new(200.0, 40.0)))
                            .clicked()
                        {
                            show_in_folder(path);
                        }
                        if is_video(path) && ui.button("Play it").clicked() {
                            self.player = Some(Player::new(&self.program, path, ui.ctx()));
                        }
                    } else if self.task == Task::Create {
                        hint(
                            ui,
                            "All videos were made earlier, and are no longer in this folder.",
                        );
                    }
                    close = ui
                        .button(match self.task {
                            Task::Create => "Create another video",
                            Task::Restore => "Restore another file",
                            _ => "Back",
                        })
                        .clicked();
                });
            }),
            Outcome::Cancelled => return true,
            Outcome::Failed {
                message,
                log,
                paths,
                ..
            } => {
                let (title, text) = explain(message);
                card(ui, "", |ui| {
                    ui.label(RichText::new(title).heading().color(DANGER));
                    ui.label(text);
                    for (label, page) in uploads::problems(message).filter_map(tube::cure) {
                        if ui.add(primary(ui, label)).clicked() {
                            crate::web::show_page(&page);
                        }
                    }
                    if !paths.is_empty() {
                        ui.label("These are ready:");
                        for path in paths {
                            ui.strong(name_of(path));
                        }
                    }
                    if !log.is_empty() {
                        ui.collapsing("Details", |ui| {
                            if ui.button("Copy").clicked() {
                                ui.ctx().copy_text(log.clone());
                            }
                            ui.add(egui::Label::new(RichText::new(log).monospace()).wrap());
                        });
                    }
                    ui.add_space(4.0);
                    close = ui.add(primary(ui, "Back")).clicked();
                });
            }
        }
        match &self.outcome {
            Some(Outcome::Done { paths, .. }) => self.yourself_card(ui, paths),
            // Another website did not get them, but the videos are ready.
            Some(Outcome::Failed { message, paths, .. }) if tube::is_about_uploads(message) => {
                self.yourself_card(ui, paths);
            }
            _ => {}
        }
        self.uploaded_cards(ui);
        self.maybe_cards(ui);
        self.left_cards(ui);
        if matches!(self.task, Task::Create | Task::Upload) && self.create.upload.is_some() {
            self.phone_card(ui);
        }
        let Some(outcome) = &self.outcome else {
            return false;
        };
        if let (Outcome::Done { files, details, .. }, Some(video)) = (outcome, &self.restore.video)
        {
            let reading = Reading {
                program: &self.program,
                video,
                password: &self.restore.password,
            };
            if files.is_empty() {
                self.contents.show_single(ui, &reading);
            } else if let Some(only) = self.contents.show(ui, files, &reading) {
                self.restore.only = only;
                self.restore_picked = true;
            }
            if !files.is_empty() || self.contents.single.is_some() {
                let hidden = details
                    .iter()
                    .any(|detail| detail.name == "Kind" && detail.value.starts_with("stealth"));
                self.pack = more_files(ui, &mut self.restore.background, hidden);
            }
        }
        if let Outcome::Done { details, .. } | Outcome::Failed { details, .. } = outcome
            && !details.is_empty()
        {
            for (title, graph) in &self.graphs {
                card(ui, title, |ui| graph.show(ui));
            }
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
                if ui.add(primary(ui, "Install")).clicked() {
                    job.answer(true);
                }
                if ui.button("Not now").clicked() {
                    job.answer(false);
                }
            });
        });
    }

    /// Counts down before the computer goes off.
    fn shut_down_question(&mut self, ctx: &egui::Context) {
        let Some(at) = self.shut_down_at else { return };
        let left = at.saturating_duration_since(Instant::now());
        ctx.request_repaint_after(Duration::from_millis(250));
        let mut now = left.is_zero();
        let mut stop = false;
        egui::Modal::new(egui::Id::unique("shut down")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.strong("Everything is ready");
            ui.label(format!(
                "The computer shuts down in {} seconds.",
                left.as_secs() + 1
            ));
            ui.horizontal(|ui| {
                stop = ui.add(primary(ui, "Keep it on")).clicked();
                now |= ui.button("Shut down now").clicked();
            });
        });
        if stop {
            self.shut_down_at = None;
        } else if now {
            self.shut_down_at = None;
            if let Err(error) = (self.power_off)() {
                self.shut_down_problem = Some(error);
            }
        }
    }

    fn remember(&self) {
        if let Some(folder) = &self.settings_folder {
            self.settings.save(folder);
        }
    }

    /// Lets somebody choose how the window looks.
    fn colours(&mut self, ctx: &egui::Context) {
        let look = &mut self.settings.look;
        let before = *look;
        let mut close = false;
        let response = egui::Modal::new(egui::Id::unique("colours")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.strong("Theme");
            let (first, second) = theme::Base::ALL.split_at(3);
            choices(ui, &mut look.base, first);
            choices(ui, &mut look.base, second);
            if look.base == theme::Base::Own {
                ui.horizontal(|ui| {
                    own_color(ui, &mut look.background);
                    ui.label("Background");
                });
            }
            ui.add_space(6.0);
            ui.strong("Colour of buttons");
            ui.horizontal(|ui| {
                for (color, name) in theme::ACCENTS {
                    swatch(ui, &mut look.accent, color, name);
                }
                own_color(ui, &mut look.accent);
                hint(ui, "or your own");
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                close = ui.add(primary(ui, "Ready")).clicked();
                if ui.button("As it was").clicked() {
                    *look = Look::default();
                }
            });
        });
        if *look != before {
            look.apply(ctx);
        }
        if close || response.should_close() {
            self.painting = false;
            self.remember();
        }
    }

    fn close_question(&mut self, ctx: &egui::Context) {
        let response = egui::Modal::new(egui::Id::unique("close")).show(ctx, |ui| {
            ui.set_width(300.0);
            ui.strong("Stop and close?");
            ui.label("The current job is not finished yet and will be cancelled.");
            ui.horizontal(|ui| {
                if ui.add(primary(ui, "Stop and close")).clicked() {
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
    let mut all = uploads::problems(message).map(explain_one);
    let (title, text) = all.next().unwrap_or_default();
    let rest: Vec<_> = all.collect();
    if rest.is_empty() {
        return (title, text);
    }
    let all = std::iter::once((title, text)).chain(rest);
    let all: Vec<String> = all
        .map(|(title, text)| format!("{title}. {text}"))
        .collect();
    (
        "Your video is ready, but look at more than one website",
        all.join("\n\n"),
    )
}

fn explain_one(message: &str) -> (&'static str, String) {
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
    for (site, title, lost) in [
        (
            Site::Odysee,
            "Your video is ready, but not on Odysee yet",
            "Odysee is not connected",
        ),
        (
            Site::Rumble,
            "Your video is ready, but not on Rumble yet",
            "Rumble does not accept your key",
        ),
        (
            Site::Vk,
            "Your video is ready, but not on VK Video yet",
            "VK Video is not connected",
        ),
    ] {
        let name = site.name();
        match uploads::why_not(site, message) {
            Some((reason, Fate::NotThere)) => {
                return (
                    title,
                    format!(
                        "The video is safe on your computer. {name} did not take it: {reason}."
                    ),
                );
            }
            Some((reason, Fate::Unknown)) => {
                return (
                    "Your video is ready, but look whether it is on the website",
                    format!(
                        "The video is safe on your computer, but may also be on {name}. {reason}."
                    ),
                );
            }
            Some((reason, Fate::There)) => {
                return (
                    "Your video is on the website, but look at it there",
                    format!("Do not upload it to {name} again. {reason}."),
                );
            }
            None => {}
        }
        if message.contains(&uploads::not_connected(site)) {
            return (
                lost,
                format!(
                    "Your login is not there, or not any more. Go back and press \"Connect {name}\"."
                ),
            );
        }
    }
    if message.contains(vk::NO_RIGHT) {
        return (
            "VK does not let your app upload videos",
            "Look at your app at VK: it must be of the kind \"Standalone\". VK decides which apps get the permission for videos; when it says no, upload the video yourself.".to_owned(),
        );
    }
    if message.contains(odysee::NO_CHANNEL) {
        return (
            "Your Odysee account has no channel yet",
            "Every video on Odysee belongs to a channel. Press the button and make one; it is free, and any name is good. Then try again here.".to_owned(),
        );
    }
    if message.contains(odysee::NO_ACCOUNT) {
        return (
            "Odysee does not know this email address",
            "Press the button to make an account, which is free. Or go back and check the address."
                .to_owned(),
        );
    }
    if let Some((_, reason)) = message.split_once(youtube::NOT_THERE) {
        let (_, reason) = if tube::is_stuck(message) {
            explain_one(reason)
        } else {
            let reason = reason.trim_start_matches(": ");
            let reason = reason
                .split_once(". Upload it later")
                .map_or(reason, |cut| cut.0);
            ("", format!("YouTube did not take it: {reason}."))
        };
        return (
            "Your video is ready, but not on YouTube yet",
            format!("The video is safe on your computer. {reason}"),
        );
    }
    if message.contains(youtube::NO_CHANNEL) {
        return (
            "Your Google account has no YouTube channel yet",
            "Without a channel, nobody can upload. Press the button and make one; it is free, and any name is good. Then try again here.".to_owned(),
        );
    }
    if message.contains(youtube::API_OFF) {
        return (
            "YouTube is not turned on yet",
            "Your project at Google may not use YouTube yet. Press the button, and then \"Enable\" on that page. Is it on already? Then wait five minutes. Then try again here.".to_owned(),
        );
    }
    if message.contains(account::NOT_CONNECTED) {
        return (
            "YouTube is not connected",
            "Your permission is not there, or not any more. Go back and press \"Connect YouTube\"."
                .to_owned(),
        );
    }
    if message.contains(crate::GONE) {
        return (
            "Some videos are gone",
            "The other videos are ready, but some that were made earlier are not in their place any more. Without them, your file cannot be restored. Go back and say whether you moved them, or let them be made again.".to_owned(),
        );
    }
    if message.contains("was stopped halfway, but") {
        return (
            "This does not fit the earlier job",
            "An earlier job for this video was stopped halfway, but with another file, another password or other choices. Go back and choose the same ones to continue, or press \"Start over\" there.".to_owned(),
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
            if let Some(paths) = chosen {
                let to = self.create.targets();
                if field == Field::Upload
                    && let Some((site, path)) = self.tube.doubt(to, &paths)
                {
                    self.notice = Some(format!(
                        "\"{}\" may already be on {}. Look there, and say here whether it is there.",
                        name_of(path),
                        site.name()
                    ));
                } else if field == Field::Upload {
                    self.send_ready(to, paths);
                    self.start(Task::Upload, &ctx);
                } else {
                    self.choose_all(field, paths);
                }
            }
            if matches!(field, Field::PackFiles | Field::PackFolder) {
                if self.notice.is_some() {
                    self.restore.extra.clear();
                } else if !self.restore.extra.is_empty() {
                    self.outcome = None;
                    self.start(Task::Add, &ctx);
                }
            }
        }
        if let Some(mut job) = self.job.take() {
            // Also wakes up to stop a worker that ignores a cancellation.
            ctx.request_repaint_after(Duration::from_millis(500));
            if let Some(outcome) = job.poll() {
                let took = job.typical();
                self.graphs = job.take_graphs();
                self.heard(&mut job, &outcome);
                self.contents.single = job
                    .single()
                    .filter(|_| self.task == Task::Describe)
                    .cloned();
                self.confirm_close = false;
                self.ended(outcome, took, &ctx);
                if self.closing {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            } else {
                self.job = Some(job);
            }
        }
        self.follow_sides(&ctx);
        if let Some(path) = self.job.as_mut().and_then(Job::newly_open) {
            (self.show)(&path);
        }
        if self.job.is_some() && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // Nothing is lost, so there is nothing to ask.
            if let Some(job) = self.job.as_mut().filter(|job| job.open().is_some()) {
                job.cancel();
                self.closing = true;
            }
            self.confirm_close = !self.closing;
        }
        let idle = self.job.is_none() && self.outcome.is_none();
        let dropped: Vec<PathBuf> = ctx.input(|input| {
            let files = input.raw.dropped_files.iter();
            files.map(|file| file.path().to_owned()).collect()
        });
        if idle {
            self.dropped_all(dropped);
        }

        if let Some(tour) = &mut self.tour {
            self.tab = tour.prepare(&ctx);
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
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.painting |= ui.button("Colours").clicked();
                        let free = idle && self.tour.is_none() && self.tube.setup.is_none();
                        if free && ui.button("Tour").clicked() {
                            self.tour = Some(Tour::default());
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let text = RichText::new("Turn any file into a video, and back.");
                            ui.add(egui::Label::new(text.small().weak()).truncate());
                        });
                    });
                });
                let before = self.tab;
                ui.add_enabled_ui(idle && self.tube.setup.is_none(), |ui| {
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
        let mut task = None;
        if let Some(tour) = self.tour.as_mut().filter(|_| idle) {
            let over = egui::Panel::bottom("tour")
                .frame(panel)
                .show(ui, |ui| tour.show(ui));
            if over.inner {
                self.tour = None;
                self.settings.toured = true;
                self.remember();
            }
        } else if idle && self.tube.setup.is_some() {
            egui::Panel::bottom("steps")
                .frame(panel)
                .show(ui, |ui| self.setup_buttons(ui));
        } else if idle {
            egui::Panel::bottom("action").frame(panel).show(ui, |ui| {
                if let Some(notice) = &self.notice {
                    ui.label(RichText::new(notice).color(DANGER));
                }
                ui.checkbox(&mut self.log, "Write a log file (for finding problems)")
                    .on_hover_text(format!(
                        "Saved as {} in the same folder as the result. Passwords are never logged.",
                        crate::log::FILE_NAME
                    ));
                ui.checkbox(&mut self.gentle, "Keep the computer usable (slower)")
                    .on_hover_text(
                        "Uses half of the processor, and lets every other program go first.",
                    );
                if self.tab == Tab::Create {
                    self.create.ask_about_lost(ui);
                }
                // One at a time, until every website has an account.
                let lacking = self.create.targets();
                let lacking = lacking.iter().find(|&site| !self.tube.has(site));
                let connect = lacking.map(|site| format!("Connect {}", site.name()));
                let first = match (lacking, &connect) {
                    (Some(Site::YouTube), _) => self.tube.first(),
                    (Some(site), Some(text)) => Some((text.as_str(), Some(Task::ConnectTo(site)))),
                    _ => None,
                };
                let lacks = lacking.and_then(|site| self.tube.lacks(site));
                let (label, missing) = match self.tab {
                    Tab::Create => (
                        if let Some((label, _)) = first {
                            label
                        } else if !self.create.waiting.is_empty() && !self.create.together {
                            "Create all videos"
                        } else if self.create.unfinished.is_some() || self.create.partial {
                            "Continue"
                        } else {
                            "Create video"
                        },
                        self.create.missing().or(lacks),
                    ),
                    Tab::Restore => (
                        if self.restore.more.is_empty()
                            && tube::links(&self.restore.links).count() < 2
                        {
                            "Restore file"
                        } else {
                            "Restore all"
                        },
                        (self.restore.video.is_none() && self.restore.links.trim().is_empty())
                            .then_some("Choose a video first"),
                    ),
                };
                let button = primary(ui, missing.unwrap_or(label));
                if wide(ui, 46.0, missing.is_none(), button).clicked() {
                    match (self.tab, first) {
                        (Tab::Create, Some((_, Some(connect)))) => task = Some(connect),
                        (Tab::Create, Some((_, None))) => self.tube.set_up(),
                        (Tab::Create, None) => task = Some(Task::Create),
                        (Tab::Restore, _) => task = Some(Task::Restore),
                    }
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
                            self.finished.clear();
                            let output = self.create.output.as_ref();
                            let sent = self.task == Task::Upload
                                && self
                                    .tube
                                    .links
                                    .iter()
                                    .any(|(_, path, _)| Some(path) == output);
                            self.tube.forget();
                            self.shut_down_problem = None;
                            self.facts.forget();
                            if self.tab == Tab::Create && !done {
                                self.create.find_output();
                            }
                            if done && (sent || matches!(self.task, Task::Create | Task::Restore)) {
                                match self.tab {
                                    // The rest of the queue still has to be made.
                                    Tab::Create
                                        if sent
                                            && !self.create.together
                                            && !self.create.waiting.is_empty() =>
                                    {
                                        let next = self.create.waiting.remove(0);
                                        self.choose(Field::Input, next);
                                    }
                                    Tab::Create => {
                                        self.create.unfinished = None;
                                        self.create.partial = false;
                                        self.create.input = None;
                                        self.create.waiting.clear();
                                        self.create.output = None;
                                    }
                                    Tab::Restore => {
                                        self.restore.video = None;
                                        self.restore.more.clear();
                                        self.restore.links.clear();
                                    }
                                }
                            }
                        }
                    } else {
                        let (field, chosen) = match self.tab {
                            _ if self.tube.setup.is_some() => self.setup_page(ui),
                            Tab::Create => self.create_form(ui),
                            Tab::Restore => self.restore_form(ui),
                        };
                        open = field;
                        task = task.or(chosen);
                    }
                });
        });
        if let Some(field) = open.or(self.pack.take()) {
            self.open_dialog(field, &ctx, frame);
        }
        if std::mem::take(&mut self.restore_picked) {
            self.outcome = None;
            task = Some(Task::Restore);
        }
        if let Some(next) = self.tube.next.take() {
            // After connecting, the videos are still there to upload.
            if next == Task::Upload {
                self.outcome = None;
            }
            task = Some(next);
        }
        if let Some(task) = task {
            if !matches!(task, Task::Connect | Task::ConnectTo(_)) {
                self.finished.clear();
            }
            if task == Task::Create {
                self.tube.forget();
            }
            self.start(task, &ctx);
        }
        if self.shut_down_at.is_some() {
            self.shut_down_question(&ctx);
        } else if self.confirm_close {
            self.close_question(&ctx);
        } else if let Some(player) = &mut self.player {
            if !player.show(&ctx) {
                self.player = None;
            }
        } else if self.painting {
            self.colours(&ctx);
        } else {
            self.permission(&ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::Visible;
    use clap::ValueEnum;

    #[cfg(unix)]
    const ON_YOUTUBE: &str = "Uploading to YouTube";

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
        app.dropped(dir.join("missing"));
        assert!(app.notice.is_some() && app.create.input.is_none());
        let folder = dir.join("My.Photos");
        fs::create_dir(&folder).unwrap();
        app.dropped(folder.clone());
        assert!(app.notice.is_none() && app.create.input == Some(folder));
        assert_eq!(app.create.output, Some(dir.join("My.Photos.mp4")));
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
                    if online {
                        app.create.upload = Some(Privacy::Private);
                        app.create.split = Some(Split::Sites(Site::YouTube.into()));
                        let arguments = app.create.arguments(&dir.join("calibration")).unwrap();
                        assert!(arguments.contains(&"--youtube=private".into()));
                        let program = std::iter::once("file2video".into());
                        crate::Cli::try_parse_from(program.chain(arguments)).unwrap();
                        if style == Style::Stealth {
                            // The example is not a video to upload.
                            let example = app
                                .create
                                .example_arguments(&dir.join("a.mp4"), &dir.join("calibration"))
                                .unwrap();
                            assert!(!example.contains(&"--youtube=private".into()));
                            let program = std::iter::once("file2video".into());
                            crate::Cli::try_parse_from(program.chain(example)).unwrap();
                        }
                        app.create.upload = None;
                        app.create.split = None;
                    }
                }
            }
        }
        // A job with --youtube has several videos too.
        for (more, right) in [(None, false), (Some("--youtube"), true)] {
            let arguments = ["file2video", "encode", "a", "b", "--missing", "moved"];
            let arguments = arguments.into_iter().chain(more);
            assert_eq!(crate::Cli::try_parse_from(arguments).is_ok(), right);
        }
        app.tube.setup = Some(0);
        app.tube.client = Some(dir.join("client.json"));
        app.tube.send(
            vec![dir.join("game.mp4")],
            vec![(Site::YouTube, Privacy::Private)],
        );
        for task in [Task::Connect, Task::Disconnect, Task::Upload] {
            let arguments = app.tube.arguments(task).unwrap();
            let client = arguments.contains(&"--client".into());
            assert_eq!(client, task == Task::Connect);
            let program = std::iter::once("file2video".into());
            crate::Cli::try_parse_from(program.chain(arguments)).unwrap();
        }
        app.tube.setup = None;
        app.choose(Field::Video, dir.join("game.mp4"));
        app.choose(Field::PackFiles, dir.join("notes.txt"));
        for background in [None, Some(dir.join("game.mp4"))] {
            app.restore.background = background;
            for task in [
                Task::Restore,
                Task::Check,
                Task::Open,
                Task::Describe,
                Task::Add,
            ] {
                let arguments = app.restore.arguments(task).unwrap();
                let program = OsString::from("file2video");
                crate::Cli::try_parse_from(std::iter::once(program).chain(arguments)).unwrap();
            }
        }
    }

    #[test]
    fn a_link_is_enough_to_restore() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.tab = Tab::Restore;
        app.restore.folder = Some(temp.path().to_owned());
        assert!(app.restore.arguments(Task::Restore).is_none());
        app.restore.links = " https://youtu.be/abcdefghijk\nhttps://youtu.be/bbcdefghijk\n".into();
        let arguments = app.restore.arguments(Task::Restore).unwrap();
        assert_eq!(arguments[1], "https://youtu.be/abcdefghijk");
        assert_eq!(arguments[2], "https://youtu.be/bbcdefghijk");
        assert_eq!(arguments.len(), 5);
        let ctx = egui::Context::default();
        // The first frame only measures.
        frame(&mut app, &ctx, Vec::new());
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "Restore all");
        // A folder is not needed to know where to put it.
        app.restore.folder = None;
        frame(&mut app, &ctx, Vec::new());
        assert!(app.restore.folder.is_some());
    }

    #[test]
    fn uploading_needs_an_account_and_the_right_kind_of_video() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.dropped(temp.path().join("notes.txt"));
        let ctx = egui::Context::default();
        click(&mut app, &ctx, "YouTube");
        assert_eq!(app.create.upload, Some(Privacy::Unlisted));
        assert!(app.create.online && app.create.split == Some(Split::Sites(Site::YouTube.into())));
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "Set up YouTube");
        app.tube.registered = true;
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "Connect YouTube");
        app.tube.connected = true;
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "Create video");
    }

    #[test]
    fn a_video_can_be_for_another_website() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.dropped(temp.path().join("notes.txt"));
        app.create.choose_sites(Site::Rumble.into());
        assert!(app.create.online);
        assert_eq!(app.create.split, Some(Split::Sites(Site::Rumble.into())));
        let calibration = temp.path().join("calibration");
        let has = |app: &App, text: &str| {
            let arguments = app.create.arguments(&calibration).unwrap();
            arguments.iter().any(|argument| argument == text)
        };
        assert!(has(&app, "--site=rumble") && has(&app, "--online"));
        let ctx = egui::Context::default();
        // The card is far down.
        frame_of(&mut app, &ctx, 3000.0, Vec::new());
        find(
            &frame_of(&mut app, &ctx, 3000.0, Vec::new()),
            Site::Rumble.about().note,
        );
        // The page to upload it yourself comes when it is ready.
        app.task = Task::Create;
        app.outcome = Some(Outcome::Done {
            paths: vec![temp.path().join("notes.mp4")],
            details: Vec::new(),
            files: Vec::new(),
        });
        frame(&mut app, &ctx, Vec::new());
        find(&frame(&mut app, &ctx, Vec::new()), "Open Rumble");
        app.outcome = None;

        // Odysee keeps the video, so the smallest kind is good.
        app.create.choose_sites(Site::Odysee.into());
        assert!(!app.create.online);
        assert!(has(&app, "--odysee=unlisted") && !has(&app, "--online"));
        frame(&mut app, &ctx, Vec::new());
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "Type your email address at Odysee first");
        assert_eq!(app.create.split, Some(Split::Sites(Site::Odysee.into())));
        app.tube.email = "me@example.com ".to_owned();
        assert_eq!(
            app.tube.arguments(Task::ConnectTo(Site::Odysee)).unwrap(),
            ["odysee", "connect", "--email=me@example.com"]
        );
        app.tube.accounts.insert(Site::Odysee);
        find(&frame(&mut app, &ctx, Vec::new()), "Create video");
        app.create.sends = Sites::default();
        assert!(has(&app, "--site=odysee"));

        // A size that somebody chose stays, and YouTube takes over.
        app.create.split = Some(Split::Sites(Site::Odysee.into()));
        app.create.choose_sites(Sites::default());
        assert_eq!(app.create.split, None);
    }

    #[test]
    fn every_website_is_in_sight() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.dropped(temp.path().join("notes.txt"));
        let ctx = egui::Context::default();
        let sites = Site::value_variants();
        for &site in sites {
            click(&mut app, &ctx, site.name());
            assert_eq!(app.create.places(), site.into());
            assert_eq!(app.create.upload.is_some(), site == Site::YouTube);
            assert_eq!(app.create.online, !site.keeps());
            assert_eq!(app.create.split, Some(Split::Sites(site.into())));
            frame_of(&mut app, &ctx, 3000.0, Vec::new());
            let shapes = frame_of(&mut app, &ctx, 3000.0, Vec::new());
            for other in sites {
                find(&shapes, other.name());
            }
            if site.uploads() {
                find(&shapes, "file2video uploads it when it is ready");
            }
            click(&mut app, &ctx, site.name());
            assert!(app.create.places().is_empty() && app.create.targets().is_empty());
            assert!(!app.create.online && app.create.split.is_none());
        }
    }

    #[test]
    fn one_video_can_go_to_several_websites() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.dropped(temp.path().join("notes.txt"));
        let ctx = egui::Context::default();
        for site in [Site::Odysee, Site::YouTube, Site::Rutube, Site::Rumble] {
            click(&mut app, &ctx, site.name());
        }
        let places = app.create.places();
        assert_eq!(places.names(), "YouTube, Odysee, Rumble and Rutube");
        // Everybody would see it on Rumble, so somebody has to choose that.
        assert_eq!(app.create.targets().names(), "YouTube and Odysee");
        assert!(app.create.online && app.create.split == Some(Split::Sites(places)));
        app.create.public = Site::Odysee.into();
        let arguments = app.create.arguments(&temp.path().join("none")).unwrap();
        for argument in [
            "--youtube=unlisted",
            "--odysee=public",
            "--site=rumble",
            "--site=rutube",
            "youtube,odysee,rumble,rutube",
        ] {
            assert!(arguments.contains(&argument.into()), "{argument}");
        }
        let program = std::iter::once("file2video".into());
        <crate::Cli as clap::Parser>::try_parse_from(program.chain(arguments)).unwrap();
        // One account after the other.
        app.tube.registered = true;
        let shows = |app: &mut App, text: &str| {
            frame_of(app, &ctx, 3000.0, Vec::new());
            find(&frame_of(app, &ctx, 3000.0, Vec::new()), text);
        };
        shows(&mut app, "Connect YouTube");
        app.tube.connected = true;
        shows(&mut app, "Type your email address at Odysee first");
        app.tube.accounts.insert(Site::Odysee);
        shows(&mut app, "Create video");
        shows(&mut app, "That one goes to YouTube and Odysee.");
        app.choose(Field::Upload, temp.path().join("game.mp4"));
        assert_eq!(
            app.tube.arguments(Task::Upload).unwrap()[1],
            "--to=youtube=unlisted,odysee=public"
        );
        // What somebody chose for one website stays when another one goes.
        click(&mut app, &ctx, "YouTube");
        assert_eq!(app.create.visible(Site::Odysee), Visible::Public);
        assert!(app.create.online);
        click(&mut app, &ctx, "Rumble");
        click(&mut app, &ctx, "Rutube");
        assert!(!app.create.online);
    }

    #[cfg(unix)]
    #[test]
    fn an_account_that_stops_working_keeps_its_videos_next_to_other_problems() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = with_worker(temp.path(), "exit 1", &[]);
        let video = temp.path().join("a.mp4");
        let sites = [Site::Rumble, Site::Vk];
        let ctx = egui::Context::default();
        let message = [
            format!(
                "{} is ready, but is not on Rumble: too long. Upload it later with x",
                video.display()
            ),
            format!("{} any more: no", uploads::not_connected(Site::Vk)),
        ]
        .join(". Another website: ");
        for task in [Task::Upload, Task::Create] {
            app.tube.left.clear();
            app.tube.accounts.extend(sites);
            app.send_ready(sites.into_iter().collect(), vec![video.clone()]);
            app.create.sends = sites.into_iter().collect();
            app.task = task;
            let failed = Outcome::Failed {
                message: message.clone(),
                log: String::new(),
                paths: vec![video.clone()],
                details: Vec::new(),
            };
            let mut job = Job::start(&app.program, &[], None, &ctx).unwrap();
            app.heard(&mut job, &failed);
            assert!(app.tube.has(Site::Rumble) && !app.tube.has(Site::Vk));
            for site in sites {
                assert_eq!(app.tube.left(site), std::slice::from_ref(&video));
            }
            // What the user uploads does not depend on those.
            app.create.others = Site::Rutube.into();
            app.outcome = Some(failed);
            frame_of(&mut app, &ctx, 3000.0, Vec::new());
            let shapes = frame_of(&mut app, &ctx, 3000.0, Vec::new());
            let shown = shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Text(text)
                    if text.galley.text() == "Now upload it to Rutube")
            });
            assert_eq!(shown, task == Task::Create);
        }
    }

    #[test]
    fn every_problem_with_an_upload_leaves_the_videos_useful() {
        let rumble = |fate: Fate| format!("a.mp4 {}: no", fate.text(Site::Rumble));
        // Also when it is there, and only the link is missing.
        for message in [
            rumble(Fate::There),
            rumble(Fate::Unknown),
            rumble(Fate::NotThere),
            format!("a.mp4 {}: no", youtube::NOT_THERE),
            format!("{} any more: no", uploads::not_connected(Site::Vk)),
            format!("these videos {} Rumble: a.mp4", uploads::NOT_SENT),
        ] {
            assert!(tube::is_about_uploads(&message), "{message}");
        }
        assert!(!tube::is_about_uploads("the disk is full"));
    }

    #[cfg(unix)]
    #[test]
    fn a_website_that_fails_says_nothing_about_the_others() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = with_worker(temp.path(), "exit 1", &[]);
        let [a, b] = ["a.mp4", "b.mp4"].map(|name| temp.path().join(name));
        for site in [Site::Odysee, Site::Vk] {
            app.tube.accounts.insert(site);
        }
        app.tube.connected = true;
        let to = [Site::YouTube, Site::Odysee, Site::Vk];
        app.send_ready(to.into_iter().collect(), vec![a.clone(), b.clone()]);
        app.task = Task::Upload;
        // These are everywhere, except for one website each.
        app.tube.links = vec![
            (
                Site::YouTube,
                a.clone(),
                "https://youtu.be/abcdefghijk".into(),
            ),
            (
                Site::YouTube,
                b.clone(),
                "https://youtu.be/bbcdefghijk".into(),
            ),
            (
                Site::Odysee,
                a.clone(),
                "https://odysee.com/@me:1/a:1".into(),
            ),
        ];
        let problem = |path: &Path, name: &str, why: &str| {
            let path = path.display();
            format!("{path} is ready, but is not on {name}: {why}. Upload it later with x")
        };
        let message = [
            problem(&b, "Odysee", odysee::NO_CHANNEL),
            problem(&a, "VK Video", "too short"),
        ]
        .join(". Another website: ");
        let failed = Outcome::Failed {
            message,
            log: String::new(),
            paths: Vec::new(),
            details: Vec::new(),
        };
        let ctx = egui::Context::default();
        let mut job = Job::start(&app.program, &[], None, &ctx).unwrap();
        app.heard(&mut job, &failed);
        assert!(app.tube.left(Site::YouTube).is_empty());
        assert_eq!(app.tube.left(Site::Odysee), std::slice::from_ref(&b));
        assert_eq!(app.tube.left(Site::Vk), [a, b]);
        app.outcome = Some(failed);
        frame_of(&mut app, &ctx, 3000.0, Vec::new());
        let shapes = frame_of(&mut app, &ctx, 3000.0, Vec::new());
        for text in [
            "On YouTube",
            "On Odysee",
            "Not on Odysee yet",
            "Not on VK Video yet",
            "Make a channel",
            &uploads::afterwards(Site::YouTube),
        ] {
            find(&shapes, text);
        }
        let Some(Outcome::Failed { message, .. }) = &app.outcome else {
            unreachable!()
        };
        let (_, text) = explain(message);
        assert!(
            text.contains("Odysee") && text.contains("too short"),
            "{text}"
        );
    }

    #[test]
    fn a_video_that_is_ready_can_go_to_every_account() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        let ctx = egui::Context::default();
        for (site, to) in [
            (Site::YouTube, "--to=youtube=unlisted"),
            (Site::Odysee, "--to=odysee=unlisted"),
            (Site::Vk, "--to=vk=unlisted"),
            (Site::Rumble, "--to=rumble=public"),
        ] {
            app.create.choose_sites(site.into());
            app.create.sends = app.create.others;
            match site {
                Site::YouTube => app.tube.connected = true,
                site => assert!(app.tube.accounts.insert(site)),
            }
            frame_of(&mut app, &ctx, 3000.0, Vec::new());
            let shapes = frame_of(&mut app, &ctx, 3000.0, Vec::new());
            find(&shapes, places::READY);
            app.send_ready(site.into(), vec!["a.mp4".into()]);
            assert_eq!(app.tube.arguments(Task::Upload).unwrap()[1], to);
        }
        frame_of(&mut app, &ctx, 3000.0, Vec::new());
        find(
            &frame_of(&mut app, &ctx, 3000.0, Vec::new()),
            "Connected: YouTube, Odysee, Rumble, VK Video.",
        );
    }

    #[test]
    fn vk_and_rumble_say_what_they_need() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.dropped(temp.path().join("notes.txt"));
        let calibration = temp.path().join("calibration");
        let has = |app: &App, text: &str| {
            let arguments = app.create.arguments(&calibration).unwrap();
            arguments.iter().any(|argument| argument == text)
        };
        let ctx = egui::Context::default();
        let shows = |app: &mut App, text: &str| {
            frame_of(app, &ctx, 3000.0, Vec::new());
            find(&frame_of(app, &ctx, 3000.0, Vec::new()), text);
        };
        app.create.choose_sites(Site::Vk.into());
        assert!(has(&app, "--vk=unlisted") && has(&app, "--online"));
        shows(&mut app, "Type the number of your VK app first");
        app.tube.app = "51234567".to_owned();
        shows(&mut app, "Paste the address of the page of VK first");
        app.tube
            .secrets
            .insert(Site::Vk, Zeroizing::new("secret".to_owned()));
        shows(&mut app, "Connect VK Video");
        // The secret is not in the list of programs that everybody can see.
        assert_eq!(
            app.tube.arguments(Task::ConnectTo(Site::Vk)).unwrap(),
            ["vk", "connect", "--app=51234567"]
        );
        app.tube.accounts.insert(Site::Vk);
        shows(&mut app, "Create video");

        // Everybody can see videos on Rumble, so it does not go by itself.
        app.create.choose_sites(Site::Rumble.into());
        assert!(app.create.targets().is_empty() && has(&app, "--site=rumble"));
        app.create.sends = Site::Rumble.into();
        shows(
            &mut app,
            "Everybody can see the video there, with the name of the file.",
        );
        assert!(has(&app, "--rumble"));
        shows(&mut app, "Paste your key from Rumble first");
        app.send_ready(Site::Rumble.into(), vec!["a.mp4".into()]);
        assert_eq!(
            app.tube.arguments(Task::Upload).unwrap()[1],
            "--to=rumble=public"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_secret_goes_to_the_worker_without_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let seen = temp.path().join("seen");
        let script = format!("echo \"$password $*\" > '{}'", seen.display());
        let mut app = with_worker(temp.path(), &script, &[]);
        app.tube
            .secrets
            .insert(Site::Rumble, Zeroizing::new("very-secret".to_owned()));
        let ctx = egui::Context::default();
        app.start(Task::ConnectTo(Site::Rumble), &ctx);
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        let seen = fs::read_to_string(seen).unwrap();
        assert!(seen.starts_with("very-secret rumble connect"));
        assert_eq!(seen.matches("very-secret").count(), 1);
    }

    #[test]
    fn a_login_is_only_used_where_it_helps() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.tab = Tab::Restore;
        app.restore.links = "https://www.bilibili.com/video/BV13x41117TL".to_owned();
        app.restore.login = Some(Browser::Firefox);
        let ctx = egui::Context::default();
        frame(&mut app, &ctx, Vec::new());
        find(&frame(&mut app, &ctx, Vec::new()), "Use my login in");
        let arguments = app.restore.arguments(Task::Restore).unwrap();
        assert!(
            arguments
                .iter()
                .any(|argument| argument == "--login-from=firefox")
        );
        app.restore.links = "https://youtu.be/abcdefghijk".to_owned();
        frame(&mut app, &ctx, Vec::new());
        assert_eq!(app.restore.login, None);
    }

    #[cfg(unix)]
    #[test]
    fn the_window_waits_for_youtube() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.program = temp.path().join("worker");
        let script = "#!/bin/sh\nread password\nprintf '@wait\\t3600\\t9000\\tYouTube has now\\t360p\\n' >&2\nread line\necho \"Error: $line\" >&2\nexit 1\n";
        crate::common::make_script(&app.program, script);
        let ctx = egui::Context::default();
        app.task = Task::Restore;
        app.job = Some(Job::start(&app.program, &[], None, &ctx).unwrap());
        let waiting = |app: &App| {
            let job = app.job.as_ref().unwrap();
            matches!(job.stage(), Stage::Waiting(_))
        };
        let since = Instant::now();
        while !waiting(&app) {
            assert!(since.elapsed() < Duration::from_secs(20));
            assert!(app.job.as_mut().unwrap().poll().is_none());
            std::thread::sleep(Duration::from_millis(10));
        }
        frame_of(&mut app, &ctx, 2000.0, Vec::new());
        let shapes = frame_of(&mut app, &ctx, 2000.0, Vec::new());
        for text in [
            "YouTube is still working on this video",
            "360p",
            "Do not wait",
        ] {
            find(&shapes, text);
        }
        let (fraction, text) = stage_text(app.job.as_ref().unwrap());
        assert_eq!(fraction, Some(0.4));
        assert_eq!(text, "about 1 h 30 min left (an estimate)");
        app.job.as_mut().unwrap().hurry();
        let outcome = loop {
            assert!(since.elapsed() < Duration::from_secs(20));
            if let Some(outcome) = app.job.as_mut().unwrap().poll() {
                break outcome;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(matches!(outcome, Outcome::Failed { message, .. } if message == "now"));
    }

    #[cfg(unix)]
    #[test]
    fn a_video_that_odysee_refuses_can_be_sent_again() {
        let temp = tempfile::tempdir().unwrap();
        let video = temp.path().join("a.mp4");
        fs::write(&video, "x").unwrap();
        let script = format!(
            "echo 'Error: the video {} {}: too short. Upload it later' >&2; exit 1",
            video.display(),
            "is ready, but is not on Odysee"
        );
        let mut app = with_worker(temp.path(), &script, &[]);
        app.tube.accounts.insert(Site::Odysee);
        app.create.choose_sites(Site::Odysee.into());
        app.create.public = Site::Odysee.into();
        app.send_ready(Site::Odysee.into(), vec![video.clone()]);
        let ctx = egui::Context::default();
        app.start(Task::Upload, &ctx);
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        assert_eq!(app.tube.left(Site::Odysee), std::slice::from_ref(&video));
        // The links of another website say nothing about this one.
        let link = "https://youtu.be/abcdefghijk".to_owned();
        app.tube.links = vec![(Site::YouTube, video.clone(), link)];
        assert_eq!(app.tube.left(Site::Odysee), std::slice::from_ref(&video));
        frame(&mut app, &ctx, Vec::new());
        find(
            &frame(&mut app, &ctx, Vec::new()),
            "Your video is ready, but not on Odysee yet",
        );
        find(&frame(&mut app, &ctx, Vec::new()), "Upload to Odysee");
        let arguments = app.tube.arguments(Task::Upload).unwrap();
        assert_eq!(arguments[1], "--to=odysee=public");
        for (problem, button) in [
            (odysee::NO_CHANNEL, "Make a channel"),
            (odysee::NO_ACCOUNT, "Make an account"),
        ] {
            assert!(tube::is_stuck(problem) && tube::cure(problem).unwrap().0 == button);
            assert!(!explain(problem).0.is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_video_that_is_there_is_not_offered_again() {
        let temp = tempfile::tempdir().unwrap();
        let videos = [temp.path().join("a.mp4"), temp.path().join("b.mp4")];
        let ctx = egui::Context::default();
        let not = "is ready, but is not on Odysee: too short. Upload it later with x";
        // The second try published the first one, but gave no link. The path
        // of the other one is a part of its path.
        let there = Path::new("/backup").join(videos[0].strip_prefix("/").unwrap());
        for end in [
            format!("echo 'Error: {} {not}' >&2; exit 1", videos[1].display()),
            // Somebody stopped it, so there is no message.
            "read -r wait; exit 1".to_owned(),
        ] {
            let script = format!(
                "printf '@there\\todysee\\t%s\\n@progress\\t1\\t9\\n' '{}' >&2\n{end}",
                there.display()
            );
            let mut app = with_worker(temp.path(), &script, &[]);
            app.tube.accounts.insert(Site::Odysee);
            let all = [&videos[..], std::slice::from_ref(&there)].concat();
            app.tube.left = all
                .iter()
                .map(|path| (Site::Odysee, path.clone()))
                .collect();
            app.send_ready(Site::Odysee.into(), all);
            app.start(Task::Upload, &ctx);
            if end.starts_with("read") {
                frames_until(&mut app, &ctx, |app| {
                    matches!(app.job.as_ref().unwrap().stage(), Stage::Working { .. })
                });
                app.job.as_mut().unwrap().cancel();
            }
            frames_until(&mut app, &ctx, |app| app.job.is_none());
            assert_eq!(app.tube.left(Site::Odysee), videos);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_video_that_may_be_there_needs_a_look_first() {
        let temp = tempfile::tempdir().unwrap();
        let videos = [temp.path().join("a.mp4"), temp.path().join("b.mp4")];
        let [a, b] = videos.each_ref().map(|path| path.display());
        let text = |fate: Fate| fate.text(Site::Rumble);
        let script = format!(
            "printf '@maybe\\trumble\\t%s\\n' '{a}' >&2
            echo 'Error: {a} {}: no answer; {b} {}: too short' >&2; exit 1",
            text(Fate::Unknown),
            text(Fate::NotThere)
        );
        let ctx = egui::Context::default();
        for (answer, left) in [("It is there", &videos[1..]), ("It is not there", &videos)] {
            let mut app = with_worker(temp.path(), &script, &[]);
            app.tube.accounts.insert(Site::Rumble);
            app.create.choose_sites(Site::Rumble.into());
            app.create.public = Site::Rumble.into();
            app.send_ready(Site::Rumble.into(), videos.to_vec());
            app.start(Task::Upload, &ctx);
            frames_until(&mut app, &ctx, |app| app.job.is_none());
            let shows = |app: &mut App, text: &str| {
                frame_of(app, &ctx, 3000.0, Vec::new());
                let shapes = frame_of(app, &ctx, 3000.0, Vec::new());
                shapes.iter().any(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Text(shape) if shape.galley.text() == text)
                })
            };
            // The button for the other one does not send this one.
            assert!(shows(&mut app, "May already be on Rumble"));
            assert!(shows(&mut app, "Not on Rumble yet"));
            app.tube.left.retain(|(_, path)| *path == videos[0]);
            assert!(!shows(&mut app, "Upload to Rumble"));
            app.tube.left.push((Site::Rumble, videos[1].clone()));
            click(&mut app, &ctx, answer);
            assert!(!shows(&mut app, "May already be on Rumble"));
            assert!(shows(&mut app, "Upload to Rumble"));
            assert_eq!(app.tube.left(Site::Rumble), left);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_login_link_can_be_copied_instead() {
        let temp = tempfile::tempdir().unwrap();
        // Without the option, this shows no page.
        let script = "case \"$*\" in *--no-browser*)
            printf '@page\\thttps://example.com/login\\n' >&2;; esac
            printf '@progress\\t1\\t9\\n' >&2; read -r wait; exit 1";
        let mut app = with_worker(temp.path(), script, &[10]);
        app.tube.registered = true;
        app.create.choose_sites(Site::YouTube.into());
        let ctx = egui::Context::default();
        let working = |app: &App| {
            let stage = app.job.as_ref().map(Job::stage);
            matches!(stage, Some(Stage::Working { .. }))
        };
        let stop = |app: &mut App| {
            app.job.as_mut().unwrap().cancel();
            frames_until(app, &ctx, |app| app.job.is_none());
        };
        app.tube.copy = true;
        app.start(Task::Connect, &ctx);
        frames_until(&mut app, &ctx, working);
        // It is copied once, and not in every frame.
        frame(&mut app, &ctx, Vec::new());
        assert_eq!(app.copied.as_deref(), Some("https://example.com/login"));
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "Copy it again");
        find(&shapes, "Open it in my browser");
        stop(&mut app);
        // The next time, the browser opens again.
        app.start(Task::Connect, &ctx);
        frames_until(&mut app, &ctx, working);
        assert!(app.copied.is_none());
        assert!(app.job.as_ref().unwrap().page().is_none());
        stop(&mut app);
    }

    #[cfg(unix)]
    #[test]
    fn a_video_that_may_be_there_is_known_after_a_stop() {
        let temp = tempfile::tempdir().unwrap();
        let [a, b] = ["a.mp4", "b.mp4"].map(|name| temp.path().join(name));
        // The first one got no answer, and the second one did not arrive.
        let script = format!(
            "printf '@maybe\\trumble\\t%s\\n' '{0}' '{1}' >&2
            printf '@absent\\trumble\\t%s\\n@progress\\t1\\t9\\n' '{1}' >&2
            read -r wait; exit 1",
            a.display(),
            b.display()
        );
        let mut app = with_worker(temp.path(), &script, &[]);
        app.tube.accounts.insert(Site::Rumble);
        app.create.choose_sites(Site::Rumble.into());
        app.create.public = Site::Rumble.into();
        app.create.sends = Site::Rumble.into();
        let ctx = egui::Context::default();
        let choose = |app: &mut App, videos: &[&PathBuf]| {
            let (sender, receiver) = std::sync::mpsc::channel();
            let videos = videos.iter().map(|path| path.to_path_buf()).collect();
            sender.send(Some(videos)).unwrap();
            app.dialog = Some((Field::Upload, receiver));
            frame(app, &ctx, Vec::new());
        };
        let stop = |app: &mut App| {
            frames_until(app, &ctx, |app| {
                matches!(app.job.as_ref().unwrap().stage(), Stage::Working { .. })
            });
            app.job.as_mut().unwrap().cancel();
            frames_until(app, &ctx, |app| app.job.is_none());
        };
        choose(&mut app, &[&a, &b]);
        stop(&mut app);
        let to = Sites::from(Site::Rumble);
        assert!(app.tube.doubt(to, std::slice::from_ref(&a)).is_some());
        assert!(app.tube.doubt(to, std::slice::from_ref(&b)).is_none());
        // Nothing starts before somebody looked.
        choose(&mut app, &[&b, &a]);
        assert!(app.job.is_none());
        assert!(
            app.notice
                .as_ref()
                .unwrap()
                .contains("may already be on Rumble")
        );
        click(&mut app, &ctx, "It is not there");
        assert!(app.tube.doubt(to, std::slice::from_ref(&a)).is_none());
        choose(&mut app, &[&b, &a]);
        assert!(app.job.is_some());
        stop(&mut app);
    }

    #[test]
    fn a_ready_video_waits_while_somebody_connects_again() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.dropped(temp.path().join("notes.txt"));
        app.create.choose_sites(Site::Rumble.into());
        app.create.sends = Site::Rumble.into();
        // The key stopped working after the video was made.
        let video = temp.path().join("notes.mp4");
        app.task = Task::Upload;
        app.tube.left.push((Site::Rumble, video.clone()));
        let failed = |message: &str| Outcome::Failed {
            message: message.to_owned(),
            log: String::new(),
            paths: Vec::new(),
            details: Vec::new(),
        };
        app.outcome = Some(failed("it did not work"));
        let ctx = egui::Context::default();
        let shows = |app: &mut App, text: &str| {
            frame_of(app, &ctx, 3000.0, Vec::new());
            find(&frame_of(app, &ctx, 3000.0, Vec::new()), text);
        };
        // The key can be typed right there, so nobody has to go back.
        shows(&mut app, "Your key from Rumble");
        // It says why the button does not work yet.
        shows(&mut app, "Paste your key from Rumble first");
        shows(&mut app, "Connect Rumble");
        // That can fail too. An old account on the disk changes nothing.
        app.task = Task::ConnectTo(Site::Rumble);
        app.account_changed(&failed("that is not a key"));
        assert!(!app.tube.accounts.contains(&Site::Rumble));
        app.task = Task::ConnectTo(Site::Odysee);
        app.account_changed(&failed(odysee::NO_CHANNEL));
        assert!(app.tube.accounts.contains(&Site::Odysee));
        // YouTube says nothing about the others.
        app.task = Task::Disconnect;
        app.account_changed(&failed("it did not work"));
        assert!(app.tube.accounts.contains(&Site::Odysee));
        assert!(!app.tube.accounts.contains(&Site::Rumble));
        app.task = Task::ConnectTo(Site::Rumble);
        app.tube.accounts.insert(Site::Rumble);
        shows(&mut app, "Upload to Rumble");
        assert_eq!(app.tube.left(Site::Rumble), [video]);
    }

    #[test]
    fn one_video_is_no_choice_for_a_website() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.dropped(temp.path().join("notes.txt"));
        app.create.choose_sites(Site::Rumble.into());
        app.create.split = None;
        let ctx = egui::Context::default();
        frame(&mut app, &ctx, Vec::new());
        assert_eq!(app.create.split, Some(Split::Sites(Site::Rumble.into())));
        app.create.choose_sites(Sites::default());
        frame(&mut app, &ctx, Vec::new());
        assert_eq!(app.create.split, None);
    }

    #[test]
    fn it_can_be_uncertain_whether_a_video_arrived() {
        let message = "a.mp4 is ready, but it is not certain whether it is on Rumble: look at your videos there before you try again. Upload it later with \"x\"";
        let (title, text) = explain(message);
        assert!(title.contains("look whether"));
        assert!(text.ends_with("look at your videos there before you try again."));
    }

    #[test]
    fn the_window_shows_how_to_register_at_google() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        app.dropped(dir.join("notes.txt"));
        app.create.upload = Some(Privacy::Unlisted);
        let ctx = egui::Context::default();
        click(&mut app, &ctx, "Set up YouTube");
        for number in 1..youtube::setup::STEPS.len() {
            assert_eq!(app.tube.setup, Some(number - 1));
            let shapes = frame(&mut app, &ctx, Vec::new());
            let title = youtube::setup::STEPS[number - 1].title;
            find(&shapes, &format!("Step {number} of 5: {title}"));
            click(&mut app, &ctx, "Next");
        }
        // Something else is not the file.
        app.dropped_all(vec![dir.join("notes.txt")]);
        assert!(app.notice.is_some() && app.tube.client.is_none());
        assert_eq!(app.create.input, Some(dir.join("notes.txt")));
        let client = r#"{"installed":{"client_id":"a","client_secret":"b"}}"#;
        fs::write(dir.join("client.json"), client).unwrap();
        app.dropped_all(vec![dir.join("client.json")]);
        assert!(app.notice.is_none());
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "Found: client.json");
        find(&shapes, "Connect YouTube");
        click(&mut app, &ctx, "Stop");
        assert!(app.tube.setup.is_none() && app.tube.client.is_none());
    }

    #[test]
    fn the_window_helps_to_confirm_a_phone_number() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.settings_folder = Some(temp.path().join("settings"));
        app.create.upload = Some(Privacy::Unlisted);
        app.tube.connected = true;
        // As after an upload, where nothing else is in the way.
        app.task = Task::Create;
        app.outcome = Some(Outcome::Done {
            paths: vec![temp.path().join("game.mp4")],
            details: Vec::new(),
            files: Vec::new(),
        });
        let ctx = egui::Context::default();
        click(&mut app, &ctx, "Help me confirm it");
        frame(&mut app, &ctx, Vec::new());
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "Open the page");
        click(&mut app, &ctx, "It is confirmed");
        assert!(Settings::load(&temp.path().join("settings")).phone);
        let shapes = frame(&mut app, &ctx, Vec::new());
        let asks = |clipped: &egui::epaint::ClippedShape| matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == "It is confirmed");
        assert!(!shapes.iter().any(asks));
        // Another account can have another number.
        app.task = Task::Disconnect;
        app.account_changed(&Outcome::Cancelled);
        assert!(!app.settings.phone);
        app.tube.setup = Some(youtube::setup::CONFIRM);
        app.outcome = None;
        click(&mut app, &ctx, "My phone number is confirmed");
        assert!(app.settings.phone);
    }

    #[cfg(unix)]
    #[test]
    fn an_account_that_stopped_working_takes_its_phone_number_along() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings");
        let problem = youtube::account::NOT_CONNECTED;
        let script = format!("echo 'Error: {problem}' >&2; exit 1");
        let mut app = with_worker(temp.path(), &script, &[10]);
        app.settings_folder = Some(settings.clone());
        app.settings.phone = true;
        app.remember();
        app.tube.connected = true;
        let ctx = egui::Context::default();
        app.start(Task::Create, &ctx);
        frames_until(&mut app, &ctx, |app| app.outcome.is_some());
        assert!(!app.tube.connected && !app.settings.phone);
        assert!(!Settings::load(&settings).phone);
    }

    #[cfg(unix)]
    #[test]
    fn a_video_that_is_ready_is_uploaded_without_making_it_again() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let video = dir.join("0.mp4").display().to_string();
        let problem = format!(
            "Error: 0.mp4 {}: {}; make one. Upload it later",
            youtube::NOT_THERE,
            youtube::NO_CHANNEL
        );
        let script = format!("printf '@done\\t{video}\\n' >&2; echo '{problem}' >&2; exit 1");
        let mut app = with_worker(dir, &script, &[10, 20]);
        app.tube.connected = true;
        let ctx = egui::Context::default();
        app.start(Task::Create, &ctx);
        frames_until(&mut app, &ctx, |app| app.outcome.is_some());
        // The second file would end in the same way.
        assert_eq!(app.create.waiting.len(), 1);
        frame(&mut app, &ctx, Vec::new());
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "Your video is ready, but not on YouTube yet");
        find(&shapes, "Make a channel");
        let script = "#!/bin/sh\necho \"$@\" > asked\nprintf '@link\\tyoutube\\tVIDEO\\thttps://youtu.be/a\\n@done\\tVIDEO\\n' >&2";
        let script = script.replace("VIDEO", &video);
        let script = script.replace("asked", &dir.join("asked").display().to_string());
        crate::common::make_script(&app.program, script);
        click(&mut app, &ctx, "Upload to YouTube");
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        let asked = fs::read_to_string(dir.join("asked")).unwrap();
        assert_eq!(
            asked.trim(),
            format!("upload --to=youtube=unlisted {video}")
        );
        assert!(matches!(app.outcome, Some(Outcome::Done { .. })));
        assert!(app.tube.left(Site::YouTube).is_empty());
        // The second file still has to be made.
        click(&mut app, &ctx, "Back");
        assert_eq!(app.create.input, Some(dir.join("1.txt")));
        assert!(app.create.waiting.is_empty() && app.outcome.is_none());
    }

    #[test]
    fn files_that_were_chosen_for_a_video_are_added_at_once() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        app.choose(Field::Video, dir.join("game.mp4"));
        for (path, starts) in [("missing.txt", false), ("notes.txt", true)] {
            let (sender, receiver) = channel();
            app.tab = Tab::Restore;
            app.task = Task::Describe;
            app.dialog = Some((Field::PackFiles, receiver));
            sender.send(Some(vec![dir.join(path)])).unwrap();
            frame(&mut app, &egui::Context::default(), Vec::new());
            assert_eq!(app.task == Task::Add, starts, "{path}");
            assert!(app.restore.extra.is_empty());
        }
    }

    #[test]
    fn several_files_wait_for_each_other() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        let files = ["notes.txt", "game.mp4"].map(|name| dir.join(name));
        app.dropped_all(files.to_vec());
        assert_eq!(app.create.input.as_ref(), Some(&files[0]));
        assert_eq!(app.create.waiting, [files[1].clone()]);
        // The same file does not come twice.
        app.choose_all(
            Field::AddInput,
            vec![files[0].clone(), files[1].clone(), dir.join("missing")],
        );
        assert_eq!(app.create.waiting.len(), 1);
        assert!(app.notice.is_some());
        app.dropped_all(vec![files[1].clone()]);
        assert!(app.create.waiting.is_empty());

        app.tab = Tab::Restore;
        app.dropped_all(files.to_vec());
        for (task, words) in [(Task::Restore, 5), (Task::Check, 3), (Task::Describe, 2)] {
            use clap::Parser;
            let arguments = app.restore.arguments(task).unwrap();
            assert_eq!(arguments.len(), words);
            let program = OsString::from("file2video");
            crate::Cli::try_parse_from(std::iter::once(program).chain(arguments)).unwrap();
        }
    }

    /// Shows one frame, and returns what it draws.
    fn frame(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        frame_of(app, ctx, 760.0, events)
    }

    /// A frame in a window of another height.
    fn frame_of(
        app: &mut App,
        ctx: &egui::Context,
        height: f32,
        events: Vec<egui::Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Default::default(),
                egui::vec2(620.0, height),
            )),
            events,
            ..Default::default()
        };
        let mut window = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut window));
        output.textures_delta.clear();
        output.shapes
    }

    fn find(shapes: &[egui::epaint::ClippedShape], label: &str) -> egui::Pos2 {
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(clipped.shape.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("the text is visible")
    }

    #[test]
    fn the_queue_can_be_dragged_into_another_order() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        let files = ["a.txt", "b.txt", "c.txt"].map(|name| dir.join(name));
        for file in &files {
            fs::write(file, "text").unwrap();
        }
        app.dropped_all(files.to_vec());
        let ctx = egui::Context::default();
        Look::default().apply(&ctx);
        frame(&mut app, &ctx, vec![]);
        let shapes = frame(&mut app, &ctx, vec![]);
        // The dots are left of the number.
        let row = |number: &str| find(&shapes, number) - egui::vec2(18.0, 0.0);
        let (from, to) = (row("3."), row("1."));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        for event in [
            egui::Event::PointerMoved(from),
            button(from, true),
            egui::Event::PointerMoved(from - egui::vec2(0.0, 12.0)),
            egui::Event::PointerMoved(to),
            egui::Event::PointerMoved(to),
            button(to, false),
        ] {
            frame(&mut app, &ctx, vec![event]);
        }
        assert_eq!(app.create.input.as_ref(), Some(&files[2]));
        assert_eq!(app.create.waiting, files[..2]);
        // The first one gives the video its name.
        assert_eq!(app.create.output, Some(dir.join("c.mp4")));
        // The dots have the focus now, and the keys work too.
        frame(&mut app, &ctx, vec![]);
        let key = egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(&mut app, &ctx, vec![key]);
        let order: Vec<_> = app.create.input.iter().chain(&app.create.waiting).collect();
        assert_eq!(order, [&files[0], &files[2], &files[1]]);
    }

    #[test]
    fn the_tour_shows_every_part_and_can_be_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        let folder = temp.path().join("settings");
        app.settings_folder = Some(folder.clone());
        app.tour = Some(Tour::default());
        let ctx = egui::Context::default();
        for _ in 0..6 {
            click(&mut app, &ctx, "Next");
            assert!(!Settings::load(&folder).toured);
        }
        frame(&mut app, &ctx, vec![]);
        assert!(app.tab == Tab::Restore);
        click(&mut app, &ctx, "Next");
        click(&mut app, &ctx, "Start");
        assert!(app.tour.is_none() && app.tab == Tab::Create);
        assert!(Settings::load(&folder).toured);
        click(&mut app, &ctx, "Tour");
        assert!(app.tour.is_some());
        click(&mut app, &ctx, "Skip the tour");
        assert!(app.tour.is_none());
    }

    #[test]
    fn the_chosen_colours_stay() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.settings_folder = Some(temp.path().to_owned());
        let ctx = egui::Context::default();
        click(&mut app, &ctx, "Colours");
        click(&mut app, &ctx, "Black");
        assert_eq!(ctx.global_style().visuals.panel_fill, Color32::BLACK);
        click(&mut app, &ctx, "Ready");
        assert!(!app.painting);
        let saved = Settings::load(temp.path());
        assert_eq!(saved.look.base, theme::Base::Black);
    }

    #[test]
    fn several_files_go_into_one_video() {
        use clap::Parser;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        let files = ["notes.txt", "game.mp4"].map(|name| dir.join(name));
        app.create.together = true;
        app.dropped_all(files.to_vec());
        assert_eq!(app.create.output, Some(dir.join("files.mp4")));
        let arguments = app.create.arguments(&dir.join("calibration")).unwrap();
        assert!(arguments[1..].starts_with(&files.clone().map(OsString::from)));
        let program = OsString::from("file2video");
        crate::Cli::try_parse_from(std::iter::once(program).chain(arguments)).unwrap();
        // They are ready at the same time.
        let ctx = egui::Context::default();
        app.ended(done(), None, &ctx);
        assert!(app.outcome.is_some() && app.job.is_none());
        assert_eq!(app.finished.len(), 1);
        assert_eq!(app.finished[0].sources, files);
    }

    fn done() -> Outcome {
        Outcome::Done {
            paths: Vec::new(),
            details: Vec::new(),
            files: Vec::new(),
        }
    }

    #[test]
    fn a_choice_of_files_is_as_short_as_possible() {
        let names = ["a", "b/c", "b/d", "e/f", "e/g/h", "e/g/i"];
        let files = names.map(|name| (name.to_owned(), 1));
        let choose = |picked: &[usize]| choice(&files, &picked.iter().copied().collect());
        assert!(choose(&[0, 1, 2, 3, 4, 5]).is_empty());
        assert_eq!(choose(&[1]), ["b/c"]);
        assert_eq!(choose(&[0, 1, 2]), ["a", "b"]);
        assert_eq!(choose(&[1, 4, 5]), ["b/c", "e/g"]);
        assert_eq!(choose(&[3, 4, 5]), ["e"]);
    }

    #[test]
    fn a_stopped_video_can_continue_or_start_over() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        let journal = journal::path_for(&dir.join("notes.mp4"));
        fs::write(&journal, "").unwrap();
        app.dropped(dir.join("notes.txt"));
        assert!(app.create.partial);
        app.create.start_over();
        assert!(!app.create.partial && !journal.exists());
        assert_eq!(app.create.output, Some(dir.join("notes.mp4")));
        // Another name is needed when the old job cannot go away.
        fs::create_dir(&journal).unwrap();
        app.create.find_output();
        assert!(app.create.partial);
        app.create.start_over();
        assert!(!app.create.partial);
        assert_eq!(app.create.output, Some(dir.join("notes (new).mp4")));
    }

    #[cfg(unix)]
    #[test]
    fn the_computer_only_goes_off_when_everything_worked() {
        use std::sync::atomic::AtomicU32;
        static OFF: AtomicU32 = AtomicU32::new(0);
        let temp = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let failed = || Outcome::Failed {
            message: "broken".into(),
            paths: Vec::new(),
            log: String::new(),
            details: Vec::new(),
        };
        let ended = |outcome| {
            let mut app = app(temp.path());
            app.power_off = || {
                OFF.fetch_add(1, Ordering::Relaxed);
                Ok(())
            };
            app.shut_down = true;
            app.ended(outcome, None, &ctx);
            app
        };
        assert!(ended(failed()).shut_down_at.is_none());
        assert!(ended(Outcome::Cancelled).shut_down_at.is_none());
        let mut app = ended(done());
        let left = app.shut_down_at.unwrap() - Instant::now();
        assert!(left > Duration::from_secs(50));
        click(&mut app, &ctx, "Keep it on");
        assert!(app.shut_down_at.is_none() && OFF.load(Ordering::Relaxed) == 0);
        let mut app = ended(done());
        app.shut_down_at = Some(Instant::now());
        app.shut_down_question(&egui::Context::default());
        assert_eq!(OFF.load(Ordering::Relaxed), 1);
        assert!(app.shut_down_at.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_pause_reaches_the_worker_and_takes_no_time() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        let ctx = egui::Context::default();
        let script = r#"read password; read a; read b; echo "Error: $a $b" >&2"#;
        let arguments = ["-c".into(), script.into()];
        app.job = Some(Job::start(Path::new("sh"), &arguments, None, &ctx).unwrap());
        click(&mut app, &ctx, "Pause");
        let job = app.job.as_mut().unwrap();
        assert!(job.is_paused());
        let before = job.running();
        std::thread::sleep(Duration::from_millis(300));
        assert!(job.running() - before < Duration::from_millis(100));
        click(&mut app, &ctx, "Continue");
        let job = app.job.as_mut().unwrap();
        assert!(!job.is_paused());
        let outcome = (0..500).find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            job.poll()
        });
        let Some(Outcome::Failed { message, .. }) = outcome else {
            panic!("the worker did not stop");
        };
        assert_eq!(message, "pause continue");
    }

    #[test]
    fn an_unfinished_job_is_found_again() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        let (input, output) = (dir.join("notes.txt"), dir.join("notes.mp4"));
        fs::write(&input, vec![1; 5000]).unwrap();
        let split = Split::Size(2048);
        let mut plan =
            parts::Plan::new(input.as_path().into(), &output, Some((split, 2048)), None).unwrap();
        plan.done(0, false, None).unwrap();
        app.dropped(input.clone());
        let mut earlier = parts::Unfinished {
            set: plan.id(),
            split,
            done: 1,
            gone: [0].into(),
            count: 3,
        };
        assert_eq!(app.create.unfinished, Some(earlier.clone()));
        // Nobody else knows whether that video still exists.
        assert!(app.create.missing().is_some());
        app.create.lost = Some(parts::Fate::Again);
        assert!(app.create.missing().is_none());
        fs::write(plan.path(0), "video").unwrap();
        app.create.find_output();
        earlier.gone.clear();
        assert_eq!(app.create.unfinished, Some(earlier));
        assert!(app.create.missing().is_none() && app.create.lost.is_none());
        assert_eq!(app.create.split, Some(split));
        assert_eq!(app.create.output, Some(output));
        let arguments = app.create.arguments(&dir.join("calibration")).unwrap();
        assert!(arguments.contains(&"2KB".into()));
        // Another file is not split because of that.
        app.dropped(dir.join("game.mp4"));
        assert!(app.create.unfinished.is_none() && app.create.split.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn the_worker_hears_what_happened_to_videos_that_are_gone() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        app.program = dir.join("worker");
        let script = "#!/bin/sh\nread password\necho \"Error: $*\" >&2\nexit 1";
        crate::common::make_script(&app.program, script);
        let (input, output) = (dir.join("notes.txt"), dir.join("notes.mp4"));
        fs::write(&input, vec![1; 5000]).unwrap();
        let split = Some((Split::Size(2048), 2048));
        let mut plan = parts::Plan::new(input.as_path().into(), &output, split, None).unwrap();
        plan.done(0, false, None).unwrap();
        app.dropped(input.clone());
        let ctx = egui::Context::default();
        for (button, answer) in [("I moved them", "moved:1"), ("Make them again", "again:1")] {
            click(&mut app, &ctx, button);
            app.start(Task::Create, &ctx);
            frames_until(&mut app, &ctx, |app| app.outcome.is_some());
            let Some(Outcome::Failed { message, .. }) = app.outcome.take() else {
                panic!("the worker did not fail");
            };
            assert!(
                message.contains(&format!("--missing {answer}@")),
                "{message}"
            );
        }
        // The answer was not about another video, also when as many are gone.
        plan.done(1, false, None).unwrap();
        fs::write(plan.path(1), "video").unwrap();
        app.create.find_output();
        app.create.lost = Some(parts::Fate::Moved);
        fs::rename(plan.path(1), plan.path(0)).unwrap();
        app.start(Task::Create, &ctx);
        frames_until(&mut app, &ctx, |app| app.outcome.is_some());
        let Some(Outcome::Failed { message, .. }) = &app.outcome else {
            panic!("the worker did not fail");
        };
        assert!(!message.contains("--missing"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn a_job_can_end_well_after_its_videos_moved() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.program = temp.path().join("worker");
        crate::common::make_script(&app.program, "#!/bin/sh\nprintf '@moved\\t/a.mp4\\n' >&2");
        app.dropped(temp.path().join("notes.txt"));
        let ctx = egui::Context::default();
        app.start(Task::Create, &ctx);
        frames_until(&mut app, &ctx, |app| app.outcome.is_some());
        assert!(matches!(&app.outcome, Some(Outcome::Done { paths, .. }) if paths.is_empty()));
        click(&mut app, &ctx, "Create another video");
        assert!(app.outcome.is_none());

        // Somebody who cancels does not want the next file.
        let files = ["notes.txt", "game.mp4"].map(|name| temp.path().join(name));
        app.dropped_all(files.to_vec());
        let script = fs::read_to_string(&app.program).unwrap() + "\nsleep 0.3";
        fs::write(&app.program, script).unwrap();
        app.start(Task::Create, &ctx);
        app.job.as_mut().unwrap().cancel();
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        assert!(app.outcome.is_none() && app.finished.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_queue_continues_after_a_failure() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        // Fails for one of the files, like a worker would.
        let program = dir.join("worker");
        let script = r#"#!/bin/sh
case "$2" in *notes.txt) echo "Error: broken" >&2; exit 1;; esac
printf '@done\t%s\n' "$3" >&2"#;
        crate::common::make_script(&program, script);
        app.program = program;
        let files = ["notes.txt", "game.mp4"].map(|name| dir.join(name));
        app.dropped_all(files.to_vec());
        let ctx = egui::Context::default();
        app.start(Task::Create, &ctx);
        for _ in 0..500 {
            std::thread::sleep(Duration::from_millis(10));
            if let Some(outcome) = app.job.as_mut().and_then(Job::poll) {
                app.job = None;
                app.ended(outcome, None, &ctx);
            }
            if app.outcome.is_some() {
                break;
            }
        }
        let problems: Vec<_> = app.finished.iter().map(|file| &file.problem).collect();
        assert_eq!(problems, [&Some("broken".to_owned()), &None]);
        let Some(Outcome::Done { paths, .. }) = &app.outcome else {
            panic!("the second file did not work");
        };
        assert_eq!(paths, &[dir.join("game (2).mp4")]);

        // The log of a queue never goes into a file that was ready before.
        let log = dir.join(crate::log::FILE_NAME);
        fs::write(&log, "my notes").unwrap();
        let mut app = App::new(app.program.clone(), None);
        app.log = true;
        app.dropped_all(vec![log.clone(), files[1].clone()]);
        app.start(Task::Create, &ctx);
        assert_ne!(app.log_file.as_ref(), Some(&log));
        app.ended(done(), None, &ctx);
        assert_eq!(app.create.input.as_ref(), Some(&files[1]));
        assert_ne!(app.log_file.as_ref(), Some(&log));
    }

    #[cfg(unix)]
    #[test]
    fn several_files_are_done_at_the_same_time() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = app(dir);
        app.computer = Computer {
            threads: 4,
            memory: None,
        };
        // Tells when it starts and stops, and asks something for one file.
        let program = dir.join("worker");
        let script = r#"#!/bin/sh
cd "$(dirname "$0")"
read -r password
echo start >> log
case "$2" in *5.txt) printf '@ask\tMay I?\tPlease\n' >&2; read -r answer; echo "$answer" >> answer;; esac
sleep 0.3
case "$2" in *3.txt) echo "Error: broken" >&2; echo stop >> log; exit 1;; esac
echo made > "$3"
echo stop >> log
printf '@done\t%s\n' "$3" >&2"#;
        crate::common::make_script(&program, script);
        app.program = program;
        let mut files: Vec<_> = (0..9).map(|n| dir.join(format!("{n}.txt"))).collect();
        // This one would get the same name.
        files.insert(1, dir.join("1.jpg"));
        for file in &files {
            fs::write(file, "x").unwrap();
        }
        app.dropped_all(files);
        let ctx = egui::Context::default();
        app.start(Task::Create, &ctx);
        let since = Instant::now();
        while app.outcome.is_none() {
            assert!(since.elapsed() < Duration::from_secs(60));
            frame(&mut app, &ctx, Vec::new());
            if let Some(job) = app.job.as_mut().filter(|job| job.question().is_some()) {
                job.answer(true);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.sides.is_empty() && app.create.waiting.is_empty());
        assert_eq!(fs::read_to_string(dir.join("answer")).unwrap(), "yes\n");
        let mut names: Vec<_> = app.finished.iter().map(|file| &file.name[..]).collect();
        names.sort();
        let mut all: Vec<_> = (0..9).map(|n| format!("{n}.txt")).collect();
        all.insert(1, "1.jpg".to_owned());
        assert_eq!(names, all);
        let failed: Vec<_> = app
            .finished
            .iter()
            .filter(|file| file.problem.is_some())
            .collect();
        assert!(failed.len() == 1 && failed[0].name == "3.txt");
        for name in ["0", "1", "1 (2)", "2", "4", "5", "6", "7", "8"] {
            assert!(dir.join(format!("{name}.mp4")).exists(), "{name}");
        }
        let log = fs::read_to_string(dir.join("log")).unwrap();
        let (mut now, mut most) = (0, 0);
        for line in log.lines() {
            now += if line == "start" { 1 } else { -1 };
            most = most.max(now);
        }
        assert!((2..=4).contains(&most), "{most} at the same time");
    }

    /// An app with a worker that does this, and with files of these sizes.
    #[cfg(unix)]
    fn with_worker(dir: &Path, script: &str, sizes: &[u64]) -> App {
        let mut app = app(dir);
        app.computer = Computer {
            threads: 4,
            memory: None,
        };
        let program = dir.join("worker");
        crate::common::make_script(&program, format!("#!/bin/sh\nread -r password\n{script}"));
        app.program = program;
        let files = sizes.iter().enumerate().map(|(index, &size)| {
            let path = dir.join(format!("{index}.txt"));
            fs::File::create(&path).unwrap().set_len(size).unwrap();
            path
        });
        app.dropped_all(files.collect());
        app
    }

    #[cfg(unix)]
    fn frames_until(app: &mut App, ctx: &egui::Context, ready: impl Fn(&App) -> bool) {
        let since = Instant::now();
        while !ready(app) {
            assert!(since.elapsed() < Duration::from_secs(60));
            frame(app, ctx, Vec::new());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_large_file_is_done_alone() {
        let worker = "printf '@progress\\t1\\t9\\n' >&2; read -r wait; exit 1";
        for (size, together) in [(1000, true), (100_000_000, false)] {
            let temp = tempfile::tempdir().unwrap();
            let mut app = with_worker(temp.path(), worker, &[size, 10]);
            let ctx = egui::Context::default();
            app.start(Task::Create, &ctx);
            let working = |app: &App| {
                let stage = app.job.as_ref().map(Job::stage);
                matches!(stage, Some(Stage::Working { .. }))
            };
            frames_until(&mut app, &ctx, working);
            let since = Instant::now();
            frames_until(&mut app, &ctx, |app| {
                !app.sides.is_empty() || !together && since.elapsed().as_millis() > 500
            });
            assert_eq!(app.sides.len(), usize::from(together), "{size}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_queue_that_is_cancelled_stops_completely() {
        // The first file needs time to stop, the second is ready soon, and the
        // third asks something at the same moment.
        let worker = r#"case "$2" in
*0.txt) printf '@progress\t1\t9\n' >&2; read -r wait; sleep 1; exit 1;;
*1.txt) while [ ! -e go ]; do sleep 0.01; done; printf '@done\t%s\n' "$3" >&2; touch made; read -r wait;;
*2.txt) while [ ! -e go ]; do sleep 0.01; done; printf '@ask\tMay I?\tPlease\n' >&2; read -r wait; exit 1;;
esac"#;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let worker = format!("cd '{}'\n{worker}", dir.display());
        let mut app = with_worker(dir, &worker, &[10; 3]);
        let ctx = egui::Context::default();
        app.start(Task::Create, &ctx);
        frames_until(&mut app, &ctx, |app| app.sides.len() == 2);
        app.job.as_mut().unwrap().cancel();
        fs::write(dir.join("go"), "").unwrap();
        frames_until(&mut app, &ctx, |_| dir.join("made").exists());
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        assert!(app.sides.is_empty());
        let ready: Vec<_> = app.finished.iter().map(|file| &file.name).collect();
        assert_eq!(ready, ["1.txt"]);
        assert!(app.finished[0].problem.is_none());
        assert_eq!(app.create.waiting, [dir.join("2.txt")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_comes_after_a_cancel_is_not_lost() {
        let worker = r#"case "$2" in
*0.txt) printf '@progress\t1\t9\n' >&2; read -r wait;;
*1.txt) read -r wait; sleep 0.5; printf '@link\tyoutube\t/b.mp4\thttps://youtu.be/abcdefghijk\n' >&2;;
esac
exit 1"#;
        let temp = tempfile::tempdir().unwrap();
        let mut app = with_worker(temp.path(), worker, &[10; 2]);
        let ctx = egui::Context::default();
        app.start(Task::Create, &ctx);
        frames_until(&mut app, &ctx, |app| app.sides.len() == 1);
        app.job.as_mut().unwrap().cancel();
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        assert!(app.sides.is_empty() && app.tube.links.is_empty());
        frames_until(&mut app, &ctx, |app| app.leaving.is_empty());
        assert_eq!(app.tube.links.len(), 1);
        assert_eq!(app.create.waiting, [temp.path().join("1.txt")]);
    }

    #[cfg(unix)]
    #[test]
    fn the_window_says_what_it_is_busy_with() {
        // Every step waits until the window showed the one before.
        let worker = r#"step() { while [ ! -e "$1" ]; do sleep 0.01; done; }
printf '@phase\tmake\n@live\tFrames\t1 of 9\tSpeed now\t5 fps\n@tube\tyoutube\t9\t5\t10\tPieces\t1 of 2\n' >&2
step a; printf '@phase\tcheck\n@live\tFrames\t2 of 9\n' >&2
step b; printf '@item\t2\t2\t/b.mp4\n@phase\tmake\n@live\tFrames\t3 of 9\n' >&2
step c; printf '@phase\tcheck\n@live\tFrames\t4 of 9\n@phase\tupload\n@tube\tyoutube\t9\t7\t10\tPieces\t2 of 2\n' >&2
read -r wait; exit 1"#;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut app = with_worker(dir, &format!("cd '{}'\n{worker}", dir.display()), &[10]);
        app.create.choose_sites(Site::YouTube.into());
        let ctx = egui::Context::default();
        app.start(Task::Create, &ctx);
        let shows = |app: &mut App, there: &[&str], gone: &[&str]| {
            let since = Instant::now();
            loop {
                let shapes = frame(app, &ctx, Vec::new());
                let has = |text: &&str| {
                    shapes.iter().any(|clipped| match &clipped.shape {
                        egui::Shape::Text(shape) => shape.galley.text() == *text,
                        _ => false,
                    })
                };
                if there.iter().all(has) && !gone.iter().any(has) {
                    break;
                }
                assert!(since.elapsed() < Duration::from_secs(60), "{there:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let (make, check) = ("Creating your video", "Reading back your video");
        let now = ["1 of 9", "5 fps", ON_YOUTUBE, "1 of 2"];
        shows(&mut app, &[&[make], &now[..]].concat(), &[check]);
        fs::write(dir.join("a"), "").unwrap();
        // The numbers of what is ready stay, but not its last speed.
        let now = [check, "2 of 9", ON_YOUTUBE, "The video is made", "1 of 9"];
        shows(&mut app, &now, &[make, "5 fps"]);
        fs::write(dir.join("b"), "").unwrap();
        // Nothing is left of the video before this one.
        let gone = [check, "The video was read back", "2 of 9", "1 of 9"];
        shows(&mut app, &[make, "3 of 9"], &gone);
        fs::write(dir.join("c"), "").unwrap();
        let now = [ON_YOUTUBE, "2 of 2", "The video was read back", "4 of 9"];
        shows(&mut app, &now, &[make, check, "1 of 2"]);
        app.job.as_mut().unwrap().cancel();
        frames_until(&mut app, &ctx, |app| app.job.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn chosen_videos_wait_until_the_account_works_again() {
        let problem = youtube::account::NOT_CONNECTED;
        let script = format!("echo 'Error: {problem} any more' >&2; exit 1");
        let temp = tempfile::tempdir().unwrap();
        let mut app = with_worker(temp.path(), &script, &[]);
        app.tube.connected = true;
        let video = temp.path().join("a.mp4");
        app.send_ready(Site::YouTube.into(), vec![video.clone()]);
        let ctx = egui::Context::default();
        app.start(Task::Upload, &ctx);
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        assert!(!app.tube.connected);
        assert_eq!(app.tube.left(Site::YouTube), [video]);
    }

    #[cfg(unix)]
    #[test]
    fn links_stay_after_a_cancel_and_a_lost_permission_can_come_back() {
        let worker = r#"printf '@link\tyoutube\t/a.part1of2.mp4\thttps://youtu.be/abcdefghijk\n@progress\t1\t9\n' >&2
read -r wait; exit 1"#;
        let temp = tempfile::tempdir().unwrap();
        let mut app = with_worker(temp.path(), worker, &[10]);
        let ctx = egui::Context::default();
        app.start(Task::Create, &ctx);
        frames_until(&mut app, &ctx, |app| {
            matches!(app.job.as_ref().unwrap().stage(), Stage::Working { .. })
        });
        app.job.as_mut().unwrap().cancel();
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        assert!(app.outcome.is_none());
        let shapes = frame(&mut app, &ctx, Vec::new());
        find(&shapes, "https://youtu.be/abcdefghijk");

        let worker = "echo 'Error: file2video is not connected to YouTube any more' >&2; exit 1";
        let temp = tempfile::tempdir().unwrap();
        let mut app = with_worker(temp.path(), worker, &[10]);
        app.tube.connected = true;
        app.start(Task::Create, &ctx);
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        assert!(matches!(app.outcome, Some(Outcome::Failed { .. })));
        assert!(!app.tube.connected);

        // Only connecting that worked changes what the window knows.
        app.task = Task::Connect;
        for (outcome, before, after) in [
            (Outcome::Cancelled, false, false),
            (Outcome::Cancelled, true, true),
            (
                Outcome::Done {
                    paths: Vec::new(),
                    details: Vec::new(),
                    files: Vec::new(),
                },
                false,
                true,
            ),
        ] {
            app.tube.connected = before;
            app.ended(outcome, None, &ctx);
            assert_eq!(app.tube.connected, after);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_video_stays_open_until_somebody_closes_it() {
        use std::sync::atomic::AtomicUsize;
        static SHOWN: AtomicUsize = AtomicUsize::new(0);
        let temp = tempfile::tempdir().unwrap();
        let mut app = app(temp.path());
        app.show = |path| {
            assert_eq!(path, Path::new("/a folder"));
            SHOWN.fetch_add(1, Ordering::Relaxed);
        };
        let program = temp.path().join("worker");
        let script = r#"#!/bin/sh
printf '@done\t/temporary\n@open\t/a folder\n' >&2
while read -r line; do :; done"#;
        crate::common::make_script(&program, script);
        app.program = program;
        app.choose(Field::Video, temp.path().join("game.mp4"));
        let ctx = egui::Context::default();
        app.tab = Tab::Restore;
        app.start(Task::Open, &ctx);
        let since = Instant::now();
        let mut closed = false;
        while app.job.is_some() {
            assert!(since.elapsed() < Duration::from_secs(30));
            frame(&mut app, &ctx, Vec::new());
            if !closed && app.job.as_ref().is_some_and(|job| job.open().is_some()) {
                frame(&mut app, &ctx, Vec::new());
                closed = true;
                app.job.as_mut().unwrap().cancel();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(closed && app.outcome.is_none());
        assert_eq!(SHOWN.load(Ordering::Relaxed), 1);

        // Somebody cancels just before the files are there.
        let script = script.replace(r"\n@open\t/a folder\n' >&2", "\\n' >&2");
        let script = format!("{script}\nprintf '@open\\t/a folder\\n' >&2; sleep 0.3");
        fs::write(&app.program, script).unwrap();
        app.start(Task::Open, &ctx);
        frame(&mut app, &ctx, Vec::new());
        app.job.as_mut().unwrap().cancel();
        frames_until(&mut app, &ctx, |app| app.job.is_none());
        assert_eq!(SHOWN.load(Ordering::Relaxed), 1);
    }

    /// Draws the window and clicks on a label, as soon as it is there.
    fn click(app: &mut App, ctx: &egui::Context, label: &str) {
        Look::default().apply(ctx);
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
            app.job = Some(Job::start(Path::new("cat"), &[], None, &ctx).unwrap());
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
            app.job = Some(Job::start(Path::new("sh"), &arguments, None, &ctx).unwrap());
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
