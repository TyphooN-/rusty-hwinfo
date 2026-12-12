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
        self.model.view = v;
        self.cursor = 0;
        self.top = 0;
        self.notice = None;
        if v == View::Modules && self.inventory.is_none() {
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
        let modules = self.model.view == View::Modules;
        match key.code {
            Esc => return Ok(false),
            Char('?') => self.help = true,
            Char(n @ '1'..='4') => self.switch(TABS[n as usize - '1' as usize])?,
            Tab | Right | BackTab | Left => {
                let index = TABS
                    .iter()
                    .position(|v| *v == self.model.view)
                    .unwrap_or_default();
                let step = if matches!(key.code, BackTab | Left) {
                    3
                } else {
                    1
                };
                self.switch(TABS[(index + step) % 4])?;
            }
            Char('s' | 'S') => self.compact = !self.compact,
            Char('r' | 'R') if modules => self.load()?,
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
            Enter if !modules => {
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
            Char('g' | 'G') if !modules => {
                if self.model.collapsed.is_empty() {
                    self.model
                        .collapsed
                        .extend(self.model.snapshot.groups.iter().map(|g| g.id.clone()));
                } else {
                    self.model.collapsed.clear()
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
                " 1–4  Select view    Tab/←/→  Cycle",
                " ↑↓ or k/j   Move    PgUp/PgDn   Page",
                " Home/End    Jump to first/last row",
                " Enter  Fold device   G  Fold/open all",
                " R  Reset stats / refresh Modules",
                " S  Compact mode   ~  Estimate",
                " Q  Quit     Any other key  Back",
            ]
            .iter()
            .enumerate()
            .map(|(i, msg)| Line::new(*msg, if i == 0 { Current } else { Body }))
            .collect();
        }
        let modules = self.model.view == View::Modules;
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
            let total: usize = self
                .model
                .snapshot
                .groups
                .iter()
                .map(|g| g.sensors.len())
                .sum();
            let short = w < 56;
            let heading = if modules {
                " Rusty HWInfo    MEMORY INVENTORY".to_owned()
            } else if self.model.snapshot.truncated {
                format!(" Rusty HWInfo    {status} · truncated")
            } else if short {
                format!(" Rusty HWInfo    {status} · {total} sensors")
            } else {
                format!(
                    " Rusty HWInfo    {status}  ·  {total} sensors  ·  {} groups",
                    self.model.snapshot.groups.len()
                )
            };
            let caution = !modules && (self.stale || self.model.snapshot.truncated);
            frame.push(Line::new(heading, if caution { Warning } else { Current }));
        }
        frame.push(display::tabs(self.model.view, w));
        self.lines = if modules {
            frame.push(Line::new(
                if w < 48 {
                    " Stored profiles · not live timings"
                } else {
                    " Firmware & stored profiles · not live timings"
                },
                Muted,
            ));
            self.inventory
                .as_ref()
                .map(|inv| display::modules(inv, w))
                .unwrap_or_else(|| vec![Line::new("  Reading firmware and SPD…", Muted)])
        } else {
            frame.push(table.header());
            table.rows(&self.model)
        };
        if self.lines.is_empty() {
            self.lines.push(Line::new(
                if self.updated.is_none() {
                    "  Reading sensors…"
                } else {
                    "  No sensors available in this view."
                },
                Warning,
            ));
        }
        let count = self.lines.len();
        self.cursor = self.cursor.min(count - 1);
        self.page = h - frame.len() - 2;
        self.top = self
            .top
            .min(self.cursor)
            .min(count.saturating_sub(self.page))
            .max((self.cursor + 1).saturating_sub(self.page));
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
        let (note, tone) = if self.stale && !modules {
            ("STALE · waiting for sensor update", Warning)
        } else if let Some((_, message)) = self.notice {
            (message, Current)
        } else if detail.is_empty() && modules {
            ("SPD addresses are not slot numbers.", Muted)
        } else {
            (detail.as_str(), Muted)
        };
        frame.push(Line::new(format!(" {note}"), tone));
        let action = if modules { "R Refresh" } else { "R Reset" };
        let keys = if w >= 72 {
            format!(
                "↑↓ Move  {}  {action}  S {}  ? Help  Q Quit",
                if modules { "PgDn Page" } else { "Enter Fold" },
                if self.compact { "Expand" } else { "Compact" }
            )
        } else {
            format!("{action}  ? Help  Q Quit")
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
            truncated: false,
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
        key(&mut s, KeyCode::Tab);
        assert!(s.model.view == View::Electrical);
    }
}
