//! The colours of the window, and what the window remembers for next time.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Theme, ThemePreference, Vec2};
use std::fs;
use std::path::{Path, PathBuf};

const FILE: &str = "file2video-window.conf";
pub const ACCENT: Color32 = Color32::from_rgb(79, 91, 213);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Base {
    /// Light or dark, like the rest of the computer.
    Automatic,
    Light,
    Dark,
    Black,
    Sand,
    /// With a background that the user chose.
    Own,
}

impl Base {
    pub const ALL: [(Base, &'static str); 6] = [
        (Base::Automatic, "Automatic"),
        (Base::Light, "Light"),
        (Base::Dark, "Dark"),
        (Base::Black, "Black"),
        (Base::Sand, "Sand"),
        (Base::Own, "My own"),
    ];
}

/// Colours that go well with every background.
pub const ACCENTS: [(Color32, &str); 7] = [
    (ACCENT, "Indigo"),
    (Color32::from_rgb(28, 114, 190), "Blue"),
    (Color32::from_rgb(14, 128, 122), "Teal"),
    (Color32::from_rgb(46, 125, 50), "Green"),
    (Color32::from_rgb(196, 84, 10), "Orange"),
    (Color32::from_rgb(194, 45, 108), "Pink"),
    (Color32::from_rgb(130, 70, 190), "Purple"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub base: Base,
    pub accent: Color32,
    /// The background of `Base::Own`.
    pub background: Color32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            base: Base::Automatic,
            accent: ACCENT,
            background: Color32::from_rgb(28, 43, 58),
        }
    }
}

fn mix(a: Color32, b: Color32, part: f32) -> Color32 {
    let one = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part).round() as u8;
    Color32::from_rgb(one(a.r(), b.r()), one(a.g(), b.g()), one(a.b(), b.b()))
}

/// How light a colour looks, from 0 to 1 (WCAG).
fn light(color: Color32) -> f32 {
    let one = |value: u8| {
        let value = f32::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * one(color.r()) + 0.7152 * one(color.g()) + 0.0722 * one(color.b())
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (light(a) + 0.05, light(b) + 0.05);
    (a / b).max(b / a)
}

/// The least contrast for text of this size (WCAG AA).
const READABLE: f32 = 4.5;

/// Black or white, whichever is easier to read on `background`.
fn ink(background: Color32) -> Color32 {
    let white = contrast(Color32::WHITE, background);
    if white >= READABLE || white > contrast(Color32::BLACK, background) {
        Color32::WHITE
    } else {
        Color32::BLACK
    }
}

/// `color`, but light or dark enough to see on `background`.
pub fn visible(color: Color32, background: Color32, least: f32) -> Color32 {
    let to = ink(background);
    (0..=10)
        .map(|step| mix(color, to, step as f32 / 10.0))
        .find(|color| contrast(*color, background) >= least)
        .unwrap_or(to)
}

/// All colours that follow from a look.
struct Palette {
    dark: bool,
    panel: Color32,
    card: Color32,
    outline: Color32,
    text: Color32,
    /// Behind text that can be typed.
    field: Color32,
    button: Color32,
    strong_button: Color32,
    hovered: Color32,
}

impl Palette {
    fn light() -> Self {
        Self {
            dark: false,
            panel: Color32::from_rgb(244, 245, 250),
            card: Color32::WHITE,
            outline: Color32::from_rgb(217, 220, 232),
            text: Color32::from_rgb(36, 38, 48),
            // Text fields are white by default, like the cards they are on.
            field: Color32::from_rgb(240, 241, 248),
            button: Color32::from_rgb(232, 234, 244),
            strong_button: Color32::from_rgb(212, 216, 232),
            hovered: Color32::from_rgb(220, 223, 238),
        }
    }

    fn dark() -> Self {
        Self {
            dark: true,
            panel: Color32::from_rgb(24, 25, 31),
            card: Color32::from_rgb(34, 36, 45),
            outline: Color32::from_rgb(58, 61, 74),
            text: Color32::from_rgb(226, 228, 238),
            field: Color32::from_rgb(10, 10, 10),
            button: Color32::from_rgb(50, 53, 66),
            strong_button: Color32::from_rgb(62, 66, 82),
            hovered: Color32::from_rgb(64, 68, 86),
        }
    }

    /// Everything else follows from the background.
    fn on(panel: Color32) -> Self {
        let ink = ink(panel);
        let dark = ink == Color32::WHITE;
        let away = if dark { Color32::BLACK } else { Color32::WHITE };
        let step = |part| mix(panel, ink, part);
        let soft = step(0.9);
        let text = if contrast(soft, panel) >= 7.0 {
            soft
        } else {
            ink
        };
        // Closer to the text, unless that makes it hard to read.
        let under = |part| match step(part) {
            near if contrast(text, near) >= READABLE => near,
            _ => mix(panel, away, part),
        };
        Self {
            dark,
            panel,
            card: if dark {
                under(0.06)
            } else {
                mix(panel, Color32::WHITE, 0.6)
            },
            outline: step(0.2),
            text,
            field: if dark {
                mix(panel, Color32::BLACK, 0.4)
            } else {
                under(0.04)
            },
            button: under(0.14),
            strong_button: under(0.22),
            hovered: under(0.2),
        }
    }

    fn apply(&self, style: &mut egui::Style, accent: Color32) {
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
        style.spacing.scroll = egui::style::ScrollStyle::solid();
        style.spacing.scroll.bar_width = 8.0;
        let visuals = &mut style.visuals;
        *visuals = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        let weak = mix(self.card, self.text, 0.65);
        visuals.weak_text_color = Some(visible(weak, self.card, READABLE));
        visuals.panel_fill = self.panel;
        visuals.window_fill = self.card;
        visuals.window_stroke.color = self.outline;
        visuals.extreme_bg_color = self.field;
        visuals.selection.bg_fill = accent;
        visuals.selection.stroke = Stroke::new(1.0, ink(accent));
        visuals.hyperlink_color = visible(accent, self.card, READABLE);
        for widget in [
            &mut visuals.widgets.noninteractive,
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.corner_radius = CornerRadius::same(8);
            widget.fg_stroke.color = self.text;
        }
        visuals.widgets.inactive.weak_bg_fill = self.button;
        visuals.widgets.inactive.bg_fill = self.strong_button;
        visuals.widgets.hovered.weak_bg_fill = self.hovered;
    }
}

impl Look {
    pub fn apply(&self, ctx: &egui::Context) {
        let (preference, one) = match self.base {
            Base::Automatic => (ThemePreference::System, None),
            Base::Light => (ThemePreference::Light, None),
            Base::Dark => (ThemePreference::Dark, None),
            Base::Black => (ThemePreference::Dark, Some(Palette::on(Color32::BLACK))),
            Base::Sand => {
                let sand = Color32::from_rgb(243, 235, 220);
                (ThemePreference::Light, Some(Palette::on(sand)))
            }
            Base::Own => {
                let own = Palette::on(self.background);
                let theme = if own.dark {
                    ThemePreference::Dark
                } else {
                    ThemePreference::Light
                };
                (theme, Some(own))
            }
        };
        ctx.set_theme(preference);
        let (light, dark) = (Palette::light(), Palette::dark());
        for (theme, usual) in [(Theme::Light, &light), (Theme::Dark, &dark)] {
            let palette = one.as_ref().unwrap_or(usual);
            ctx.style_mut_of(theme, |style| palette.apply(style, self.accent));
        }
    }
}

/// What the window remembers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub look: Look,
    /// Somebody finished or skipped the tour.
    pub toured: bool,
    /// The user said that YouTube knows their phone number.
    pub phone: bool,
}

