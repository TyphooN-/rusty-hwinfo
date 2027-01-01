use crate::model::{Model, Row, View};
use crate::sensors::{Kind, Sensor, memory::Inventory};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub fn clip(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.width() <= width {
        return text.into();
    }
    let mut out = String::new();
    let mut used = 0;
    for part in text.graphemes(true) {
        used += part.width();
        if used >= width {
            break;
        }
        out.push_str(part);
    }
    out.push('…');
    out
}
fn pad(text: &str, width: usize) -> String {
    let mut out = clip(text, width);
    out.push_str(&" ".repeat(width.saturating_sub(out.width())));
    out
}
pub fn value(r: &Sensor, n: Option<f64>) -> String {
    let Some(v) = n else { return "—".into() };
    match r.kind {
        Kind::Power | Kind::Limit => format!("{v:.1} W"),
        Kind::Voltage | Kind::Vid => format!("{v:.3} V"),
        Kind::Current => format!("{v:.3} A"),
        Kind::Temperature => format!("{v:.1} °C"),
        Kind::Fan => format!("{v:.0} RPM"),
        Kind::CpuClock if r.method == "bus_clock" => format!("{v:.2} MHz"),
        Kind::CpuClock | Kind::Clock => format!("{v:.0} MHz"),
        Kind::Percent if r.is_psu_efficiency() => format!("{v:.1} %"),
        Kind::Percent => format!("{v:.0} %"),
        Kind::Availability => "—".into(),
        Kind::Mib => format!("{v:.0} MiB"),
        Kind::MibPerSec => format!("{v:.2} MiB/s"),
    }
}
// Keep units visible in narrow columns; the report and CSV retain the full reading.
fn cell_value(r: &Sensor, n: Option<f64>, width: usize) -> String {
    let text = value(r, n);
    if let Some(mut v) = n
        && matches!(r.kind, Kind::Mib | Kind::MibPerSec)
        && text.len() > width
    {
        let suffix = if r.kind == Kind::MibPerSec { "/s" } else { "" };
        for unit in ["MiB", "GiB", "TiB"] {
            for digits in (0..=1).rev() {
                let short = format!("{v:.digits$} {unit}{suffix}");
                if short.len() <= width {
                    return short;
                }
            }
            v /= 1024.;
        }
    }
    clip(&text, width)
}
pub fn hint(r: &Sensor) -> String {
    if r.status == "sampler_unavailable" {
        return "check RAPL sampler".into();
    }
    if r.status == "unavailable" {
        if r.source == "nvidia-smi/power.draw" {
            return "NVIDIA draw not reported".into();
        }
        if r.method == "sum" {
            return "missing GPU draw".into();
        }
        if r.kind == Kind::Availability {
            return match r.id.as_str() {
                "board/telemetry" => "no board sensors exposed",
                "gpu/telemetry" => "no GPU sensors exposed",
                _ => "no sensors exposed",
            }
            .into();
        }
    }
    let mut description = match r.method {
        "raw" => "raw input",
        "bmc" => "BMC reading",
        "driver_avg" => "driver average",
        "sum" => "GPU sum",
        "package_gpu" => "CPU + GPU estimate, not wall power",
        "limit" => "limit, not draw",
        "request" => "requested VID",
        "contract" => "negotiated, not draw",
        "counter" if r.kind == Kind::Power => "energy delta",
        "counter" => "counter interval",
        "firmware" => "firmware VID",
        "estimated" => "estimated V × A",
        "hwinfo_profile" => "HWiNFO estimate",
        "rapl_service" => "RAPL service average",
        "bus_clock" => "TSC-derived base",
        "ring_clock" => "uncore ratio",
        "scaling_clock" => "scaling frequency",
        _ => "driver reading",
    }
    .to_owned();
    if r.shared_policy {
        description.push_str(" · shared policy");
    }
    if let (Some(mv), Some(k)) = (r.raw_mv, r.scale) {
        description.push_str(&format!(" · {mv} mV × {k}"));
    }
    if r.status.is_empty() {
        description
    } else {
        format!("{} · {description}", r.status.replace('_', " "))
    }
}
pub fn inspector(r: &Sensor) -> String {
    if r.status == "sampler_unavailable" {
        return format!(
            "{} · check omarchy-hwinfo-rapl.timer · {}",
            r.label, r.source
        );
    }
    format!("{} · {} · {}", r.label, hint(r), r.source)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Body,
    Device,
    Muted,
    Warning,
    Current,
    Focus,
    Active,
}
pub struct Line {
    pub text: String,
    pub tone: Tone,
    pub accent: Option<(std::ops::Range<usize>, Tone)>,
    pub detail: String,
    pub group: Option<String>,
}
impl Line {
    pub fn new(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
            accent: None,
            detail: String::new(),
            group: None,
        }
    }
}
pub struct Table {
    label: usize,
    count: usize,
    cell: usize,
    source: usize,
}
impl Table {
    pub fn new(width: usize) -> Self {
        let count = if width >= 72 {
            4
        } else if width >= 60 {
            3
        } else {
            1
        };
        let cell = if width >= 90 { 12 } else { 11 };
        let source = if width >= 106 {
            (width - 86).min(46)
        } else {
            0
        };
        Self {
            label: width.saturating_sub(count * cell + source + 4),
            count,
            cell,
            source,
        }
    }
    pub fn header(&self) -> Line {
        let mut text = format!("   {}", pad("Sensor", self.label));
        for title in ["Current", "Min", "Max", "Avg"].iter().take(self.count) {
            text.push_str(&format!("{title:>w$}", w = self.cell));
        }
        if self.source > 0 {
            text.push_str("   Source");
        }
        Line::new(text, Tone::Muted)
    }
    pub fn rows(&self, model: &Model) -> Vec<Line> {
        let mut lines = vec![];
        for row in model.rows() {
            let line = match row {
                Row::Group(g, count) => {
                    let marker = if model.collapsed.contains(&g.id) {
                        '+'
                    } else {
                        '−'
                    };
                    let mut heading = format!("  {marker} {}  ({count})", g.label);
                    let width = self.label + self.cell * self.count + self.source + 4;
                    if heading.width() + 2 + g.detail.width() <= width && g.label != g.detail {
                        heading.push_str("  ");
                        heading.push_str(&g.detail);
                    }
                    let mut line = Line::new(heading, Tone::Device);
                    line.detail = if g.detail.is_empty() {
                        g.label.clone()
                    } else {
                        g.detail.clone()
                    };
                    line.group = Some(g.id.clone());
                    line
                }
                Row::Sensor(g, s, clock) => {
                    let mut label = s.label.clone();
                    let mut detail = inspector(s);
                    if let Some(c) = clock {
                        label = format!("{label} · {}", value(c, c.value));
                        detail =
                            format!("{} · {}  |  {} · {}", s.label, s.source, hint(c), c.source);
                    } else if s.method == "package_gpu" {
                        label.insert_str(0, "~ ");
                    } else if s.method == "hwinfo_profile" || s.method == "estimated" {
                        label.push_str(" ~");
                    }
                    let mut text = format!("   {}", pad(&label, self.label));
                    let start = text.len();
                    let stats = model.stats(g, s);
                    let cells = [
                        s.value,
                        stats.map(|h| h.min),
                        stats.map(|h| h.max),
                        stats.map(|h| h.avg),
                    ];
                    let mut end = start;
                    for (i, n) in cells.into_iter().take(self.count).enumerate() {
                        let val = cell_value(s, n, self.cell - 1);
                        text.push_str(&" ".repeat(self.cell.saturating_sub(val.width())));
                        text.push_str(&val);
                        if i == 0 {
                            end = text.len()
                        }
                    }
                    if self.source > 0 {
                        text.push_str("   ");
                        text.push_str(&clip(&hint(s), self.source - 3));
                    }
                    let mut line = Line::new(text, Tone::Body);
                    line.accent = Some((
                        start..end,
                        if s.value.is_none() {
                            Tone::Warning
                        } else {
                            Tone::Current
                        },
                    ));
                    line.detail = detail;
                    line.group = Some(g.id.clone());
                    line
                }
            };
            lines.push(line);
        }
        lines
    }
}
fn capacity(mib: u64) -> String {
    if mib.is_multiple_of(1024) {
        format!("{} GiB", mib / 1024)
    } else {
        format!("{mib} MiB")
    }
}
fn fields(items: &[&str]) -> String {
    items
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}
fn wrap(lines: &mut Vec<Line>, text: &str, width: usize) {
    let mut part = String::new();
    for word in text.split_whitespace() {
        if !part.is_empty() && part.width() + word.width() + 1 > width.saturating_sub(5) {
            lines.push(Line::new(format!("    {part}"), Tone::Body));
            part.clear();
        }
        if !part.is_empty() {
            part.push(' ')
        }
        for g in word.graphemes(true) {
            if part.width() + g.width() > width.saturating_sub(5) {
                lines.push(Line::new(format!("    {part}"), Tone::Body));
                part.clear();
            }
            part.push_str(g);
        }
    }
    if !part.is_empty() {
        lines.push(Line::new(format!("    {part}"), Tone::Body));
    }
}
pub fn hardware(model: &Model, width: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    if !matches!(model.view, View::Cpu | View::Graphics | View::Hardware) {
        return lines;
    }
    for section in &model.snapshot.hardware {
        if !model.view.matches_section(section.kind) {
            continue;
        }
        let start = lines.len();
        wrap(&mut lines, &section.title, width);
        for line in &mut lines[start..] {
            line.tone = Tone::Device;
        }
        for [label, value] in &section.fields {
            wrap(&mut lines, &format!("{label}: {value}"), width);
        }
        for line in &mut lines[start..] {
            line.detail = format!("{} · Linux inventory at startup", section.title);
        }
    }
    lines
}
pub fn processors(model: &Model, width: usize) -> Vec<Line> {
    if !matches!(model.view, View::Cpu | View::Hardware) {
        return vec![];
    }
    package_details(model, width)
}
pub fn package_details(model: &Model, width: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    for p in &model.snapshot.cpu_packages {
        let mut parts = vec![format!("Socket {}", p.socket)];
        if let Some(n) = p.cores {
            parts.push(format!("{n} core{}", if n == 1 { "" } else { "s" }));
        }
        parts.push(format!(
            "{} thread{}",
            p.threads,
            if p.threads == 1 { "" } else { "s" }
        ));
        if let Some(n) = p.dies.filter(|&n| n > 1) {
            parts.push(format!("{n} dies"));
        }
        let start = lines.len();
        wrap(&mut lines, &parts.join(" · "), width);
        for l in &mut lines[start..] {
            l.tone = Tone::Device;
        }
        wrap(&mut lines, &p.name, width);
        parts.clear();
        if !p.vendor.is_empty() {
            parts.push(p.vendor.to_owned());
        }
        for (key, n) in [
            ("family", p.family),
            ("model", p.model),
            ("stepping", p.stepping),
        ] {
            if let Some(v) = n {
                parts.push(format!("{key} {v}"));
            }
        }
        if !p.microcode.is_empty() {
            parts.push(format!("microcode {}", p.microcode));
        }
        wrap(&mut lines, &parts.join(" · "), width);
        if !p.features.is_empty() {
            wrap(
                &mut lines,
                &format!("Instructions: {}", p.features.join(" ")),
                width,
            );
        }
        for c in &p.caches {
            let size = if c.size_kib.is_multiple_of(1024) {
                format!("{} MiB", c.size_kib / 1024)
            } else {
                format!("{} KiB", c.size_kib)
            };
            parts.clear();
            parts.push(format!("L{} {} {} × {size}", c.level, c.kind, c.count));
            if let Some(n) = c.ways {
                parts.push(format!("{n}-way"));
            }
            if let Some(n) = c.line_bytes {
                parts.push(format!("{n} B line"));
            }
            if c.shared_threads > 1 {
                parts.push(format!("shared by {} threads", c.shared_threads));
            }
            wrap(&mut lines, &parts.join(" · "), width);
        }
    }
    for line in &mut lines {
        line.detail = "CPU identification · /proc/cpuinfo and Linux CPU topology / cache".into();
    }
    lines
}

