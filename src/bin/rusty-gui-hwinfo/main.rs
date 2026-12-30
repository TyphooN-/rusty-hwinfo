mod chart;
mod navigation;
mod recording;
mod sampling;
mod table;
mod theme;
use eframe::egui::{self, RichText};
use std::process::ExitCode;
use theme::*;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !args.is_empty() {
        match args.as_slice() {
            [flag] if flag == "-V" || flag == "--version" => {
                println!("rusty-gui-hwinfo {}", env!("CARGO_PKG_VERSION"));
            }
            [flag] if flag == "-h" || flag == "--help" => {
                println!(
                    "rusty-gui-hwinfo — read-only Linux hardware monitor\nUsage: rusty-gui-hwinfo [--version | --help]\nFor terminal and JSON output, use rusty-hwinfo instead."
                );
            }
            _ => {
                eprintln!("rusty-gui-hwinfo: invalid arguments; see --help");
                return ExitCode::from(2);
            }
        }
        return ExitCode::SUCCESS;
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("rusty-gui-hwinfo")
            .with_inner_size([1150., 780.])
            .with_min_inner_size([720., 480.]),
        ..Default::default()
    };
    match eframe::run_native(
        "Rusty HWInfo",
        options,
        Box::new(|cc| Ok(Box::new(Monitor::new(&cc.egui_ctx)?))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rusty-gui-hwinfo: {e}");
            ExitCode::FAILURE
        }
    }
}

use rusty_hwinfo::{
    display,
    model::{Model, View},
    sensors::{Collector, Snapshot},
};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
#[cfg(test)]
mod tests;

struct Monitor {
    desktop: Desktop,
    worker: sampling::Worker,
}
impl Monitor {
    fn new(ctx: &egui::Context) -> std::io::Result<Self> {
        theme::apply(ctx);
        Ok(Self {
            desktop: Desktop::default(),
            worker: sampling::Worker::start(ctx)?,
        })
    }
}
impl eframe::App for Monitor {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.worker.collect(&mut self.desktop);
        ctx.request_repaint_after(Duration::from_secs(1));
    }
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.worker.paint(ui, &mut self.desktop);
    }
}
#[derive(Default)]
struct Desktop {
    page: Page,
    controls: sampling::Controls,
    hide_trace: bool,
    disconnected: bool,
    memory_error: bool,
    pending: Option<mpsc::Receiver<rusty_hwinfo::sensors::memory::Inventory>>,
    query: String,
    details: bool,
    memory: Option<rusty_hwinfo::sensors::memory::Inventory>,
    selection: Option<(String, String)>,
    model: Model,
    last: Option<Instant>,
}
impl Desktop {
    fn receive(&mut self, snapshot: Snapshot) {
        self.model.set_trace_limit(180);
        self.model.update(snapshot);
        self.last = Some(Instant::now());
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
enum Page {
    Summary,
    #[default]
    Sensors,
    Electrical,
    Temperature,
    Cpu,
    Board,
    Memory,
    Graphics,
    Storage,
    Devices,
    Management,
}
impl Page {
    const ALL: [Self; 11] = [
        Self::Summary,
        Self::Sensors,
        Self::Electrical,
        Self::Temperature,
        Self::Cpu,
        Self::Board,
        Self::Memory,
        Self::Graphics,
        Self::Storage,
        Self::Devices,
        Self::Management,
    ];
    fn title(self) -> &'static str {
        match self {
            Self::Summary => "System summary",
            Self::Sensors => "All sensors",
            Self::Electrical => "Electrical",
            Self::Temperature => "Temperature",
            Self::Cpu => "CPU",
            Self::Board => "Motherboard",
            Self::Memory => "Memory",
            Self::Graphics => "Graphics",
            Self::Storage => "Storage",
            Self::Devices => "Devices",
            Self::Management => "Management",
        }
    }
}
