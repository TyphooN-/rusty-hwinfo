mod display;
mod model;
mod sensors;
mod tui;

use model::{Model, View};
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

const HELP: &str = "Rusty HWInfo — read-only Linux hardware monitor
Usage: rusty-hwinfo [--modules] [--once | --json]
  --modules    Start on firmware and stored SPD details
  --once       Print one plain report (automatic for pipes)
  --json       Print one JSON document instead of opening the TUI
  -h, --help   Show this help
  -V, --version  Print version

1 Electrical   2 Temperature   3 All   4 Modules   ? Help   Q Quit";

fn report(json: bool, modules: bool) -> io::Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    if modules {
        let inv = sensors::memory::inventory();
        if json {
            serde_json::to_writer(&mut out, &inv)?;
            writeln!(out)?;
        } else {
            writeln!(
                out,
                "Rusty HWInfo · Firmware and stored SPD profiles, not live timings"
            )?;
            for line in display::modules(&inv, 256) {
                writeln!(out, "{}", line.text)?;
            }
        }
    } else {
        let mut collector = sensors::Collector::system();
        let mut snapshot = collector.snapshot();
        if snapshot
            .groups
            .iter()
            .flat_map(|g| &g.sensors)
            .any(|r| r.status == "warming")
        {
            std::thread::sleep(std::time::Duration::from_millis(250));
            snapshot = collector.snapshot();
        }
        if json {
            serde_json::to_writer(&mut out, &snapshot)?;
            writeln!(out)?;
        } else {
            let mut model = Model::default();
            model.update(snapshot);
            write!(out, "{}", display::plain(&model))?;
        }
    }
    out.flush()
}
fn app() -> io::Result<ExitCode> {
    let (mut modules, mut once, mut json) = (false, false, false);
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--modules") => modules = true,
            Some("--once") if !json => once = true,
            Some("--json") if !once => json = true,
            Some("-h" | "--help") => {
                writeln!(io::stdout(), "{HELP}")?;
                return Ok(ExitCode::SUCCESS);
            }
            Some("-V" | "--version") => {
                writeln!(io::stdout(), "rusty-hwinfo {}", env!("CARGO_PKG_VERSION"))?;
                return Ok(ExitCode::SUCCESS);
            }
            _ => {
                eprintln!("rusty-hwinfo: invalid option or conflicting modes; see --help");
                return Ok(ExitCode::from(2));
            }
        }
    }
    if once
        || json
        || !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || std::env::var("TERM").as_deref() == Ok("dumb")
    {
        report(json, modules)?;
    } else {
        tui::run(if modules {
            View::Modules
        } else {
            View::Electrical
        })?;
    }
    Ok(ExitCode::SUCCESS)
}
fn main() -> ExitCode {
    match app() {
        Ok(code) => code,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rusty-hwinfo: {e}");
            ExitCode::FAILURE
        }
    }
}
