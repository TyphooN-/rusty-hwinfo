//! Read-only collectors. All sysfs discovery is relative to one root, including in tests.
use serde::Serialize;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

// Compile only literal patterns, once per call site.
macro_rules! re {
    ($pattern:literal) => {{
        static PATTERN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new($pattern).expect("static sensor expression")
        });
        &*PATTERN
    }};
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Power,
    Voltage,
    Current,
    Vid,
    Limit,
    Temperature,
    CpuClock,
    Fan,
    Clock,
    Percent,
    Availability,
    Mib,
    MibPerSec,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sensor {
    pub id: String,
    pub label: String,
    pub kind: Kind,
    pub value: Option<f64>,
    pub method: &'static str,
    pub source: String,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_mv: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_temp_id: Option<String>,
    pub shared_policy: bool,
}

type Reading = Result<f64, &'static str>;
impl Sensor {
    pub(crate) fn is_psu_efficiency(&self) -> bool {
        self.kind == Kind::Percent && self.method == "bmc" && self.id.starts_with("efficiency.")
    }

    pub fn new(
        id: impl Into<String>,
        label: &str,
        kind: Kind,
        reading: Reading,
        method: &'static str,
        source: &str,
    ) -> Self {
        let (value, status) = match reading {
            Ok(v) if v.abs() <= 1e9 => (Some(v), ""),
            Err(reason) => (None, reason),
            _ => (None, "unavailable"),
        };
        Self {
            id: id.into(),
            label: clean(label),
            kind,
            value,
            method,
            source: clean(source),
            status,
            raw_mv: None,
            scale: None,
            sample_ms: None,
            core_temp_id: None,
            shared_policy: false,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Group {
    pub id: String,
    pub kind: &'static str,
    pub label: String,
    pub detail: String,
    pub sensors: Vec<Sensor>,
}
impl Group {
    pub fn new(id: impl Into<String>, kind: &'static str, label: &str, detail: &str) -> Self {
        Self {
            id: id.into(),
            kind,
            label: clean(label),
            detail: clean(detail),
            sensors: vec![],
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Snapshot {
    pub groups: Vec<Group>,
    #[serde(rename = "cpuPackages", skip_serializing_if = "Vec::is_empty")]
    pub cpu_packages: Vec<cpu::inventory::Package>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hardware: Vec<Section>,
    pub truncated: bool,
}

pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !matches!(*c, '\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
        .take(240).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect()
}

fn bytes(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut buf = vec![];
    File::open(path)?.take(limit + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(buf)
}
fn text(path: impl AsRef<Path>) -> String {
    bytes(path.as_ref(), 4096)
        .map(|data| String::from_utf8_lossy(&data).trim().to_owned())
        .unwrap_or_default()
}
fn number(path: impl AsRef<Path>) -> Result<i64, &'static str> {
    let data = bytes(path.as_ref(), 64).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            "denied"
        } else {
            "unavailable"
        }
    })?;
    String::from_utf8_lossy(&data)
        .trim()
        .parse()
        .map_err(|_| "unavailable")
}
fn entries(dir: impl AsRef<Path>) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .take(2048)
        .flatten()
        .map(|e| e.path())
        .collect();
    paths.sort();
    paths
}
fn name(p: &Path) -> &str {
    p.file_name().and_then(|s| s.to_str()).unwrap_or("")
}
fn resolve(path: &Path, root: &Path) -> Option<PathBuf> {
    path.canonicalize()
        .ok()
        .filter(|p| p.starts_with(root) && p != root)
}
fn natural(s: &str) -> String {
    re!(r"[0-9]+")
        .replace_all(s, |m: &regex::Captures<'_>| format!("{:0>10}", &m[0]))
        .into_owned()
}

mod bmc;
mod clocks;
mod cpu;
mod gpu;
mod hwmon;
mod inventory;
pub use inventory::Section;
pub mod memory;
mod platform;
mod power;
mod query;
mod service;
mod supply;
mod usage;

const MAX_GROUPS: usize = 80;
const MAX_SENSORS: usize = 512;
pub struct Collector {
    cpu: String,
    cpu_packages: Vec<cpu::inventory::Package>,
    hardware: Option<(Vec<Section>, bool)>,
    platform: Option<platform::Platform>,
    nvidia_query: Option<fn() -> Option<String>>,
    nvidia_power_query: Option<fn() -> Option<String>>,
    next_power_probe: std::time::Instant,
    clocks: clocks::Platform,
    amd: std::collections::HashMap<String, String>,
    root: PathBuf,
    usage: usage::State,
    energy: std::collections::HashMap<PathBuf, power::Counter>,
    hwmon_energy: std::collections::HashMap<PathBuf, power::Counter>,
}
impl Collector {
    pub fn system() -> Self {
        Self::at(Path::new("/"))
    }
    fn at(system: &Path) -> Self {
        let (cpu, clocks) = clocks::Platform::detect(system);
        let smi = system == Path::new("/") && Path::new("/usr/bin/nvidia-smi").is_file();
        Self {
            root: system.join("sys"),
            usage: Default::default(),
            nvidia_query: if smi {
                Some(|| query::Query::Nvidia.output())
            } else {
                None
            },
            nvidia_power_query: if smi {
                Some(|| query::Query::NvidiaPower.output())
            } else {
                None
            },
            next_power_probe: std::time::Instant::now(),
            cpu: cpu::identity(system, cpu),
            cpu_packages: cpu::inventory::packages(system),
            hardware: None,
            platform: platform::Platform::detect(system),
            clocks,
            amd: if system == Path::new("/") {
                hwmon::amd_names()
            } else {
                Default::default()
            },
            energy: Default::default(),
            hwmon_energy: Default::default(),
        }
    }
    pub fn snapshot(&mut self) -> Snapshot {
        let (mut groups, paths) = supply::collect(&self.root);
        groups.extend(hwmon::collect(self, &paths));
        if let Some(platform) = &self.platform {
            platform.annotate(&mut groups);
        }
        groups.extend(power::collect(&self.root, &mut self.energy));
        let products = gpu::collect(self, &mut groups);
        power::add_totals(&mut groups);
        cpu::combine(self, &mut groups);
        // Leave package titles intact until all topology joins have finished.
        if !self.cpu.is_empty() {
            for g in &mut groups {
                if g.kind == "cpu_power" && re!(r"^CPU package [0-9]+$").is_match(&g.label) {
                    g.label = clean(&format!("{} · {}", g.label, self.cpu));
                }
            }
        }
        if !self.cpu.is_empty()
            && !groups
                .iter()
                .any(|g| matches!(g.kind, "cpu" | "cpu_power") && !g.sensors.is_empty())
        {
            let mut cpu = Group::new("cpu:identity", "cpu", &self.cpu, "CPU");
            cpu.sensors.push(Sensor::new(
                "cpu/telemetry",
                "CPU telemetry",
                Kind::Availability,
                Err("unavailable"),
                "reading",
                "hwmon / thermal / CPUFreq",
            ));
            groups.push(cpu);
        }
        // Keep remote labels and watts out of local topology and power totals.
        groups.extend(bmc::collect(&self.root));
        let order = [
            "system",
            "cpu_power",
            "cpu",
            "memory",
            "gpu_summary",
            "gpu",
            "board",
            "supply",
            "storage",
            "other",
            "bmc",
        ];
        let usage_clipped = self.usage.collect(&self.root, &mut groups);
        groups.sort_by_key(|g| (order.iter().position(|k| *k == g.kind), g.id.clone()));
        // Reuse the first PCI-matched vendor sample. Do not run a second GPU query.
        let (hardware, hardware_truncated) = self.hardware.get_or_insert_with(|| {
            inventory::collect(self.root.parent().unwrap_or(&self.root), &products)
        });
        let mut truncated = usage_clipped || *hardware_truncated || groups.len() > MAX_GROUPS;
        groups.truncate(MAX_GROUPS);
        let mut room = MAX_SENSORS;
        for g in &mut groups {
            g.sensors.sort_by_cached_key(|s| {
                (
                    s.kind,
                    matches!(s.method, "raw" | "estimated"),
                    natural(&s.id),
                )
            });
            truncated |= g.sensors.len() > room;
            g.sensors.truncate(room);
            room -= g.sensors.len();
        }
        groups.retain(|g| !g.sensors.is_empty());
        Snapshot {
            groups,
            truncated,
            cpu_packages: self.cpu_packages.clone(),
            hardware: hardware.clone(),
        }
    }
}

#[cfg(test)]
mod tests;
