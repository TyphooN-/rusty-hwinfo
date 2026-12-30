use super::*;
use egui::{Align2, FontId, Label, Sense, Stroke, pos2, vec2};
use rusty_hwinfo::{
    model::Stats,
    sensors::{Group, Sensor},
};

pub(super) fn inspect(ui: &mut egui::Ui, g: &Group, s: &Sensor, stats: Option<&Stats>) {
    let small = ui.available_height() < 490.;
    let height = if small { 102. } else { 144. };
    egui::Panel::bottom("trace")
        .resizable(false)
        .exact_size(height)
        .frame(egui::Frame::new().fill(RAIL).inner_margin(10))
        .show(ui, |ui| {
            let caption = format!("{}  /  {}", s.label, g.label);
            ui.horizontal(|ui| {
                let right = stats.map_or_else(
                    || "No statistics".to_string(),
                    |h| {
                        if h.count == 1 {
                            "1 sample".into()
                        } else {
                            format!("{} samples", h.count)
                        }
                    },
                );
                ui.add_sized(
                    [ui.available_width() - 132., 20.],
                    Label::new(RichText::new(&caption).strong().color(ACCENT)).truncate(),
                )
                .on_hover_text(&caption);
                ui.weak(right);
            });
            let detail = format!("{}  ·  {}", display::hint(s), s.source);
            ui.add(Label::new(RichText::new(&detail).size(12.)).truncate())
                .on_hover_text(&detail);
            if let Some(h) = stats {
                draw(ui, h, s);
            } else {
                ui.weak("No measured history for this reading.");
            }
        });
}
fn draw(ui: &mut egui::Ui, h: &Stats, s: &Sensor) {
    let Some(&(start, _)) = h.trace.front() else {
        return;
    };
    let Some(&(end, _)) = h.trace.back() else {
        return;
    };
    let elapsed = end.duration_since(start).as_secs_f32();
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for v in h.trace.iter().filter_map(|(_, v)| *v) {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    if !lo.is_finite() {
        ui.weak("No reading in this interval.");
        return;
    }
    let (area, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), ui.available_height().max(28.)),
        Sense::hover(),
    );
    let plot = egui::Rect::from_min_max(area.min + vec2(101., 7.), area.max - vec2(64., 9.));
    let p = ui.painter();
    for t in [0., 0.5, 1.] {
        let y = plot.top() + plot.height() * t;
        p.line_segment(
            [pos2(plot.left(), y), pos2(plot.right(), y)],
            Stroke::new(1., GRID),
        );
    }
    for (v, y) in [(hi, plot.top()), (lo, plot.bottom())] {
        p.text(
            pos2(area.left(), y),
            Align2::LEFT_CENTER,
            display::value(s, Some(v)),
            FontId::monospace(11.),
            INK,
        );
    }
    p.text(
        pos2(area.right(), plot.bottom()),
        Align2::RIGHT_CENTER,
        format!("{elapsed:.1} s"),
        FontId::monospace(11.),
        MUTED,
    );
    let mut previous = None;
    let mut nearest = None;
    let mut distance = f32::INFINITY;
    for &(time, sample) in &h.trace {
        let Some(v) = sample else {
            previous = None;
            continue;
        };
        let x = if elapsed > 0. {
            plot.left() + plot.width() * time.duration_since(start).as_secs_f32() / elapsed
        } else {
            plot.right()
        };
        let y = if hi > lo {
            plot.bottom() - plot.height() * ((v - lo) / (hi - lo)) as f32
        } else {
            plot.center().y
        };
        let pt = pos2(x, y);
        if let Some(from) = previous {
            p.line_segment([from, pt], Stroke::new(1.75, ACCENT));
        }
        if previous.is_none() || time == end {
            p.circle_filled(pt, 2.5, ACCENT);
        }
        previous = Some(pt);
        if let Some(mouse) = response.hover_pos()
            && (mouse.x - x).abs() < distance
        {
            distance = (mouse.x - x).abs();
            nearest = Some((pt, v, end.duration_since(time).as_secs_f32()));
        }
    }
    if let Some((pt, value, age)) = nearest {
        p.circle_filled(pt, 3.5, INK);
        response.on_hover_text(format!(
            "{}  ·  {age:.1} s ago",
            display::value(s, Some(value))
        ));
    }
}
