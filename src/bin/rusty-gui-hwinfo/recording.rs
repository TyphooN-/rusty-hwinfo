//! Only the sampler thread writes. A poll is one timestamped block of rows;
//! repeated service publications keep their sample_ms instead of gaining a new one.
use super::*;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(super) fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
fn cell(text: &str) -> String {
    // Hardware names are untrusted text, even in a quoted spreadsheet cell.
    let prefix = if text.trim_start().starts_with(['=', '+', '-', '@'])
        || text.starts_with(['\t', '\r', '\n'])
    {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", text.replace('"', "\"\""))
}
pub(super) struct Log(BufWriter<File>);
impl Log {
    pub(super) fn start() -> io::Result<(PathBuf, Self)> {
        let dir = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join(".local/state"))
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Set XDG_STATE_HOME or HOME"))?
            .join("rusty-hwinfo");
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("sensors-{}-{}.csv", now_ms(), std::process::id()));
        let log = Self::new(&path)?;
        Ok((path, log))
    }
    pub(super) fn new(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        let mut out = BufWriter::new(file);
        writeln!(
            out,
            "unix_ms,sample_ms,group_id,group,sensor_id,sensor,kind,value,status,method,source,truncated"
        )?;
        out.flush()?;
        Ok(Self(out))
    }
    pub(super) fn write(&mut self, snapshot: &Snapshot, ms: u128) -> io::Result<()> {
        for g in &snapshot.groups {
            for s in &g.sensors {
                // Kind uses the same stable, snake-case unit key as --json.
                writeln!(
                    self.0,
                    "{ms},{},{},{},{},{},{},{},{},{},{},{}",
                    s.sample_ms.map(|v| v.to_string()).unwrap_or_default(),
                    cell(&g.id),
                    cell(&g.label),
                    cell(&s.id),
                    cell(&s.label),
                    serde_json::to_string(&s.kind)?,
                    s.value.map(|v| v.to_string()).unwrap_or_default(),
                    cell(s.status),
                    cell(s.method),
                    cell(&s.source),
                    snapshot.truncated
                )?;
            }
        }
        self.0.flush()
    }
}
