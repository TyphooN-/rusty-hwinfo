use crate::display::{self, Line, Table, Tone, clip};
use crate::model::{Model, TABS, View};
use crate::sensors::{
    Collector,
    memory::{self, Inventory},
};
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{
        Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor,
    },
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

struct Terminal;
impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            ResetColor,
            SetAttribute(Attribute::Reset),
            cursor::Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}
fn ink(out: &mut impl Write, tone: Tone, color: bool) -> io::Result<()> {
    queue!(out, SetAttribute(Attribute::Reset))?;
    if matches!(tone, Tone::Device | Tone::Focus | Tone::Active) {
        queue!(out, SetAttribute(Attribute::Bold))?;
    }
    if !color || tone == Tone::Body {
        return Ok(());
    }
    let index = match tone {
        Tone::Current => 80,
        Tone::Device => 147,
        Tone::Muted => 248,
        Tone::Warning => 222,
        Tone::Active => {
            queue!(out, SetBackgroundColor(Color::AnsiValue(80)))?;
            16
        }
        _ => 15,
    };
    queue!(out, SetForegroundColor(Color::AnsiValue(index)))
}
fn paint(lines: &[Line], width: usize, color: bool) -> io::Result<()> {
    let mut out = Vec::new();
    for (y, line) in lines.iter().enumerate() {
        queue!(
            out,
            cursor::MoveTo(0, y as u16),
            Clear(ClearType::CurrentLine)
        )?;
        let text = clip(&line.text, width);
        ink(&mut out, line.tone, color)?;
        if let Some((range, tone)) = &line.accent
            && let Some(span) = text.get(range.clone())
        {
            queue!(out, Print(&text[..range.start]))?;
            ink(&mut out, *tone, color)?;
            queue!(out, Print(span))?;
            ink(&mut out, line.tone, color)?;
            queue!(out, Print(&text[range.end..]))?;
        } else {
            queue!(out, Print(text))?;
        }
        queue!(out, SetAttribute(Attribute::Reset))?;
    }
    queue!(out, Clear(ClearType::FromCursorDown))?;
    let mut stdout = io::stdout().lock();
    stdout.write_all(&out)?;
    stdout.flush()
}

