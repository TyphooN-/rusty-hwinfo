use super::*;
use egui::{Align, Label, Layout, Sense};
use egui_extras::{Column, TableBuilder, TableRow};
use rusty_hwinfo::{
    model::Row,
    sensors::{Group, Sensor},
};

// Both signals in a temperature/clock pair get real cells, statistics and a trace.
enum Entry<'a> {
    Header(&'a Group, usize),
    Reading(&'a Group, &'a Sensor, bool),
}

fn numeric(row: &mut TableRow<'_, '_>, text: RichText) {
    row.col(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(Label::new(text).truncate().selectable(false));
        });
    });
}
impl Desktop {
    pub(super) fn readings(&mut self, ui: &mut egui::Ui) {
        let needle = self.query.trim().to_lowercase();
        let mut items = Vec::new();
        let mut group_matches = false;
        for row in self.model.rows_with_folds(needle.is_empty()) {
            match row {
                Row::Group(g, n) if self.page.accepts(g.kind) => {
                    group_matches = needle.is_empty()
                        || g.label.to_lowercase().contains(&needle)
                        || g.detail.to_lowercase().contains(&needle);
                    if group_matches {
                        items.push(Entry::Header(g, n));
                    }
                }
                Row::Sensor(g, r, pair) if self.page.accepts(g.kind) => {
                    for (s, paired) in [(Some(r), false), (pair, true)] {
                        let Some(s) = s else { continue };
                        if !group_matches {
                            if !s.label.to_lowercase().contains(&needle)
                                && !s.source.to_lowercase().contains(&needle)
                            {
                                continue;
                            }
                            if !matches!(items.last(),Some(Entry::Reading(prev,_,_)) if prev.id==g.id)
                            {
                                items.push(Entry::Header(g, 0));
                            }
                        }
                        items.push(Entry::Reading(g, s, paired));
                    }
                }
                _ => {}
            }
        }
        if items.is_empty() {
            ui.add_space(18.);
            let message = if self.last.is_none() {
                "Reading sensors…"
            } else if !needle.is_empty() {
                "No matching sensors. Clear the filter to see all readings."
            } else if self.page == Page::Management {
                "No recent management readings. Use hwinfo-bmc to collect an optional private sample."
            } else {
                "No readings available in this view."
            };
            ui.label(message);
            return;
        }
        let mut visible = items.iter().filter_map(|item| match item {
            Entry::Reading(g, s, _) => Some((*g, *s)),
            _ => None,
        });
        if let Some((g, s)) = visible
            .clone()
            .find(|(g, s)| {
                self.selection
                    .as_ref()
                    .is_some_and(|(a, b)| a == &g.id && b == &s.id)
            })
            .or_else(|| {
                visible.clone().find(|(_, s)| {
                    s.value.is_some() && s.kind == rusty_hwinfo::sensors::Kind::Power
                })
            })
            .or_else(|| visible.next())
        {
            if self
                .selection
                .as_ref()
                .is_none_or(|(a, b)| a != &g.id || b != &s.id)
            {
                self.selection = Some((g.id.clone(), s.id.clone()));
            }
            if !self.hide_trace {
                chart::inspect(ui, g, s, self.model.stats(g, s));
            }
        }
        // A bottom panel extends the parent’s min_rect. Keep column resize
        // handles (painted down to min_rect.bottom) inside the table only.
        let rect = ui.available_rect_before_wrap();
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        body.shrink_clip_rect(rect);
        let ui = &mut body;
        let stale = self.stale();
        let wide = ui.available_width() >= 920.;
        let mut clicked = None;
        let mut fold = None;
        let width = (ui.available_width() * 0.135).clamp(94., 140.);
        let mut table = TableBuilder::new(ui)
            .id_salt(("sensors", wide, self.page))
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .auto_shrink([false, false])
            .column(Column::remainder().at_least(150.).clip(true))
            .columns(Column::initial(width).at_least(75.).clip(true), 4);
        if wide {
            table = table.column(Column::initial(182.).at_least(80.).clip(true));
        }
        table
            .header(29., |mut row| {
                row.col(|ui| {
                    ui.strong("Sensor");
                });
                for name in ["Current", "Minimum", "Maximum", "Average"] {
                    numeric(&mut row, RichText::new(name).strong());
                }
                if wide {
                    row.col(|ui| {
                        ui.strong("Source");
                    });
                }
            })
            .body(|body| {
                body.rows(23., items.len(), |mut row| match items[row.index()] {
                    Entry::Header(g, count) => {
                        row.set_overline(true);
                        let prefix = if !needle.is_empty() {
                            "·"
                        } else if self.model.collapsed.contains(&g.id) {
                            "+"
                        } else {
                            "−"
                        };
                        row.col(|ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(format!("{prefix}  {}", g.label))
                                        .strong()
                                        .color(GROUP),
                                )
                                .truncate()
                                .selectable(false),
                            );
                        });
                        row.col(|ui| {
                            ui.weak(if !needle.is_empty() {
                                "filtered".into()
                            } else if count == 1 {
                                "1 row".into()
                            } else {
                                format!("{count} rows")
                            });
                        });
                        for _ in 0..3 {
                            row.col(|_| {});
                        }
                        if wide {
                            row.col(|ui| {
                                ui.add(
                                    Label::new(RichText::new(&g.detail).weak())
                                        .truncate()
                                        .selectable(false),
                                );
                            });
                        }
                        let response = row
                            .response()
                            .on_hover_text(format!("{}\n{}", g.label, g.detail));
                        if response.clicked() && needle.is_empty() {
                            fold = Some(g.id.clone());
                        }
                    }
                    Entry::Reading(g, s, paired) => {
                        let active = self
                            .selection
                            .as_ref()
                            .is_some_and(|(a, b)| a == &g.id && b == &s.id);
                        row.set_selected(active);
                        let mut caption = s.label.clone();
                        if !wide
                            && matches!(
                                s.method,
                                "limit"
                                    | "contract"
                                    | "raw"
                                    | "estimated"
                                    | "hwinfo_profile"
                                    | "request"
                            )
                        {
                            caption.push_str(&format!(" · {}", display::hint(s)));
                        }
                        row.col(|ui| {
                            ui.add_space(if paired { 24. } else { 9. });
                            ui.add(Label::new(caption).truncate().selectable(false));
                        });
                        let stats = self.model.stats(g, s);
                        let values = [
                            if stale { None } else { s.value },
                            stats.map(|x| x.min),
                            stats.map(|x| x.max),
                            stats.map(|x| x.avg),
                        ];
                        for (i, v) in values.into_iter().enumerate() {
                            let color = if v.is_none() {
                                MUTED
                            } else if i == 0 {
                                ACCENT
                            } else {
                                INK
                            };
                            numeric(
                                &mut row,
                                RichText::new(display::value(s, v)).monospace().color(color),
                            );
                        }
                        if wide {
                            row.col(|ui| {
                                ui.add(
                                    Label::new(RichText::new(display::hint(s)).size(12.).weak())
                                        .truncate()
                                        .selectable(false),
                                );
                            });
                        }
                        if row
                            .response()
                            .on_hover_text(display::inspector(s))
                            .clicked()
                        {
                            clicked = Some((g.id.clone(), s.id.clone()));
                        }
                    }
                })
            });
        if let Some(id) = fold
            && !self.model.collapsed.remove(&id)
        {
            self.model.collapsed.insert(id);
        }
        if let Some(key) = clicked {
            self.selection = Some(key);
        }
    }
}
