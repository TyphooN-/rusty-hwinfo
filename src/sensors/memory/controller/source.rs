//! Two input paths for the same fixed layout. Never splice different samples.
use super::*;
use rustix::fs::{Mode, open};
use serde::Deserialize;
use std::os::unix::fs::FileExt;

// Corresponding PCI functions, in controller-major channel order.
const TIMING: [&str; 8] = [
    "6fb0", "6fb1", "6fb4", "6fb5", "6fd0", "6fd1", "6fd4", "6fd5",
];
const MODULE: [&str; 8] = [
    "6faa", "6fab", "6fac", "6fad", "6f6a", "6f6b", "6f6c", "6f6d",
];
const SCRAMBLING: [&str; 4] = ["6fb2", "6fb3", "6fd2", "6fd3"];
const MAX_ROWS: usize = 64;

fn place(bus: u8, id: &str, devices: &[&str]) -> Option<Place> {
    let n = devices.iter().position(|&device| device == id)?;
    Some((bus, n / 4, n % 4))
}

fn scrambling(flags: &[u8]) -> Option<bool> {
    let &first = flags.first()?;
    (matches!(first, 0 | 7) && flags.iter().all(|&n| n == first)).then_some(first == 7)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    sampled_ms: u64,
    channels: Vec<Row<Words>>,
    modules: Vec<Row<[u32; 3]>>,
    scrambling: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row<T> {
    bus: u8,
    device: String,
    registers: T,
}

fn indexed<T>(rows: Vec<Row<T>>, devices: &[&str]) -> Option<BTreeMap<Place, T>> {
    if rows.len() > MAX_ROWS {
        return None;
    }
    let mut map = BTreeMap::new();
    for row in rows {
        let key = place(row.bus, &row.device, devices)?;
        if map.insert(key, row.registers).is_some() {
            return None;
        }
    }
    Some(map)
}

fn snapshot(system: &Path) -> Option<Sample> {
    let data = service::read(system, "memory.json")?;
    let record: Record = service::parse(&data, &["channels", "modules"])?;
    if !service::fresh(
        record.version,
        record.sampled_ms,
        service::now_ms(),
        150_000,
    ) || record.scrambling.len() > MAX_ROWS
        || record.scrambling.iter().any(|&n| n > 7)
    {
        return None;
    }
    Some(Sample {
        channels: indexed(record.channels, &TIMING)?,
        modules: indexed(record.modules, &MODULE)?,
        scrambling: scrambling(&record.scrambling),
    })
}

struct Device {
    bus: u8,
    id: String,
    path: PathBuf,
}

impl Device {
    fn identify(alias: &Path, root: &Path) -> Option<Self> {
        let addr = re!(r"^[0-9a-f]{4}:([0-9a-f]{2}):[01][0-9a-f]\.[0-7]$").captures(name(alias))?;
        let bus = u8::from_str_radix(&addr[1], 16).ok()?;
        let path = resolve(alias, root)?;
        if name(&path) != name(alias) || text(path.join("vendor")) != "0x8086" {
            return None;
        }
        let device = text(path.join("device"));
        let id = device.strip_prefix("0x").unwrap_or(&device);
        if !TIMING.contains(&id) && !MODULE.contains(&id) && !SCRAMBLING.contains(&id) {
            return None;
        }
        Some(Self {
            bus,
            id: id.to_owned(),
            path,
        })
    }

    fn config(&self) -> Option<File> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let file = File::from(open(self.path.join("config"), flags, Mode::empty()).ok()?);
        // Check the matched vendor and device again on the very same descriptor
        // before touching extended config space, including after a hotplug.
        let id = u32::from_str_radix(&self.id, 16).ok()?;
        if !file.metadata().ok()?.is_file() || word(&file, 0)? != (id << 16 | 0x8086) {
            return None;
        }
        Some(file)
    }
}

fn word(file: &File, offset: u64) -> Option<u32> {
    let mut bytes = [0; 4];
    (file.read_at(&mut bytes, offset).ok()? == bytes.len()).then(|| u32::from_le_bytes(bytes))
}

fn words<const N: usize>(device: &Device, offsets: [u64; N]) -> Option<[u32; N]> {
    let file = device.config()?;
    let mut out = [0; N];
    for (slot, offset) in out.iter_mut().zip(offsets) {
        *slot = word(&file, offset)?;
    }
    Some(out)
}

fn direct(devices: &[Device]) -> Option<Sample> {
    let mut channels = BTreeMap::new();
    let mut modules = BTreeMap::new();
    let mut flags = Vec::new();
    for dev in devices {
        if let Some(key) = place(dev.bus, &dev.id, &TIMING) {
            if channels.insert(key, words(dev, OFFSETS)?).is_some() {
                return None;
            }
        } else if let Some(key) = place(dev.bus, &dev.id, &MODULE) {
            let slots = words(dev, [0x80, 0x84, 0x88])?;
            if modules.insert(key, slots).is_some() {
                return None;
            }
        } else if SCRAMBLING.contains(&dev.id.as_str()) {
            // Only the state bits. No adjacent registers, block reads or dumps.
            let [state] = words(dev, [0x1e0])?;
            flags.push((state & 7) as u8);
        }
    }
    Some(Sample {
        channels,
        modules,
        scrambling: scrambling(&flags),
    })
}

pub(super) fn read(system: &Path) -> Result<Sample, &'static str> {
    let root = system.join("sys");
    let devices: Vec<_> = entries(root.join("bus/pci/devices"))
        .iter()
        .filter_map(|alias| Device::identify(alias, &root))
        .collect();
    if !devices.iter().any(|d| TIMING.contains(&d.id.as_str())) {
        return Err("unsupported");
    }
    if devices.len() <= MAX_ROWS
        && let Some(sample) = direct(&devices)
    {
        return Ok(sample);
    }
    snapshot(system).ok_or("sampler_unavailable")
}
