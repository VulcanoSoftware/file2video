//! A graph of the speed while a job runs.

use super::theme::visible;
use crate::video::{human_duration, size_text};
use eframe::egui::{self, Align2, Pos2, Rect, Sense, Shape, Stroke, TextStyle, Vec2};

/// The most points; after that they get further apart.
const MOST: usize = 200;

/// How many bytes were ready at some moments.
pub struct Graph {
    /// Seconds and bytes.
    points: Vec<(f64, f64)>,
    /// The time between two points.
    step: f64,
    /// Bytes of the videos before this one.
    before: f64,
    last: f64,
    /// The time in which this did not run.
    skipped: f64,
}

impl Default for Graph {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            step: 0.5,
            before: 0.0,
            last: 0.0,
            skipped: 0.0,
        }
    }
}

impl Graph {
    /// Goes on where it was, after something else was busy until now.
    pub fn resume(&mut self, seconds: f64) {
        let last = self.points.last().map_or(0.0, |(at, _)| *at);
        self.skipped = seconds - last;
        self.next();
    }

    /// The next bytes are of another video.
    pub fn next(&mut self) {
        self.before += std::mem::take(&mut self.last);
    }

    /// `bytes` starts again for every video of a job, and when a job has to
    /// start again.
    pub fn add(&mut self, seconds: f64, bytes: u64) {
        let mut bytes = bytes as f64;
        if bytes < self.last / 2.0 {
            self.next();
        } else {
            // A little less is the same video, of which the size became clear.
            bytes = bytes.max(self.last);
        }
        self.last = bytes;
        let seconds = seconds - self.skipped;
        let next = self.points.last().map(|(at, _)| at + self.step);
        if next.is_some_and(|next| seconds < next) {
            return;
        }
        self.points.push((seconds, self.before + bytes));
        if self.points.len() > MOST {
            let mut number = 0;
            self.points.retain(|_| {
                number += 1;
                number % 2 == 1
            });
            self.step *= 2.0;
        }
    }

    /// The speed in bytes per second, between every two points.
    fn speeds(&self) -> Vec<(f64, f64)> {
        let pairs = self.points.windows(2);
        pairs
            .map(|pair| {
                let time = pair[1].0 - pair[0].0;
                (pair[1].0, (pair[1].1 - pair[0].1) / time)
            })
            .collect()
    }

    /// The speed over the whole time.
    fn average(&self) -> f64 {
        match (self.points.first(), self.points.last()) {
            (Some(first), Some(last)) if last.0 > first.0 => {
                (last.1 - first.1) / (last.0 - first.0)
            }
            _ => 0.0,
        }
    }

    /// Whether there is enough to look at.
    pub fn is_ready(&self) -> bool {
        self.points.len() > 3
    }