fn active_timings(lines: &mut Vec<Line>, inv: &Inventory, width: usize) {
    let controller = &inv.controller;
    let kind = inv.modules.first().map(|m| m.kind.as_str()).filter(|k| {
        matches!(
            *k,
            "DDR"
                | "DDR1"
                | "DDR2"
                | "DDR3"
                | "DDR4"
                | "DDR5"
                | "LPDDR2"
                | "LPDDR3"
                | "LPDDR4"
                | "LPDDR5"
        ) && inv.modules.iter().all(|m| m.kind == *k)
    });
    let split = controller
        .sets
        .iter()
        .any(|s| s.timings.contains_key("tRCD_RD"));
    let title = if controller.status.is_empty() {
        let sequence = if split {
            "CL-tRCD(R/W)-tRP-tRAS"
        } else {
            "CL-tRCD-tRP-tRAS"
        };
        format!("Active {} · {sequence}", controller.kind.unwrap_or("DDR4"))
    } else {
        let why = match controller.status {
            "sampler_unavailable" => "no recent sample",
            "undecoded" => "no decoded channels",
            _ => "no live source",
        };
        match kind {
            Some(k) => format!("{k} · active timings unavailable · {why}"),
            None => format!("Active timings unavailable · {why}"),
        }
    };
    let tone = if controller.status.is_empty() {
        Tone::Current
    } else {
        Tone::Muted
    };
    let mut heading = Line::new(format!("  {title}"), tone);
    heading.detail = "Controller snapshot · R to refresh".into();
    lines.push(heading);
    if matches!(controller.status, "unsupported" | "sampler_unavailable") {
        return;
    }
    let state = match controller.scrambling {
        Some(true) => "on",
        Some(false) => "off",
        None => "unknown",
    };
    let mut status = vec![];
    match controller.source {
        Some("corefreq") => status.push("CoreFreq".into()),
        Some("amd_umc") => status.push("AMD UMC · ryzen_smu".into()),
        Some("amd_k8") => status.push("AMD K8".into()),
        Some("intel_845") => status.push("Intel 845".into()),
        _ => {}
    }
    if controller.source.is_none() {
        status.push(format!("Scrambling {state}"));
    }
    if let Some(grade) = controller.grade {
        status.push(format!("DDR4-{grade} minima"));
    }
    if controller.undecoded > 0 {
        status.push(format!("Undecoded: {}", controller.undecoded));
    }
    let first = lines.len();
    wrap(lines, &status.join(" · "), width);
    for set in &controller.sets {
        let t = &set.timings;
        let rcd = if split {
            let wr = t
                .get("tRCD_WR")
                .map_or_else(|| "—".to_owned(), u32::to_string);
            format!("{}/{wr}", t["tRCD_RD"])
        } else {
            t["tRCD"].to_string()
        };
        let primary = format!("{}-{rcd}-{}-{}", set.cas(), t["tRP"], t["tRAS"]);
        let label = if controller.kind == Some("DDR1") {
            "PCI"
        } else {
            "Channels"
        };
        let mut title = format!("{label} {} · {primary}", set.channels.join(", "));
        if let Some(cr) = set.timings.get("CR") {
            title.push_str(&format!(" · CR={cr}T"));
        }
        if let (Some(wr), Some(rtp)) = (set.chips.get("tWR"), set.chips.get("tRTP")) {
            title.push_str(&format!(" · MR0 tWR={wr} tRTP={rtp}"));
        }
        let start = lines.len();
        wrap(lines, &title, width);
        for line in &mut lines[start..] {
            line.tone = Tone::Device;
        }
        let cycles = set
            .cycles()
            .filter(|(name, _)| {
                !matches!(
                    *name,
                    "CL" | "tRCD" | "tRCD_RD" | "tRCD_WR" | "tRP" | "tRAS" | "CR"
                )
            })
            .map(|(name, n)| format!("{name}={n}"))
            .collect::<Vec<_>>()
            .join(" ");
        if !cycles.is_empty() {
            wrap(lines, &format!("Cycles: {cycles}"), width);
        }
        if let Some(modes) = &set.modes
            && !modes.is_empty()
        {
            let values = modes
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join(" ");
            wrap(lines, &format!("Modes: {values}"), width);
        }
        if !set.below.is_empty() {
            let fast = set
                .cycles()
                .filter_map(|(name, n)| set.below.get(name).map(|min| format!("{name}={n}/{min}")))
                .collect::<Vec<_>>()
                .join(" ");
            let start = lines.len();
            wrap(lines, &format!("Below minimum (actual/min): {fast}"), width);
            for line in &mut lines[start..] {
                line.tone = Tone::Warning;
            }
        }
    }
    for line in &mut lines[first..] {
        line.detail = if controller.source.is_none() {
            "Active timings in cycles · MR0: values programmed into the chips"
        } else {
            "Active controller timings in cycles"
        }
        .into();
    }
}

