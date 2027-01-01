//! A short tour of the window, which marks the part that it talks about.

use super::{Tab, accent, hint, primary};
use eframe::egui::{self, Align, Color32, Id, Layout, RichText, Sense, Vec2};

struct Step {
    tab: Tab,
    /// The title of the card that is marked.
    card: &'static str,
    title: &'static str,
    text: &'static str,
}

const STEPS: [Step; 8] = [
    Step {
        tab: Tab::Create,
        card: "",
        title: "Welcome to file2video",
        text: "This program stores any file in a video, and gets exactly the same file back later. This tour takes a minute.",
    },
    Step {
        tab: Tab::Create,
        card: "Files to store",
        title: "Choose what to store",
        text: "Drop files or folders on the window. They can go into one video together, or each get their own. Drag them to change the order.",
    },
    Step {
        tab: Tab::Create,
        card: "Websites (optional)",
        title: "Put it on websites",
        text: "Tick one or more websites, such as YouTube and Odysee. file2video makes one video that fits on all of them, and can upload it to four of them at the same time. The first time, it helps you to connect your account. Later, the link is enough to get your file back.",
    },
    Step {
        tab: Tab::Create,
        card: "Kind of video",
        title: "Choose how it looks",
        text: "Compact is the smallest and fastest, and looks like noise. Stealth hides your file in a video that you choose.",
    },
    Step {
        tab: Tab::Create,
        card: "Password (optional)",
        title: "Lock it",
        text: "With a password, nobody else can restore the file. Nobody can recover a lost password, so keep it somewhere safe.",
    },
    Step {
        tab: Tab::Create,
        card: "Extra",
        title: "Be certain",
        text: "Let file2video read the video back before you delete the original. Large files can be spread over several videos.",
    },
    Step {
        tab: Tab::Restore,
        card: "Videos made with file2video",
        title: "Get your files back",
        text: "Drop a video here. You can restore everything, or first look at what is in it and pick the files that you need.",
    },
    Step {
        tab: Tab::Create,
        card: "",
        title: "That is all",
        text: "Press \"Colours\" at the top to choose how the window looks. \"Tour\" shows this again.",
    },
];

fn marked() -> Id {
    Id::unique("tour")
}

/// Whether the tour talks about this card, and whether that just started.
pub fn marks(ui: &egui::Ui, card: &str) -> Option<bool> {
    let (current, new) = ui.data(|data| data.get_temp::<(&'static str, bool)>(marked()))?;
    (current == card).then_some(new)
}

#[derive(Default)]
pub struct Tour {
    step: usize,
    /// The step that was already shown.
    shown: Option<usize>,
}

impl Tour {
    /// Marks the card of this step; returns the tab where it is.
    pub fn prepare(&mut self, ctx: &egui::Context) -> Tab {
        let step = &STEPS[self.step];
        let new = self.shown.replace(self.step) != Some(self.step);
        ctx.data_mut(|data| data.insert_temp(marked(), (step.card, new)));
        step.tab
    }

    /// Shows the text; true when the tour is over.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let step = &STEPS[self.step];
        let last = self.step + 1 == STEPS.len();
        let mut over = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(step.title).size(18.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                hint(ui, &format!("{} of {}", self.step + 1, STEPS.len()));
            });
        });
        ui.label(step.text);
        ui.horizontal(|ui| {
            for index in 0..STEPS.len() {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                let color: Color32 = if index == self.step {
                    accent(ui)
                } else {
                    ui.visuals().widgets.inactive.bg_fill
                };
                ui.painter().circle_filled(rect.center(), 4.0, color);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let next = if last { "Start" } else { "Next" };
                if ui.add(primary(ui, next)).clicked() {
                    over = last;
                    self.step = (self.step + 1).min(STEPS.len() - 1);
                }
                if self.step > 0 && ui.button("Previous").clicked() {
                    self.step -= 1;
                }
                if !last && ui.button("Skip the tour").clicked() {
                    over = true;
                }
            });
        });
        if over {
            ui.data_mut(|data| data.remove::<(&'static str, bool)>(marked()));
        }
        over
    }
}
