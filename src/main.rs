mod tui;

use rusty_hwinfo::{display, model, sensors};

use model::{Model, View};
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

const HELP: &str = "Rusty HWInfo — read-only Linux hardware monitor
Usage: rusty-hwinfo [--memory | --modules | --cpu | --graphics | --hardware] [--once | --json]
       rusty-hwinfo --dram-ic CODE   Look up a chip marking or G.Skill 042 suffix offline (JSON)
  --memory     DRAM sensors, DDR1–DDR5 timings where available, firmware and SPD
  --modules    Alias for --memory; JSON keeps the inventory-only format
  --cpu        CPU identification, caches, sensors and package power domains
  --graphics   All graphics devices and their sensors
  --hardware   Linux hardware inventory without live sensor groups
  --once       Print one plain report (automatic for pipes)
  --json       Print one JSON document instead of opening the TUI
  -h, --help   Show this help
  -V, --version  Print version

1 Electrical  2 Temperature  3 All sensors  4 Memory  5 CPU  6 Graphics
Tab Cycle     H Hardware     ? Help         Q Quit

Live timings: supported AMD K8, Intel 845 and Xeon controllers, AMD UMC via
compatible ryzen_smu, or an existing corefreq-cli -M report. For protected
Xeon or K8 data, check omarchy-hwinfo-memory.timer.
Stored JEDEC, XMP and EXPO profiles are not active settings.
Optional BMC telemetry: hwinfo-bmc --help. The monitor only reads its cache.
Missing protected power or clocks? Check omarchy-hwinfo-rapl.timer.
On x86-64 Arch, run ./install.sh --sampler-only from the rusty-hwinfo checkout.
Power limits are not measured watts. A dash means no reading, not zero.";

fn report(json: bool, view: View) -> io::Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    if json && view == View::Memory {
        // Keep the unwrapped inventory contract separate from sensor snapshots.
        serde_json::to_writer(&mut out, &sensors::memory::inventory())?;
        writeln!(out)?;
    } else {
        let mut collector = sensors::Collector::system();
        let mut snapshot = collector.snapshot();
        if snapshot
            .groups
            .iter()
            .filter(|g| view.matches_group(g))
            .flat_map(|g| &g.sensors)
            .any(|r| r.status == "warming")
        {
            std::thread::sleep(std::time::Duration::from_millis(250));
            snapshot = collector.snapshot();
        }
        if json {
            snapshot.groups.retain(|g| view.matches_group(g));
            snapshot.hardware.retain(|s| view.matches_section(s.kind));
            if !matches!(view, View::Cpu | View::All | View::Hardware) {
                snapshot.cpu_packages.clear();
            }
            serde_json::to_writer(&mut out, &snapshot)?;
            writeln!(out)?;
        } else {
            let mut model = Model::default();
            model.view = view;
            model.update(snapshot);
            write!(out, "{}", display::plain(&model))?;
            if view == View::Memory {
                writeln!(out)?;
                for line in display::modules(&sensors::memory::inventory(), 256) {
                    writeln!(out, "{}", line.text)?;
                }
            }
        }
    }
    out.flush()
}
fn app() -> io::Result<ExitCode> {
    let (mut view, mut once, mut json) = (None, false, false);
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--dram-ic") {
        let Some(code) = args
            .get(1)
            .and_then(|arg| arg.to_str())
            .filter(|s| args.len() == 2 && !s.starts_with("--"))
        else {
            eprintln!("rusty-hwinfo: expected --dram-ic CODE alone");
            return Ok(ExitCode::from(2));
        };
        let mut out = io::stdout().lock();
        serde_json::to_writer(&mut out, &sensors::memory::dram_lookup(code))?;
        writeln!(out)?;
        return Ok(ExitCode::SUCCESS);
    }
    for arg in args {
        match arg.to_str() {
            Some("--modules" | "--memory") if view.is_none() => view = Some(View::Memory),
            Some("--hardware") if view.is_none() => view = Some(View::Hardware),
            Some("--cpu") if view.is_none() => view = Some(View::Cpu),
            Some("--graphics") if view.is_none() => view = Some(View::Graphics),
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
        report(json, view.unwrap_or(View::All))?;
    } else {
        tui::run(view.unwrap_or_default())?;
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