    pub fn show(&self, ui: &mut egui::Ui) {
        let speeds = self.speeds();
        let (Some(first), Some(last)) = (speeds.first(), speeds.last()) else {
            return;
        };
        let text = |rate: f64| format!("{}/s", size_text(rate.max(0.0) as u64));
        let average = self.average();
        let most = speeds.iter().map(|(_, rate)| *rate).fold(1.0, f64::max);
        let top = most * 1.15;
        let size = Vec2::new(ui.available_width(), 120.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        response.widget_info(|| {
            let now = format!(
                "Speed: {} now, {} on average, {} at most",
                text(last.1),
                text(average),
                text(most)
            );
            egui::WidgetInfo::labeled(egui::Role::Image, true, now)
        });
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        let font = TextStyle::Small.resolve(ui.style());
        let weak = visuals.weak_text_color();
        let plot = Rect::from_min_max(
            rect.min + Vec2::new(0.0, 18.0),
            rect.max - Vec2::new(4.0, 18.0),
        );
        let place = |(at, rate): (f64, f64)| -> Pos2 {
            let across = (at - first.0) / (last.0 - first.0).max(1e-9);
            let up = (rate / top).clamp(0.0, 1.0);
            Pos2::new(
                plot.left() + across as f32 * plot.width(),
                plot.bottom() - up as f32 * plot.height(),
            )
        };
        for rate in [0.0, most] {
            let y = place((first.0, rate)).y;
            let grid = Stroke::new(1.0, visuals.window_stroke.color);
            painter.hline(plot.x_range(), y, grid);
        }
        let label = |at: Pos2, align: Align2, text: String| {
            painter.text(at, align, text, font.clone(), weak);
        };
        label(
            rect.min,
            Align2::LEFT_TOP,
            format!(
                "Speed: {} on average, {} at most",
                text(average),
                text(most)
            ),
        );
        label(rect.left_bottom(), Align2::LEFT_BOTTOM, "start".to_owned());
        label(
            rect.right_bottom(),
            Align2::RIGHT_BOTTOM,
            human_duration(last.0 as u64),
        );
        let color = visible(visuals.selection.bg_fill, visuals.window_fill, 3.0);
        let line: Vec<Pos2> = speeds.iter().map(|&point| place(point)).collect();
        painter.add(Shape::line(line, Stroke::new(2.0, color)));
        if let Some(mouse) = response.hover_pos() {
            let nearest = speeds.iter().copied().min_by(|&a, &b| {
                let away = |point| (place(point).x - mouse.x).abs();
                away(a).total_cmp(&away(b))
            });
            if let Some(point) = nearest {
                let at = place(point);
                painter.vline(at.x, plot.y_range(), Stroke::new(1.0, weak));
                painter.circle_filled(at, 6.0, visuals.window_fill);
                painter.circle_filled(at, 4.0, color);
                response.on_hover_text_at_pointer(format!(
                    "{} after {}",
                    text(point.1),
                    human_duration(point.0 as u64)
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_for_something_else_is_left_out() {
        let mut graph = Graph::default();
        graph.resume(10.0);
        for tick in 0..10u64 {
            graph.add(10.0 + tick as f64, tick * 100);
        }
        // The next video, a minute later.
        graph.resume(79.0);
        for tick in 1..10u64 {
            graph.add(79.0 + tick as f64, tick * 100);
        }
        let speeds = graph.speeds();
        assert_eq!(speeds.last().unwrap().0, 18.0);
        assert!(speeds.iter().all(|(_, rate)| *rate == 100.0), "{speeds:?}");
    }

    #[test]
    fn a_short_video_after_another_counts() {
        let mut graph = Graph::default();
        graph.add(0.0, 0);
        graph.add(1.0, 400);
        graph.next();
        // A short video only tells that it is ready.
        graph.add(2.0, 300);
        assert_eq!(graph.speeds(), [(1.0, 400.0), (2.0, 300.0)]);
    }

    #[test]
    fn a_long_silence_counts_for_the_average() {
        let mut graph = Graph::default();
        for (seconds, bytes) in [(0.0, 0), (1.0, 100), (2.0, 200), (3.0, 300), (12.0, 300)] {
            graph.add(seconds, bytes);
        }
        assert_eq!(graph.average(), 25.0);
    }

    #[test]
    fn a_better_estimate_is_not_another_video() {
        let mut graph = Graph::default();
        for (tick, bytes) in [0, 1000, 2000, 1990, 3000, 4000].into_iter().enumerate() {
            graph.add(tick as f64, bytes);
        }
        let speeds = graph.speeds();
        assert!(speeds.iter().all(|(_, rate)| *rate <= 1000.0), "{speeds:?}");
    }

    #[test]
    fn a_long_job_keeps_a_true_graph() {
        let mut graph = Graph::default();
        // Two hours at 1000 bytes per second, in videos of ten minutes.
        for tick in 0..36_000u64 {
            graph.add(tick as f64 / 5.0, (tick % 3000) * 200);
        }
        assert!(graph.is_ready() && graph.points.len() <= MOST);
        let speeds = graph.speeds();
        assert!(speeds.last().unwrap().0 > 7000.0);
        for (at, rate) in speeds {
            assert!((950.0..=1001.0).contains(&rate), "{at}: {rate}");
        }
    }
}
