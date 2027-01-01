use super::*;
use egui::{Button, Key, Label, Modifiers, Panel, TextEdit, vec2};
use rusty_hwinfo::sensors::memory;
impl Page {
    pub(super) fn accepts(self, kind: &str) -> bool {
        match self {
            Self::Cpu => matches!(kind, "cpu" | "cpu_power"),
            Self::Graphics => matches!(kind, "gpu_summary" | "gpu" | "display"),
            Self::Board => kind == "board",
            Self::Memory => kind == "memory",
            Self::Storage => kind == "storage",
            Self::Management => kind == "bmc",
            Self::Devices => matches!(
                kind,
                "network" | "usb" | "battery" | "audio" | "other" | "pci" | "supply"
            ),
            _ => true,
        }
    }
    fn has_details(self) -> bool {
        matches!(
            self,
            Self::Cpu | Self::Memory | Self::Board | Self::Graphics | Self::Storage | Self::Devices
        )
    }
    fn view(self) -> View {
        match self {
            Self::Cpu => View::Cpu,
            Self::Memory => View::Memory,
            Self::Graphics => View::Graphics,
            Self::Temperature => View::Temperature,
            Self::Electrical => View::Electrical,
            _ => View::All,
        }
    }
}
impl Desktop {
    fn go(&mut self, page: Page) {
        self.page = page;
        self.details = page.has_details();
        self.query.clear();
        self.selection = None;
    }
    fn load_memory(&mut self, ctx: &egui::Context) {
        if self.pending.is_some() {
            return;
        }
        let (send, recv) = mpsc::sync_channel(1);
        let wake = ctx.clone();
        match thread::Builder::new().name("memory".into()).spawn(move || {
            let _ = send.send(memory::inventory());
            wake.request_repaint()
        }) {
            Ok(_) => {
                self.pending = Some(recv);
                self.memory_error = false;
            }
            Err(_) => self.memory_error = true,
        }
    }
    fn rail(&mut self, ui: &mut egui::Ui) {
        Panel::left("device-rail")
            .exact_size(173.)
            .resizable(false)
            .frame(egui::Frame::new().fill(RAIL).inner_margin(10))
            .show(ui, |ui| {
                ui.add_space(4.);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(24., 24.), egui::Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 4., ACCENT);
                    for (x, y) in [(5., 10.), (10., 5.), (15., 8.)] {
                        p.rect_filled(
                            egui::Rect::from_min_size(r.min + vec2(x, y), vec2(3., 19. - y)),
                            0.,
                            RAIL,
                        );
                    }
                    ui.label(RichText::new("Rusty HWInfo").size(17.).strong());
                });
                ui.add_space(13.);
                egui::ScrollArea::vertical()
                    .id_salt("pages")
                    .show(ui, |ui| {
                        for page in Page::ALL {
                            if page == Page::Cpu || page == Page::Summary {
                                ui.add_space(6.);
                                ui.label(
                                    RichText::new(if page == Page::Cpu {
                                        "HARDWARE"
                                    } else {
                                        "MONITOR"
                                    })
                                    .small()
                                    .strong()
                                    .color(MUTED),
                                );
                                ui.add_space(4.);
                            }
                            let active = self.page == page;
                            let c = if active { ACCENT } else { INK };
                            let b =
                                Button::selectable(active, RichText::new(page.title()).color(c))
                                    .corner_radius(3.);
                            let response = ui.add_sized([ui.available_width(), 29.], b);
                            if active {
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_size(
                                        response.rect.min,
                                        vec2(3., response.rect.height()),
                                    ),
                                    0.,
                                    ACCENT,
                                );
                            }
                            if response.clicked() {
                                self.go(page);
                            }
                        }
                    });
            });
    }
    fn toolbar(&mut self, ui: &mut egui::Ui, compact: bool) {
        let search = egui::Id::unique("find-sensor");
        let ctx = ui.ctx().clone();
        let searching = ctx.memory(|m| m.has_focus(search));
        let find = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F));
        if !searching && !find {
            for (key, page) in [
                (Key::Num1, Page::Electrical),
                (Key::Num2, Page::Temperature),
                (Key::Num3, Page::Sensors),
                (Key::Num4, Page::Memory),
                (Key::Num5, Page::Cpu),
                (Key::Num6, Page::Graphics),
                (Key::Num7, Page::Board),
                (Key::Num8, Page::Storage),
                (Key::Num9, Page::Devices),
                (Key::Num0, Page::Summary),
            ] {
                if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                    self.go(page);
                }
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
                self.model.reset();
            }
        }
        if searching && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.query.clear();
        }
        ui.horizontal(|ui| {
            if compact {
                egui::ComboBox::from_id_salt("page")
                    .width(152.)
                    .selected_text(self.page.title())
                    .show_ui(ui, |ui| {
                        for page in Page::ALL {
                            if ui
                                .selectable_label(self.page == page, page.title())
                                .clicked()
                            {
                                self.go(page);
                            }
                        }
                    });
            } else {
                ui.label(RichText::new(self.page.title()).size(20.).strong());
            }
            if self.page.has_details() {
                ui.separator();
                ui.selectable_value(&mut self.details, true, "Details");
                ui.selectable_value(&mut self.details, false, "Sensors");
            }
            self.controls.buttons(ui, !self.disconnected);
        });
        ui.add_space(5.);
        if matches!(self.page, Page::Memory | Page::Summary)
            && self.memory.is_none()
            && !self.memory_error
        {
            self.load_memory(&ctx);
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(inv) => {
                    self.memory = Some(inv);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.memory_error = true;
                    self.pending = None;
                }
                Err(_) => {}
            }
        }
        self.model.view = self.page.view();
        let info = self.page == Page::Summary || self.details;
        ui.horizontal(|ui| {
            if info {
                if matches!(self.page, Page::Memory | Page::Summary)
                    && ui
                        .add_enabled(self.pending.is_none(), Button::new("Refresh memory"))
                        .clicked()
                {
                    self.load_memory(&ctx);
                }
                if self.pending.is_some() {
                    ui.weak("Reading memory…");
                } else if self.memory_error {
                    ui.colored_label(WARN, "Memory scan failed");
                } else {
                    ui.weak("Hardware inventory");
                }
            } else {
                let response = ui.add(
                    TextEdit::singleline(&mut self.query)
                        .id(search)
                        .hint_text("Filter sensors    Ctrl+F")
                        .desired_width((ui.available_width() * 0.37).min(322.)),
                );
                if find {
                    response.request_focus();
                }
                if ui
                    .add_enabled(!self.query.is_empty(), Button::new("Clear"))
                    .clicked()
                {
                    self.query.clear();
                }
                let folded = !self.model.collapsed.is_empty();
                if ui
                    .add_enabled(
                        self.query.trim().is_empty(),
                        Button::new(if folded { "Expand all" } else { "Collapse all" }),
                    )
                    .clicked()
                {
                    if folded {
                        self.model.collapsed.clear();
                    } else {
                        self.model.collapsed.extend(
                            self.model
                                .groups()
                                .filter(|g| self.page.accepts(g.kind))
                                .map(|g| g.id.clone())
                                .collect::<Vec<_>>(),
                        );
                    }
                }
                if ui
                    .button(if self.hide_trace {
                        "Show graph"
                    } else {
                        "Hide graph"
                    })
                    .clicked()
                {
                    self.hide_trace = !self.hide_trace;
                }
                if ui
                    .button("Reset stats")
                    .on_hover_text("Reset all statistics and graphs (Ctrl+R)")
                    .clicked()
                {
                    self.model.reset();
                }
            }
        });
    }
    pub(super) fn stale(&self) -> bool {
        self.disconnected
            || self.last.is_some_and(|at| {
                at.elapsed()
                    > (self.controls.interval() * 2 + Duration::from_secs(1))
                        .max(Duration::from_secs(5))
            })
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui) {
        let compact = ui.available_width() < 940.;
        if !compact {
            self.rail(ui);
        }
        Panel::top("tools")
            .resizable(false)
            .frame(egui::Frame::new().fill(ROW).inner_margin(11))
            .show(ui, |ui| self.toolbar(ui, compact));
        Panel::bottom("status")
            .resizable(false)
            .frame(egui::Frame::new().fill(RAIL).inner_margin(8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (c, state) = if self.disconnected {
                        (WARN, "Disconnected")
                    } else if self.stale() {
                        (WARN, "Stale")
                    } else if self.last.is_none() {
                        (MUTED, "Starting")
                    } else {
                        (ACCENT, "Live")
                    };
                    ui.colored_label(c, state);
                    ui.separator();
                    let total: usize = self
                        .model
                        .snapshot
                        .groups
                        .iter()
                        .map(|g| g.sensors.len())
                        .sum();
                    ui.weak(format!(
                        "{total} sensors  ·  {} groups",
                        self.model.snapshot.groups.len()
                    ));
                    if self.model.snapshot.truncated {
                        ui.colored_label(WARN, "Truncated");
                    }
                    self.controls.status(ui);
                });
            });
        egui::CentralPanel::default().show(ui, |ui| {
            if self.page == Page::Summary || self.details {
                self.inventory(ui);
            } else {
                self.readings(ui);
            }
        });
    }
    fn inventory(&self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt(("inventory", self.page))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.last.is_none() {
                    ui.label("Reading hardware…");
                }
                let mut lines = if matches!(self.page, Page::Cpu | Page::Summary) {
                    display::package_details(&self.model, 1024)
                } else {
                    Vec::new()
                };
                let sections = self.model.snapshot.hardware.iter().filter(|s| {
                    self.page.accepts(s.kind) || (self.page == Page::Board && s.kind == "system")
                });
                let mut visible = false;
                for section in sections {
                    visible = true;
                    ui.add_space(7.);
                    ui.add(Label::new(RichText::new(&section.title).color(GROUP).strong()).wrap());
                    ui.separator();
                    for [label, value] in &section.fields {
                        ui.horizontal_top(|ui| {
                            ui.allocate_ui(vec2(200., 0.), |ui| {
                                ui.add(Label::new(RichText::new(label).color(MUTED)).wrap());
                            });
                            ui.add(Label::new(value).wrap());
                        });
                    }
                }
                if !visible && lines.is_empty() && self.last.is_some() && self.page != Page::Memory
                {
                    ui.weak("No hardware details available in this view.");
                }
                if matches!(self.page, Page::Memory | Page::Summary)
                    && let Some(inv) = &self.memory
                {
                    lines.extend(display::modules(inv, 1024));
                }
                for l in lines {
                    let color = match l.tone {
                        display::Tone::Device => GROUP,
                        display::Tone::Current => ACCENT,
                        display::Tone::Warning => WARN,
                        _ => INK,
                    };
                    if color != INK {
                        ui.add_space(7.);
                    }
                    ui.add(Label::new(RichText::new(l.text.trim()).color(color)).wrap());
                }
            });
    }
}
