use super::*;
use recording::Log;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(super) struct Controls {
    interval: Option<u64>,
    requested: bool,
    path: Option<PathBuf>,
    error: Option<String>,
}
impl Controls {
    pub(super) fn interval(&self) -> Duration {
        Duration::from_millis(self.interval.unwrap_or(1500))
    }
    pub(super) fn buttons(&mut self, ui: &mut egui::Ui, enabled: bool) {
        ui.add_enabled_ui(enabled, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if self.requested {
                    "Stop CSV"
                } else {
                    "Log CSV"
                };
                let hint = "Record all readings in a new private CSV under $XDG_STATE_HOME/\
                            rusty-hwinfo (default ~/.local/state/rusty-hwinfo)";
                if ui.button(label).on_hover_text(hint).clicked() {
                    self.requested = !self.requested;
                    self.error = None;
                }
                egui::ComboBox::from_id_salt("interval")
                    .width(72.)
                    .selected_text(format!("{} s", self.interval().as_secs_f32()))
                    .show_ui(ui, |ui| {
                        for t in [500, 1000, 1500, 2000, 5000] {
                            let interval = Duration::from_millis(t);
                            let text = format!("{} s", interval.as_secs_f32());
                            if ui
                                .selectable_label(self.interval() == interval, text)
                                .clicked()
                            {
                                self.interval = Some(t);
                            }
                        }
                    })
                    .response
                    .on_hover_text("Sampling interval");
            });
        });
    }
    pub(super) fn status(&self, ui: &mut egui::Ui) {
        if let Some(error) = &self.error {
            ui.colored_label(WARN, format!("CSV stopped: {error}"));
        }
        if let Some(path) = &self.path {
            let state = if self.requested { "Recording" } else { "CSV" };
            let text = format!("{state}: {}", path.display());
            ui.add(egui::Label::new(RichText::new(&text).small()).truncate())
                .on_hover_text(&text);
        }
    }
}
enum Command {
    Interval(Duration),
    Record(bool),
}
enum Notice {
    Opened(PathBuf),
    Error(String),
}
// Keep at most one frame while the window is hidden. The sampler and log
// continue independently; a restored window must not replay an old backlog.
type Latest = Arc<Mutex<Option<(Instant, Snapshot)>>>;
pub(super) struct Worker {
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Notice>,
    latest: Latest,
}
impl Worker {
    pub(super) fn start(ctx: &egui::Context) -> std::io::Result<Self> {
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let latest = Latest::default();
        let slot = latest.clone();
        let wake = ctx.clone();
        thread::Builder::new()
            .name("sensors".into())
            .spawn(move || {
                let mut collector = Collector::system();
                let mut interval = Controls::default().interval();
                let mut log: Option<Log> = None;
                loop {
                    let snapshot = collector.snapshot();
                    let at = Instant::now();
                    if let Some(out) = &mut log
                        && let Err(err) = out.write(&snapshot, recording::now_ms())
                    {
                        log = None;
                        let _ = tx.send(Notice::Error(err.to_string()));
                    }
                    let Ok(mut guard) = slot.lock() else { return };
                    *guard = Some((at, snapshot));
                    drop(guard);
                    wake.request_repaint();
                    match rx.recv_timeout(interval) {
                        Ok(Command::Interval(d)) => interval = d,
                        Ok(Command::Record(false)) => log = None,
                        Ok(Command::Record(true)) => {
                            let result = match Log::start() {
                                Ok((path, writer)) => {
                                    log = Some(writer);
                                    Notice::Opened(path)
                                }
                                Err(err) => Notice::Error(err.to_string()),
                            };
                            let _ = tx.send(result);
                            wake.request_repaint();
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        Ok(Self {
            commands,
            events,
            latest,
        })
    }
    pub(super) fn collect(&self, d: &mut Desktop) {
        if let Ok(mut slot) = self.latest.lock()
            && let Some((at, frame)) = slot.take()
        {
            drop(slot);
            d.receive(frame);
            d.last = Some(at);
        }
        loop {
            match self.events.try_recv() {
                Ok(Notice::Opened(p)) => d.controls.path = Some(p),
                Ok(Notice::Error(reason)) => {
                    d.controls.requested = false;
                    d.controls.error = Some(reason);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    d.disconnected = true;
                    d.controls.requested = false;
                    break;
                }
            }
        }
    }
    pub(super) fn paint(&self, ui: &mut egui::Ui, d: &mut Desktop) {
        let before = d.controls.interval();
        let logging = d.controls.requested;
        d.show(ui);
        if d.controls.interval() != before {
            let _ = self.commands.send(Command::Interval(d.controls.interval()));
        }
        if logging != d.controls.requested {
            let _ = self.commands.send(Command::Record(d.controls.requested));
        }
    }
}