#[derive(Default)]
struct Screen {
    model: Model,
    previous_view: View,
    inventory: Option<Inventory>,
    pending: Option<Receiver<Inventory>>,
    cursor: usize,
    top: usize,
    page: usize,
    compact: bool,
    help: bool,
    lines: Vec<Line>,
    updated: Option<Instant>,
    stale: bool,
    notice: Option<(Instant, &'static str)>,
}
impl Screen {
    fn load(&mut self) -> io::Result<()> {
        if self.pending.is_some() {
            return Ok(());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("inventory".into())
            .spawn(move || {
                let _ = tx.send(memory::inventory());
            })?;
        self.inventory = None;
        self.pending = Some(rx);
        Ok(())
    }
    fn switch(&mut self, v: View) -> io::Result<()> {
        if v == View::Hardware {
            self.previous_view = self.model.view;
        }
        self.model.view = v;
        self.cursor = 0;
        self.top = 0;
        self.notice = None;
        if v == View::Memory && self.inventory.is_none() {
            self.load()?;
        }
        Ok(())
    }
    fn key(&mut self, key: KeyEvent) -> io::Result<bool> {
        use KeyCode::*;
        if matches!(key.code, Char('q' | 'Q'))
            || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == Char('c'))
        {
            return Ok(false);
        }
        if self.help {
            self.help = false;
            return Ok(true);
        }
        match key.code {
            Esc => return Ok(false),
            Char('?') => self.help = true,
            Char('h' | 'H') => self.switch(if self.model.view == View::Hardware {
                self.previous_view
            } else {
                View::Hardware
            })?,
            Char(n @ '1'..='6') => self.switch(TABS[n as usize - '1' as usize])?,
            Tab | Right | BackTab | Left if self.model.view == View::Hardware => {
                self.switch(self.previous_view)?
            }
            Tab | Right | BackTab | Left => {
                let index = TABS
                    .iter()
                    .position(|v| *v == self.model.view)
                    .unwrap_or_default();
                let step = if matches!(key.code, BackTab | Left) {
                    TABS.len() - 1
                } else {
                    1
                };
                self.switch(TABS[(index + step) % TABS.len()])?;
            }
            Char('s' | 'S') => self.compact = !self.compact,
            Char('r' | 'R') if self.model.view == View::Memory => self.load()?,
            Char('r' | 'R') => {
                self.model.reset();
                self.notice = Some((Instant::now(), "Statistics reset"));
            }
            Up | Char('k') => self.cursor = self.cursor.saturating_sub(1),
            Down | Char('j') => self.cursor = self.cursor.saturating_add(1),
            PageUp => self.cursor = self.cursor.saturating_sub(self.page),
            PageDown => self.cursor = self.cursor.saturating_add(self.page),
            Home => self.cursor = 0,
            End => self.cursor = self.lines.len().saturating_sub(1),
            Enter => {
                if let Some(id) = self.lines.get(self.cursor).and_then(|l| l.group.as_ref()) {
                    self.cursor = self
                        .lines
                        .iter()
                        .position(|l| l.group.as_ref() == Some(id))
                        .unwrap_or_default();
                    if !self.model.collapsed.remove(id) {
                        self.model.collapsed.insert(id.clone());
                    }
                }
            }
            Char('g' | 'G') => {
                let devices = self
                    .lines
                    .iter()
                    .filter(|l| l.tone == Tone::Device)
                    .filter_map(|l| l.group.as_ref());
                let open = devices.clone().any(|id| self.model.collapsed.contains(id));
                for id in devices {
                    if open {
                        self.model.collapsed.remove(id);
                    } else {
                        self.model.collapsed.insert(id.clone());
                    }
                }
                self.cursor = 0;
            }
            _ => {}
        }
        Ok(true)
    }
    fn frame(&mut self, w: usize, h: usize) -> Vec<Line> {
        use Tone::*;
        // The renderer reserves the final column to avoid autowrap.
        if w < 39 || h < 9 {
            return vec![Line::new("Resize to 40×9 or larger · Q quit", Warning)];
        }
        if self.help {
            return [
                " Rusty HWInfo   /   Keyboard",
                " 1 Electrical  2 Temperature  3 All",
                " 4 Memory      5 CPU     6 Graphics",
                " Tab/←/→  Cycle     ↑↓ or k/j  Move",
                " PgUp/PgDn  Page    Home/End  Jump",
                " Enter  Fold device   G  Fold/open all",
                " R  Reset stats / refresh Memory",
                " S Compact   H Hardware   ~ Estimate",
                " Q  Quit     Any other key  Back",
            ]
            .iter()
            .enumerate()
            .map(|(i, msg)| Line::new(*msg, if i == 0 { Current } else { Body }))
            .collect();
        }
        let hardware = self.model.view == View::Hardware;
        let memory = self.model.view == View::Memory;
        let table = Table::new(w);
        let mut frame = vec![];
        let status = if self.stale {
            "STALE"
        } else if self.updated.is_some() {
            "LIVE"
        } else {
            "WAIT"
        };
        if !self.compact {
            let (total, groups) = self.model.view_counts();
            let sensor = if total == 1 { "sensor" } else { "sensors" };
            let heading = if hardware {
                if self.model.snapshot.truncated {
                    " Rusty HWInfo    HARDWARE · truncated".to_owned()
                } else {
                    " Rusty HWInfo    HARDWARE INVENTORY".to_owned()
                }
            } else if memory && groups == 0 {
                " Rusty HWInfo    MEMORY INVENTORY".to_owned()
            } else if self.model.snapshot.truncated {
                format!(" Rusty HWInfo    {status} · truncated")
            } else if memory {
                format!(" Rusty HWInfo    MEMORY · DRAM {status}")
            } else if w < 56 {
                format!(" Rusty HWInfo    {status} · {total} {sensor}")
            } else {
                let group = if groups == 1 { "group" } else { "groups" };
                format!(" Rusty HWInfo    {status}  ·  {total} {sensor}  ·  {groups} {group}")
            };
            let caution = self.stale || self.model.snapshot.truncated;
            frame.push(Line::new(heading, if caution { Warning } else { Current }));
        }
        frame.push(display::tabs(self.model.view, w));
        self.lines = display::processors(&self.model, w);
        let cpu_lines = self.lines.len();
        let rows = table.rows(&self.model);
        if cpu_lines > 0 && !rows.is_empty() {
            self.lines.push(table.header());
        }
        self.lines.extend(rows);
        let sensor_lines = self.lines.len();
        self.lines.extend(display::hardware(&self.model, w));
        let has_details = self.lines.len() > sensor_lines;
        if memory {
            if let Some(inv) = &self.inventory {
                self.lines.extend(display::modules(inv, w));
            } else {
                self.lines
                    .push(Line::new("  Reading memory inventory…", Muted));
            }
        }
        if self.lines.is_empty() {
            self.lines.push(Line::new(
                if self.updated.is_none() {
                    "  Reading sensors…"
                } else if hardware {
                    "  No hardware information available."
                } else {
                    "  No sensors available in this view."
                },
                Warning,
            ));
        }
        let count = self.lines.len();
        self.cursor = self.cursor.min(count - 1);
        // One scroll range; pin the header appropriate for the first visible row.
        self.page = h - frame.len() - 3;
        self.top = self
            .top
            .min(self.cursor)
            .min(count.saturating_sub(self.page))
            .max((self.cursor + 1).saturating_sub(self.page));
        frame.push(if hardware || (has_details && self.top >= sensor_lines) {
            Line::new(" Hardware · Linux inventory", Muted)
        } else if cpu_lines > 0 && self.top <= cpu_lines {
            Line::new(" Processor · Topology · Cache", Muted)
        } else if memory && self.top >= sensor_lines {
            Line::new(" Controller · Firmware · Stored SPD", Muted)
        } else {
            table.header()
        });
        for i in self.top..self.top + self.page {
            if let Some(row) = self.lines.get(i) {
                let mut line = Line::new(&row.text, row.tone);
                line.accent = row.accent.clone();
                if i == self.cursor && line.text.starts_with(' ') {
                    line.text.replace_range(..1, ">");
                    line.tone = Focus;
                }
                frame.push(line);
            } else {
                frame.push(Line::new("", Body));
            }
        }
        let detail = &self.lines[self.cursor].detail;
        let (note, tone) = if self.stale && (!memory || self.cursor < sensor_lines) {
            ("STALE · waiting for sensor update", Warning)
        } else if let Some((_, message)) = self.notice {
            (message, Current)
        } else if detail.is_empty() && memory {
            ("SPD addresses are not slot numbers.", Muted)
        } else {
            (detail.as_str(), Muted)
        };
        frame.push(Line::new(format!(" {note}"), tone));
        let action = if memory { "R Refresh" } else { "R Reset" };
        let keys = if hardware {
            "↑↓ Move  H Back  ? Help  Q Quit".to_owned()
        } else if w >= 72 {
            format!(
                "↑↓ Move  {}  {action}  H Hardware  S {}  ? Help  Q Quit",
                if memory { "PgDn Page" } else { "Enter Fold" },
                if self.compact { "Expand" } else { "Compact" }
            )
        } else {
            format!("{action}  H Info  ? Help  Q Quit")
        };
        frame.push(Line::new(
            format!(" {}/{}  {keys}", self.cursor + 1, count),
            Current,
        ));
        frame
    }
}

pub fn run(start: View) -> io::Result<()> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("sensors".into())
        .spawn(move || {
            let mut collector = Collector::system();
            while tx.send(collector.snapshot()).is_ok() {
                thread::sleep(Duration::from_millis(1500));
            }
        })?;
    let mut screen = Screen::default();
    screen.switch(start)?;
    let color = std::env::var_os("NO_COLOR").is_none_or(|s| s.is_empty());
    terminal::enable_raw_mode()?;
    let _restore = Terminal;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        cursor::Hide,
        Clear(ClearType::All)
    )?;
    let mut dirty = true;
    loop {
        match rx.try_recv() {
            Ok(snapshot) => {
                screen.model.update(snapshot);
                screen.updated = Some(Instant::now());
                screen.stale = false;
                dirty = true;
            }
            Err(TryRecvError::Disconnected) => {
                return Err(io::Error::other("sensor collector stopped"));
            }
            _ => {}
        }
        if let Some(receiver) = &screen.pending {
            match receiver.try_recv() {
                Ok(inv) => {
                    screen.inventory = Some(inv);
                    screen.pending = None;
                    dirty = true;
                }
                Err(TryRecvError::Disconnected) => {
                    return Err(io::Error::other("memory collector stopped"));
                }
                _ => {}
            }
        }
        if !screen.stale && screen.updated.is_some_and(|t| t.elapsed().as_secs() >= 5) {
            screen.stale = true;
            dirty = true;
        }
        if screen
            .notice
            .is_some_and(|(t, _)| t.elapsed().as_secs() >= 2)
        {
            screen.notice = None;
            dirty = true;
        }
        if dirty {
            let (w, h) = terminal::size()?;
            let width = usize::from(w.saturating_sub(1));
            paint(&screen.frame(width, usize::from(h)), width, color)?;
            dirty = false;
        }
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Resize(..) => dirty = true,
                Event::Key(k) if k.kind != KeyEventKind::Release => {
                    if !screen.key(k)? {
                        break;
                    }
                    dirty = true;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensors::{Group, Kind, Sensor, Snapshot};
    use unicode_width::UnicodeWidthStr;
    fn key(s: &mut Screen, k: KeyCode) {
        assert!(s.key(KeyEvent::new(k, KeyModifiers::NONE)).unwrap());
    }

    #[test]
    fn hardware_has_an_independent_scrollable_view() {
        let mut s = Screen::default();
        key(&mut s, KeyCode::Char('5'));
        key(&mut s, KeyCode::Char('h'));
        let frame = s.frame(39, 9);
        assert!(frame.iter().any(|l| l.text.contains("Hardware")));
        key(&mut s, KeyCode::Char('h'));
        assert_eq!(s.model.view.title(), "CPU");
    }
    #[test]
    fn resize_scroll_fold_and_reset_keep_focus_visible() {
        let mut s = Screen::default();
        let mut g = Group::new("a", "cpu", "CPU", "CPUFreq");
        for n in 0..35 {
            g.sensors.push(Sensor::new(
                n.to_string(),
                "Core frequency",
                Kind::CpuClock,
                Ok(3550.),
                "reading",
                "clk",
            ));
        }
        s.model.update(Snapshot {
            groups: vec![g],
            ..Snapshot::default()
        });
        for (width, height) in [(79, 24), (119, 40), (39, 9)] {
            key(&mut s, KeyCode::Home);
            s.frame(width, height);
            key(&mut s, KeyCode::End);
            let frame = s.frame(width, height);
            assert_eq!(frame.len(), height);
            assert!(
                frame
                    .iter()
                    .any(|l| l.text.starts_with('>') && l.text.contains("3550 MHz"))
            );
            assert!(frame.iter().any(|l| l.text.contains("Current")));
            assert!(frame[height - 1].text.width() <= width);
            key(&mut s, KeyCode::Enter);
            s.frame(width, height);
            assert_eq!(s.cursor, 0);
            assert_eq!(s.lines.len(), 1);
            key(&mut s, KeyCode::Enter);
            key(&mut s, KeyCode::Char('r'));
            assert!(s.notice.is_some());
        }
        key(&mut s, KeyCode::Char('s'));
        assert!(s.compact);
        assert!(s.frame(30, 6)[0].text.starts_with("Resize"));
    }
    #[test]
    fn inventory_is_not_labeled_as_live_measurements() {
        let mut s = Screen {
            inventory: Some(Inventory::default()),
            updated: Some(Instant::now()),
            ..Screen::default()
        };
        key(&mut s, KeyCode::Char('4'));
        let frame = s.frame(79, 24);
        assert!(
            frame
                .iter()
                .any(|l| l.text.contains("Firmware module details unavailable"))
        );
        assert!(frame.iter().all(|l| !l.text.contains("LIVE")));
        assert!(
            frame
                .iter()
                .any(|l| l.text.contains("Active timings unavailable"))
        );
        assert!(frame.iter().all(|l| !l.text.contains("not live timings")));
        key(&mut s, KeyCode::Tab);
        assert!(s.frame(79, 24)[1].text.contains("[5 CPU]"));
    }

    fn device(id: &str, kind: &'static str, rows: &[(&str, Kind)]) -> Group {
        let mut group = Group::new(id, kind, id, "test device");
        for &(label, metric) in rows {
            group.sensors.push(Sensor::new(
                label,
                label,
                metric,
                Ok(38.),
                "reading",
                "test",
            ));
        }
        group
    }

    #[test]
    fn header_counts_only_sensors_in_the_selected_view_even_when_folded() {
        use KeyCode::*;
        use Kind::*;
        let mut s = Screen::default();
        s.model.update(Snapshot {
            groups: vec![
                device("cpu", "cpu", &[("Core", Temperature), ("Power", Power)]),
                device("gpu", "gpu", &[("PPT", Power), ("Fan", Fan)]),
                device("board", "board", &[("Case", Fan)]),
            ],
            ..Snapshot::default()
        });
        for (tab, counts) in [
            ('1', "2 sensors  ·  2 groups"),
            ('2', "1 sensor  ·  1 group"),
            ('3', "5 sensors  ·  3 groups"),
            ('5', "2 sensors  ·  1 group"),
            ('6', "2 sensors  ·  1 group"),
        ] {
            key(&mut s, Char(tab));
            let frame = s.frame(79, 20);
            assert!(frame[0].text.ends_with(counts), "{}", frame[0].text);
            key(&mut s, Enter);
            assert!(s.frame(79, 20)[0].text.ends_with(counts));
        }
        key(&mut s, Char('2'));
        assert!(s.frame(39, 9)[0].text.ends_with("1 sensor"));
    }

    #[test]
    fn device_views_include_whole_groups_and_pair_cpu_cores() {
        use KeyCode::*;
        use Kind::*;
        let mut s = Screen {
            inventory: Some(Inventory::default()),
            updated: Some(Instant::now()),
            ..Screen::default()
        };
        let mut cpu = device(
            "package",
            "cpu",
            &[
                ("Core 1", Temperature),
                ("Core clock", CpuClock),
                ("Ring", CpuClock),
            ],
        );
        cpu.sensors[1].core_temp_id = Some("Core 1".into());
        s.model.update(Snapshot {
            groups: vec![
                cpu,
                device("rapl", "cpu_power", &[("Package power", Power)]),
                device(
                    "gpu0",
                    "gpu",
                    &[
                        ("GPU memory", Temperature),
                        ("Fan", Fan),
                        ("Graphics clock", Clock),
                    ],
                ),
                device("gpu1", "gpu", &[("PPT", Power), ("Limit", Limit)]),
                device(
                    "memory:dram",
                    "memory",
                    &[("VDD", Voltage), ("DIMM", Temperature)],
                ),
                device("board", "board", &[("Chassis fan", Fan)]),
            ],
            ..Snapshot::default()
        });
        key(&mut s, Char('5'));
        let frame = s.frame(79, 20);
        assert!(frame[1].text.contains("[5 CPU]"));
        assert_eq!(s.lines.len(), 5);
        assert!(s.lines[1].text.contains("Core 1 · 38 MHz") && s.lines[1].text.contains("38.0 °C"));
        assert!(s.lines[2].text.contains("Ring"));
        assert!(s.lines[4].text.contains("Package power"));
        key(&mut s, Right);
        let frame = s.frame(79, 20);
        assert!(frame[1].text.contains("[6 Graphics]"));
        assert_eq!(s.lines.len(), 7);
        assert!(
            s.lines
                .iter()
                .all(|l| matches!(l.group.as_deref(), Some("gpu0" | "gpu1")))
        );
        key(&mut s, Tab);
        assert!(s.model.view == View::Electrical);
        key(&mut s, BackTab);
        assert!(s.frame(39, 9)[1].text.contains("[6 GPU]"));
        key(&mut s, Left);
        assert!(s.frame(39, 9)[1].text.contains("[5 CPU]"));
        key(&mut s, Char('3'));
        s.frame(39, 9);
        assert!(s.lines.iter().any(|l| l.text.contains("Chassis fan")));
        key(&mut s, Char('6'));
        assert!(s.frame(79, 12)[1].text.contains("[6 Graphics]"));
        key(&mut s, Char('?'));
        let help = s.frame(39, 9);
        assert!(help.len() <= 9 && help.iter().all(|l| l.text.width() <= 39));
        assert!(
            help.iter()
                .any(|l| l.text.contains("4 Memory") && l.text.contains("6 Graphics"))
        );
    }

    #[test]
    fn memory_scrolls_from_live_dram_through_controller_firmware_and_spd_at_minimum_size() {
        use KeyCode::*;
        let mut s = Screen {
            inventory: Some(Inventory::default()),
            updated: Some(Instant::now()),
            ..Screen::default()
        };
        s.model.update(Snapshot {
            groups: vec![
                device(
                    "memory:dram",
                    "memory",
                    &[("VDD", Kind::Voltage), ("DIMM", Kind::Temperature)],
                ),
                device("gpu", "gpu", &[("GPU memory", Kind::Temperature)]),
            ],
            ..Snapshot::default()
        });
        key(&mut s, Char('4'));
        let frame = s.frame(39, 9);
        assert!(frame[1].text.contains("[4 Memory]"));
        assert!(frame.iter().any(|l| l.text.contains("Current")));
        assert!(
            frame
                .iter()
                .any(|l| l.text.contains("VDD") && l.text.contains("38.000 V"))
        );
        assert!(
            frame
                .iter()
                .any(|l| l.text.contains("DIMM") && l.text.contains("38.0 °C"))
        );
        assert!(s.lines.iter().all(|l| !l.text.contains("GPU memory")));
        key(&mut s, PageDown);
        let frame = s.frame(39, 9);
        assert!(
            frame
                .iter()
                .any(|l| l.text.starts_with('>') && l.text.contains("Active timings unavailable"))
        );
        key(&mut s, End);
        let frame = s.frame(39, 9);
        assert_eq!(s.cursor + 1, s.lines.len());
        assert_eq!(s.top + s.page, s.lines.len());
        assert!(frame.iter().any(|l| l.text.contains("Stored SPD")));
        assert!(frame.iter().any(|l| l.text.contains("Firmware module")));
        assert!(frame.iter().all(|l| !l.text.contains("Current")));
        key(&mut s, PageUp);
        key(&mut s, Home);
        assert!(s.frame(39, 9).iter().any(|l| l.text.contains("VDD")));
        key(&mut s, Enter);
        s.frame(39, 9);
        assert!(!s.lines.iter().any(|l| l.text.contains("VDD")));
        assert!(
            s.lines
                .iter()
                .any(|l| l.text.contains("Active timings unavailable"))
        );
    }
    #[test]
    fn hardware_renders_filtered_sections_even_without_sensors() {
        let mut s = Screen::default();
        s.model.update(Snapshot {
            hardware: vec![
                crate::sensors::Section {
                    kind: "board",
                    title: "Board and firmware".into(),
                    fields: vec![["BIOS".into(), "Sample firmware".into()]],
                },
                crate::sensors::Section {
                    kind: "display",
                    title: "Display DP-1".into(),
                    fields: vec![["Modes".into(), "1920x1080".into()]],
                },
            ],
            ..Default::default()
        });
        key(&mut s, KeyCode::Char('6'));
        let frame = s.frame(79, 24);
        assert!(frame.iter().any(|l| l.text.contains("1920x1080")));
        assert!(
            !frame
                .iter()
                .any(|l| l.text.contains("firmware") || l.text.contains("Processor"))
        );
        key(&mut s, KeyCode::Char('h'));
        let frame = s.frame(39, 9);
        assert!(frame.iter().any(|l| l.text.contains("Sample firmware")));
        key(&mut s, KeyCode::End);
        assert!(
            s.frame(39, 9)
                .iter()
                .any(|l| l.text.starts_with('>') && l.text.contains("1920x1080"))
        );
    }
}