pub fn modules(inv: &Inventory, width: usize) -> Vec<Line> {
    let mut lines = vec![];
    if inv.modules.is_empty() {
        let message = if inv.firmware {
            "No populated slots reported by firmware."
        } else {
            "Firmware module details unavailable."
        };
        lines.push(Line::new(format!("  {message}"), Tone::Warning));
    } else {
        let total = capacity(inv.modules.iter().map(|m| m.size_mib).sum());
        lines.push(Line::new(
            format!(
                "  {total} · {} populated slots · Firmware",
                inv.modules.len()
            ),
            Tone::Current,
        ));
    }
    active_timings(&mut lines, inv, width);
    for m in &inv.modules {
        let ranks = m.ranks.map(|n| format!("{n}R")).unwrap_or_default();
        let header = fields(&[
            &m.slot,
            &m.bank,
            &capacity(m.size_mib),
            &m.kind,
            &m.form,
            &ranks,
        ]);
        let mut line = Line::new(format!("  {header}"), Tone::Device);
        line.detail = header;
        lines.push(line);
        let maker = if m.manufacturer_source == "part_number" {
            format!("{} (part-number match)", m.manufacturer)
        } else {
            m.manufacturer.clone()
        };
        wrap(&mut lines, &fields(&[&maker, &m.part]), width);
        let mut config = vec![];
        if let Some(r) = m.configured_mts {
            config.push(format!("Configured {r} MT/s"));
            if m.kind.starts_with("DDR") || m.kind.starts_with("LPDDR") {
                config.push(format!("{:.1} MHz equiv.", f64::from(r) / 2.0));
            }
        }
        if let Some(mv) = m.configured_mv {
            config.push(format!("Configured {:.3} V", f64::from(mv) / 1000.));
        }
        if let Some(r) = m.max_mts {
            config.push(format!("Max {r} MT/s"));
        }
        wrap(&mut lines, &config.join(" · "), width);
    }
    lines.push(Line::new("  Stored SPD · CL-tRCD-tRP-tRAS", Tone::Current));
    if inv.spd.iter().all(|d| d.profiles.is_empty()) {
        lines.push(Line::new(
            "  No readable SPD timing profiles.",
            Tone::Warning,
        ));
    }
    for d in &inv.spd {
        let header = fields(&[&d.address, d.kind, &d.manufacturer, &d.part]);
        let mut line = Line::new(format!("  {header}"), Tone::Device);
        line.detail = header;
        lines.push(line);
        if let Some(rev) = &d.module_revision {
            wrap(&mut lines, &format!("Module rev. {rev}"), width);
        }
        if let Some(c) = &d.dram {
            let density = match c.density_mbit {
                Some(n) if n >= 1024 => format!("{} Gbit", n / 1024),
                Some(n) => format!("{n} Mbit"),
                None => String::new(),
            };
            let mut info = vec!["DRAM".to_owned()];
            if !c.manufacturer.is_empty() {
                info.push(c.manufacturer.into());
            }
            if !c.stepping.is_empty() {
                info.push(format!("stepping {}", c.stepping));
            }
            let desc = fields(&[&info.join(" "), &density, &c.organization]);
            wrap(&mut lines, &desc, width);
            let die = if c.die.is_empty() {
                "Die unknown".to_owned()
            } else {
                format!("{} ({})", c.die, c.confidence)
            };
            wrap(&mut lines, &format!("{die} · {}", c.evidence), width);
            if !c.note.is_empty() {
                wrap(&mut lines, &format!("OC history: {}", c.note), width);
            }
        }
        for p in &d.profiles {
            let (cas, rcd, rp, ras) = p.cycles;
            let name = if p.kind == "expo" {
                format!("EXPO #{}", p.number)
            } else if p.kind == "xmp" {
                let version = match d.kind {
                    "DDR3" => "1.x",
                    "DDR5" => "3.0",
                    _ => "2.0",
                };
                format!("XMP {version} #{}", p.number)
            } else {
                "JEDEC base".into()
            };
            wrap(
                &mut lines,
                &format!(
                    "{name} · {} MT/s · {}-{rcd}-{rp}-{ras} · {:.3} V",
                    p.rate,
                    cas.clocks(),
                    f64::from(p.mv) / 1000.
                ),
                width,
            );
            let extra = p
                .secondary
                .iter()
                .map(|(key, clocks)| format!("{key}={clocks}"))
                .collect::<Vec<_>>()
                .join(" · ");
            wrap(&mut lines, &extra, width);
        }
    }
    if inv.spd_unreadable > 0 {
        lines.push(Line::new(
            format!("  Unreadable SPD devices: {}", inv.spd_unreadable),
            Tone::Warning,
        ));
    }
    lines
}
pub fn plain(model: &Model) -> String {
    let mut report = format!("Rusty HWInfo · {}\n", model.view.title());
    for line in processors(model, 256) {
        report.push_str(&line.text);
        report.push('\n');
    }
    let mut groups = model.groups().peekable();
    if groups.peek().is_none() && model.view != View::Hardware {
        report.push_str(match model.view {
            View::All => "No sensors exposed by the kernel.\n",
            View::Memory => "No DRAM sensors available.\n",
            _ => "No sensors available in this view.\n",
        });
    }
    for g in groups {
        report.push_str(&format!("\n{}  [{}]\n", g.label, g.detail));
        for s in &g.sensors {
            report.push_str(&format!(
                "  {}: {}  ({}, {})\n",
                s.label,
                value(s, s.value),
                hint(s),
                s.source
            ));
        }
    }
    for line in hardware(model, 256) {
        report.push_str(&line.text);
        report.push('\n');
    }
    if model.view == View::Hardware
        && model.snapshot.cpu_packages.is_empty()
        && model.snapshot.hardware.is_empty()
    {
        report.push_str("No hardware information available.\n");
    }
    if model.snapshot.truncated {
        report.push_str("Sensor or inventory list truncated.\n");
    }
    report
}
pub fn tabs(view: View, width: usize) -> Line {
    if view == View::Hardware {
        return Line::new(" [H Hardware]    1–6 Sensors", Tone::Current);
    }
    let mut line = Line::new("", Tone::Body);
    for (index, v) in crate::model::TABS.into_iter().enumerate() {
        let title = match v {
            View::Electrical if width < 42 => "El.",
            View::Temperature if width < 42 => "°C",
            View::Graphics if width < 47 => "GPU",
            View::Electrical if width < 60 => "Elec",
            View::Temperature if width < 60 => "Temp",
            View::All if width < 68 => "All",
            _ => v.title(),
        };
        if index > 0 {
            line.text.push_str(if width >= 73 { "  " } else { " " });
        }
        let start = line.text.len();
        let key = index + 1;
        if v == view {
            line.text.push_str(&format!("[{key} {title}]"));
            line.accent = Some((start..line.text.len(), Tone::Active));
        } else {
            line.text.push_str(&format!("{key} {title}"));
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipping_preserves_graphemes_and_columns() {
        assert_eq!(clip("电压 A", 3), "电…");
        assert_eq!(clip("e\u{301}bcde", 2), "e\u{301}…");
        for w in 39..150 {
            let table = Table::new(w);
            assert!(table.header().text.width() <= w);
            for (i, v) in crate::model::TABS.into_iter().enumerate() {
                let line = tabs(v, w);
                assert!(line.text.width() <= w, "width {w}: {}", line.text);
                assert!(
                    line.text.contains("4 Memory")
                        && line.text.contains("5 CPU")
                        && line.text.contains("6 G")
                );
                let (selected, _) = line.accent.unwrap();
                assert!(line.text[selected].starts_with(&format!("[{} ", i + 1)));
                if w >= 79 {
                    assert!(
                        line.text.contains("3 All sensors") && line.text.contains("6 Graphics")
                    );
                }
            }
        }
    }
    #[test]
    fn package_power_uses_tenths_in_reports_and_history() {
        use crate::sensors::{Group, Snapshot};
        let mut model = Model::default();
        for (stamp, watts) in [(1, 50.0), (2, 52.4)] {
            let mut cpu = Group::new("pkg", "cpu", "CPU", "");
            let mut power = Sensor::new(
                "pkg",
                "Package power",
                Kind::Power,
                Ok(watts),
                "rapl_service",
                "omarchy-hwinfo-rapl",
            );
            power.sample_ms = Some(stamp);
            cpu.sensors.push(power);
            model.update(Snapshot {
                groups: vec![cpu],
                ..Snapshot::default()
            });
        }
        for view in [View::Electrical, View::All, View::Cpu] {
            model.view = view;
            let rows = Table::new(80).rows(&model);
            let cells = rows[1].text.split_whitespace().collect::<Vec<_>>();
            assert_eq!(cells.join(" "), "Package power 52.4 W 50.0 W 52.4 W 51.2 W");
        }
        assert!(plain(&model).contains("Package power: 52.4 W  (RAPL service average,"));
    }
    #[test]
    fn package_clocks_show_bclk_precision_and_sources() {
        use crate::sensors::{Group, Snapshot};
        let mut model = Model::default();
        let mut g = Group::new("cpu", "cpu", "CPU", "");
        g.sensors.push(Sensor::new(
            "clock:base",
            "Base clock",
            Kind::CpuClock,
            Ok(104.09375),
            "bus_clock",
            "TSC ÷ 22",
        ));
        g.sensors.push(Sensor::new(
            "clock:ring:0:0",
            "Ring clock",
            Kind::CpuClock,
            Ok(27.0 * 104.09375),
            "ring_clock",
            "intel_uncore_frequency/package_00_die_00 × base clock",
        ));
        model.update(Snapshot {
            groups: vec![g],
            ..Snapshot::default()
        });
        for view in [View::Electrical, View::All, View::Cpu] {
            model.view = view;
            let rows = Table::new(79).rows(&model);
            assert_eq!(rows[1].text.matches("104.09 MHz").count(), 4);
            assert!(rows[1].detail.contains("TSC ÷ 22"));
            assert!(rows[2].text.contains("2811 MHz"));
            assert!(!rows[2].detail.contains("driver reading"));
        }
        let report = plain(&model);
        assert!(report.contains("Base clock: 104.09 MHz"));
        assert!(report.contains("Ring clock: 2811 MHz"));
    }
    #[test]
    fn missing_power_explains_the_source_instead_of_calling_it_a_driver_reading() {
        let mut row = Sensor::new(
            "nvidia/power.draw",
            "GPU power",
            Kind::Power,
            Err("unavailable"),
            "reading",
            "nvidia-smi/power.draw",
        );
        assert_eq!(hint(&row), "NVIDIA draw not reported");
        row.status = "sampler_unavailable";
        row.method = "rapl_service";
        assert!(inspector(&row).contains("omarchy-hwinfo-rapl.timer"));
        assert!(hint(&row).contains("sampler"));
    }
    #[test]
    fn missing_not_zero_and_estimates_explained() {
        let mut r = Sensor::new("v", "rail", Kind::Voltage, Ok(1.4), "hwinfo_profile", "in1");
        r.scale = Some(2);
        r.raw_mv = Some(700);
        assert!(hint(&r).contains("700 mV × 2"));
        assert_eq!(value(&r, None), "—");
        assert_eq!(value(&r, Some(0.)), "0.000 V");
    }
    #[test]
    fn activity_counters_are_not_reported_as_power() {
        for kind in [Kind::Percent, Kind::MibPerSec] {
            let row = Sensor::new(
                "rate",
                "Usage",
                kind,
                Err("warming"),
                "counter",
                "/proc/stat",
            );
            assert_eq!(hint(&row), "warming · counter interval");
        }
        let watts = Sensor::new(
            "watts",
            "Package",
            Kind::Power,
            Ok(8.),
            "counter",
            "energy_uj",
        );
        assert_eq!(hint(&watts), "energy delta");
    }
    #[test]
    fn activity_cells_keep_the_unit_in_narrow_terminals() {
        use crate::sensors::{Group, Snapshot};
        let mut group = Group::new("disk", "storage", "Drive", "");
        group.sensors.push(Sensor::new(
            "read",
            "Read rate",
            Kind::MibPerSec,
            Ok(1234.55),
            "counter",
            "stat",
        ));
        let mut m = Model::default();
        m.view = View::All;
        m.update(Snapshot {
            groups: vec![group],
            ..Default::default()
        });
        for width in [79, 119] {
            let text = &Table::new(width).rows(&m)[1].text;
            assert_eq!(text.matches("MiB/s").count(), 4, "{text}");
            assert!(text.width() <= width);
        }
        assert!(plain(&m).contains("1234.55 MiB/s"));
    }
}
