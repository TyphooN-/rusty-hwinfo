//! Two input paths for each fixed layout. Never splice different samples.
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
// Intel 326509 §4.4.11 / 329188 §2.6. Device 30 has independent
// confirmation only through TCSRFTP (CoreFreq SNB_IMC_TC_* EP).
const DDR3_OFFSETS: [u64; 11] = [
    0x200, 0x204, 0x208, 0x20c, 0x210, 0x214, 0x218, 0x220, 0x23c, 0x240, 0x244,
];
const DDR3_HA1_COUNT: usize = 7;

struct Layout {
    timing: &'static [&'static str],
    module: &'static [&'static str],
    ddr3: bool,
}
const LAYOUTS: [Layout; 3] = [
    Layout {
        // 326509 Table 4-14 maps v1 channels 0..3 to functions 4,5,0,1.
        timing: &["3cb4", "3cb5", "3cb0", "3cb1"],
        module: &["3caa", "3cab", "3cac", "3cad"],
        ddr3: true,
    },
    Layout {
        timing: &[
            "0eb0", "0eb1", "0eb4", "0eb5", "0ef0", "0ef1", "0ef4", "0ef5",
        ],
        module: &[
            "0eaa", "0eab", "0eac", "0ead", "0e6a", "0e6b", "0e6c", "0e6d",
        ],
        ddr3: true,
    },
    Layout {
        timing: &TIMING,
        module: &MODULE,
        ddr3: false,
    },
];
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
    channels: Vec<Row<Vec<u32>>>,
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

fn ddr3_count(controller: usize) -> usize {
    if controller == 1 {
        DDR3_HA1_COUNT
    } else {
        DDR3_OFFSETS.len()
    }
}

fn ddr3_registers(layout: &Layout, controller: usize, words: Vec<u32>) -> Option<Registers> {
    // Keep old three-word snapshots. Only TCMRS bits 3:0 are defined;
    // a DDR4 eleven-word record ends in a completely different register.
    if (words.len() != 3 && words.len() != ddr3_count(controller))
        || words.get(10).is_some_and(|&mrs| mrs > 15)
    {
        return None;
    }
    Some(Registers::Ddr3 {
        words,
        ivy: layout.timing.contains(&"0eb0"),
    })
}

fn snapshot(system: &Path, layout: &Layout, devices: &[Device]) -> Option<Sample> {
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
    let present = |bus, id: &str| devices.iter().any(|d| d.bus == bus && d.id == id);
    if (layout.ddr3 && !record.scrambling.is_empty())
        || record.channels.is_empty()
        || record.channels.iter().any(|r| !present(r.bus, &r.device))
        || record.modules.iter().any(|r| !present(r.bus, &r.device))
    {
        return None;
    }
    let mut channels = BTreeMap::new();
    for (key, words) in indexed(record.channels, layout.timing)? {
        let regs = if layout.ddr3 {
            ddr3_registers(layout, key.1, words)?
        } else {
            Registers::Ddr4(words.try_into().ok()?)
        };
        channels.insert(key, regs);
    }
    Some(Sample {
        ddr3: layout.ddr3,
        channels,
        modules: indexed(record.modules, layout.module)?,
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
        if !LAYOUTS
            .iter()
            .any(|l| l.timing.contains(&id) || l.module.contains(&id))
            && !SCRAMBLING.contains(&id)
        {
            return None;
        }
        Some(Self {
            bus,
            id: id.to_owned(),
            path,
        })
    }

    fn config(&self) -> Option<File> {
        let file = open_config(&self.path)?;
        // Check the matched vendor and device again on the very same descriptor
        // before touching extended config space, including after a hotplug.
        let id = u32::from_str_radix(&self.id, 16).ok()?;
        if word(&file, 0)? != (id << 16 | 0x8086) {
            return None;
        }
        Some(file)
    }
}

pub(super) fn open_config(path: &Path) -> Option<File> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = File::from(open(path.join("config"), flags, Mode::empty()).ok()?);
    file.metadata().ok()?.is_file().then_some(file)
}

pub(super) fn word(file: &File, offset: u64) -> Option<u32> {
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

fn direct(devices: &[Device], layout: &Layout) -> Option<Sample> {
    let mut channels = BTreeMap::new();
    let mut modules = BTreeMap::new();
    let mut flags = Vec::new();
    for dev in devices {
        if let Some(key) = place(dev.bus, &dev.id, layout.timing) {
            let value = if layout.ddr3 {
                let file = dev.config()?;
                let regs = DDR3_OFFSETS[..ddr3_count(key.1)]
                    .iter()
                    .map(|&offset| word(&file, offset))
                    .collect::<Option<Vec<_>>>()?;
                ddr3_registers(layout, key.1, regs)?
            } else {
                Registers::Ddr4(words(dev, OFFSETS)?)
            };
            if channels.insert(key, value).is_some() {
                return None;
            }
        } else if let Some(key) = place(dev.bus, &dev.id, layout.module) {
            let slots = words(dev, [0x80, 0x84, 0x88])?;
            if modules.insert(key, slots).is_some() {
                return None;
            }
        } else if !layout.ddr3 && SCRAMBLING.contains(&dev.id.as_str()) {
            // Only the state bits. No adjacent registers, block reads or dumps.
            let [state] = words(dev, [0x1e0])?;
            flags.push((state & 7) as u8);
        }
    }
    Some(Sample {
        ddr3: layout.ddr3,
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
    let layout = LAYOUTS
        .iter()
        .find(|l| devices.iter().any(|d| l.timing.contains(&d.id.as_str())))
        .ok_or("unsupported")?;
    if devices.len() <= MAX_ROWS
        && let Some(sample) = direct(&devices, layout)
    {
        return Ok(sample);
    }
    snapshot(system, layout, &devices).ok_or("sampler_unavailable")
}