fn hex(color: Color32) -> String {
    format!("{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

fn from_hex(text: &str) -> Option<Color32> {
    let value = u32::from_str_radix(text, 16).ok()?;
    let [zero, r, g, b] = value.to_be_bytes();
    (text.len() == 6 && zero == 0).then(|| Color32::from_rgb(r, g, b))
}

impl Settings {
    fn file(folder: &Path) -> PathBuf {
        folder.join(FILE)
    }

    /// Anything that is missing or damaged gets its usual value.
    pub fn load(folder: &Path) -> Self {
        let mut settings = Self::default();
        let text = fs::read_to_string(Self::file(folder)).unwrap_or_default();
        for (name, value) in text.lines().filter_map(|line| line.split_once(' ')) {
            let look = &mut settings.look;
            match name {
                "theme" => {
                    let known = Base::ALL.iter().find(|(_, name)| *name == value);
                    look.base = known.map_or(look.base, |(base, _)| *base);
                }
                "accent" => look.accent = from_hex(value).unwrap_or(look.accent),
                "background" => look.background = from_hex(value).unwrap_or(look.background),
                "tour" => settings.toured = value == "seen",
                "phone" => settings.phone = value == "confirmed",
                _ => {}
            }
        }
        settings
    }

    /// Only a choice gets lost when this fails.
    pub fn save(&self, folder: &Path) {
        let look = &self.look;
        let theme = Base::ALL.iter().find(|(base, _)| *base == look.base);
        let text = format!(
            "theme {}\naccent {}\nbackground {}\ntour {}\nphone {}\n",
            theme.map_or("", |(_, name)| name),
            hex(look.accent),
            hex(look.background),
            if self.toured { "seen" } else { "new" },
            if self.phone { "confirmed" } else { "unknown" },
        );
        let _ = crate::download::make_folder(folder);
        let _ = fs::write(Self::file(folder), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_remembered() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("new");
        assert_eq!(Settings::load(&folder), Settings::default());
        for (base, _) in Base::ALL {
            let settings = Settings {
                look: Look {
                    base,
                    accent: Color32::from_rgb(1, 2, 3),
                    background: Color32::from_rgb(250, 0, 16),
                },
                toured: base == Base::Own,
                phone: base != Base::Own,
            };
            settings.save(&folder);
            assert_eq!(Settings::load(&folder), settings);
        }
        let damaged = "theme Purple\naccent 12345\nbackground \u{e9}0\ntour\nx";
        fs::write(Settings::file(&folder), damaged).unwrap();
        assert_eq!(Settings::load(&folder), Settings::default());
    }

    #[test]
    fn text_can_be_read_with_every_choice() {
        let steps = [0, 51, 102, 112, 120, 128, 153, 204, 255];
        for r in steps {
            for g in steps {
                for b in steps {
                    let color = Color32::from_rgb(r, g, b);
                    let own = Palette::on(color);
                    for behind in [
                        own.panel,
                        own.card,
                        own.field,
                        own.button,
                        own.strong_button,
                        own.hovered,
                    ] {
                        let ratio = contrast(own.text, behind);
                        assert!(ratio >= READABLE, "{color:?} {behind:?}: {ratio}");
                    }
                    assert!(contrast(ink(color), color) >= READABLE);
                    for card in [own.card, Palette::light().card, Palette::dark().card] {
                        assert!(contrast(visible(color, card, 3.0), card) >= 3.0);
                    }
                }
            }
        }
        for (color, name) in ACCENTS {
            assert!(contrast(ink(color), color) >= 4.5, "{name}");
        }
    }
}
