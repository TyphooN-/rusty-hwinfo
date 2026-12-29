//! DDR1 settings shared by an entire controller, not individual DIMM channels.
use super::*;
use serde::Deserialize;
use source::{open_config, word};

type Modes = BTreeMap<&'static str, String>;
type Nodes = BTreeMap<u8, [u32; 4]>;

// AMD 26094 rev 3.30 §§3.5.9–11, F2x88/8c/90/94. Tref encodes a
// nominal refresh interval and clock pair, not a measured cycle count.
fn k8([low, high, cfg, clk]: [u32; 4]) -> Option<(Timings, Modes)> {
    // DramEn, no init/self-refresh/disabled receivers, ratio valid, clock driven.
    if cfg & 0x0100_3500 != 0x400
        || clk & (1 << 25) == 0
        || clk & 0x3c00_0000 == 0
        || clk & 0x4180_10f0 != 0
        || low & 0xe808_8008 != 0
        || high & 0xff8f_e08e != 0
    {
        return None;
    }
    let cl = match low & 7 {
        1 => 4,
        2 => 6,
        5 => 5,
        _ => return None,
    };
    let rc = 7 + (low >> 4 & 15);
    let rcd = low >> 12 & 7;
    let rrd = low >> 16 & 7;
    let ras = low >> 20 & 15;
    let rp = low >> 24 & 7;
    let rwt = 1 + (high >> 4 & 7);
    let cwl = 1 + (high >> 20 & 7);
    if rc > 13
        || !(2..=6).contains(&rcd)
        || !(2..=4).contains(&rrd)
        || ras < 5
        || !(2..=6).contains(&rp)
        || rwt > 6
        || cwl > 2
    {
        return None;
    }
    let memclk = match clk >> 20 & 7 {
        0 => 100,
        2 => 133,
        5 => 166,
        7 => 200,
        _ => return None,
    };
    let tref = (high >> 8 & 31) as usize;
    let interval = ["15.6", "7.8", "3.9"].get(tref >> 3)?;
    let nominal = [100, 133, 166, 200].get(tref & 7)?;
    let idle = [0, 4, 8, 16, 32, 64, 128, 256][(clk >> 16 & 7) as usize];
    let timings = Timings::from([
        ("CLx2", cl),
        ("tRCD", rcd),
        ("tRP", rp),
        ("tRAS", ras),
        ("tRC", rc),
        ("tRFC", 9 + (low >> 8 & 15)),
        ("tRRD", rrd),
        ("tWR", 2 + (low >> 28 & 1)),
        ("tWTR", 1 + (high & 1)),
        ("tRWT", rwt),
        ("tCWL", cwl),
        ("CR", 1 + (cfg >> 28 & 1)),
        ("IdleLimit", idle),
    ]);
    let preamble = 2.0 + f64::from(clk >> 8 & 15) / 2.0;
    let modes = Modes::from([
        (
            "Idle",
            if clk & (1 << 19) == 0 {
                "static"
            } else {
                "dynamic"
            }
            .into(),
        ),
        ("MemClk", format!("{memclk} MHz")),
        ("Tref", format!("{interval} us @ {nominal} MHz")),
        ("AsyncLat", format!("{} ns", clk & 15)),
        ("RdPreamble", format!("{preamble} ns")),
    ]);
    Some((timings, modes))
}

// Intel 82845 DDR §§3.5.17–18 vs 82845GE/PE §§3.5.1.18–19. Both use
// DRT/DRC at 78h/7ch, but not the same bit positions or encodings.
fn i845(pe: bool, drt: u32, drc: u32) -> Option<(Timings, Modes)> {
    // Format rev 0, initialization complete, normal operation, DDR (not SDR).
    if drc >> 29 != 1 || drc & 0x7f != 0x71 {
        return None;
    }
    let idle = drt >> if pe { 15 } else { 16 } & 7;
    let idle = ["infinite", "0 cycles", "8 cycles", "16 cycles", "64 cycles"].get(idle as usize)?;
    let refresh = match drc >> if pe { 7 } else { 8 } & 7 {
        1 => "15.6 us",
        2 => "7.8 us",
        3 => "64 us",
        7 => "64 cycles",
        _ => return None,
    };
    let mut modes = Modes::from([("Idle", (*idle).into()), ("Tref", refresh.into())]);
    let ras = drt >> 9 & 3;
    let (cl, rcd, rp, ras) = if pe {
        let cl = drt >> 5 & 3;
        let rcd = drt >> 2 & 3;
        let rp = drt & 3;
        if cl == 3 || !matches!(rcd, 1 | 2) || !matches!(rp, 1 | 2) || drt & 0x800 != 0 {
            return None;
        }
        modes.insert("tRASmax", "120 us".into());
        (5 - cl, 4 - rcd, 4 - rp, 8 - ras)
    } else {
        let cl = drt >> 4 & 3;
        if cl > 1 || ras == 3 || drc & 0x0f10_0000 != 0 {
            return None;
        }
        (5 - cl, 3 - (drt >> 2 & 1), 3 - (drt & 1), 7 - ras)
    };
    Some((
        Timings::from([("CLx2", cl), ("tRCD", rcd), ("tRP", rp), ("tRAS", ras)]),
        modes,
    ))
}

// Linux reports the CPUID family and extended model in decimal. The 1102
// PCI ID also exists on DDR2 systems. Require every CPU to be pre-F K8.
fn k8_cpu(system: &Path) -> bool {
    let Ok(raw) = bytes(&system.join("proc/cpuinfo"), 1 << 20) else {
        return false;
    };
    let info = String::from_utf8_lossy(&raw);
    let mut found = false;
    for cpu in info.split("\n\n").filter(|s| !s.trim().is_empty()) {
        let mut fields = HashMap::new();
        for (key, value) in cpu.lines().filter_map(|line| line.split_once(':')) {
            if matches!(key.trim(), "vendor_id" | "cpu family" | "model")
                && fields.insert(key.trim(), value.trim()).is_some()
            {
                return false;
            }
        }
        if fields.get("vendor_id") != Some(&"AuthenticAMD")
            || fields.get("cpu family") != Some(&"15")
            || !fields.get("model").is_some_and(|s| {
                s.bytes().all(|c| c.is_ascii_digit()) && matches!(s.parse::<u8>(), Ok(4..=0x2f))
            })
        {
            return false;
        }
        found = true;
    }
    found
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    sampled_ms: u64,
    k8: Vec<Node>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    slot: u8,
    registers: [u32; 4],
}

fn snapshot(system: &Path, devices: &BTreeMap<u8, PathBuf>) -> Option<Nodes> {
    let data = service::read(system, "memory.json")?;
    let record: Record = service::parse(&data, &["k8"])?;
    if !service::fresh(
        record.version,
        record.sampled_ms,
        service::now_ms(),
        150_000,
    ) || record.k8.is_empty()
        || record.k8.len() > devices.len()
    {
        return None;
    }
    let mut nodes = Nodes::new();
    for row in record.k8 {
        if !devices.contains_key(&row.slot) || nodes.insert(row.slot, row.registers).is_some() {
            return None;
        }
    }
    Some(nodes)
}

fn identify(root: &Path, addr: &str, vendor: &str) -> Option<(PathBuf, String)> {
    let path = resolve(&root.join("bus/pci/devices").join(addr), root)?;
    if name(&path) != addr || text(path.join("vendor")) != vendor {
        return None;
    }
    let id = text(path.join("device"));
    Some((path, id))
}

pub(super) fn collect(system: &Path) -> Option<Controller> {
    let root = system.join("sys");
    let mut result = Controller::default();
    let devices: BTreeMap<_, _> = (0x18..=0x1f)
        .filter_map(|slot| {
            let (path, id) = identify(&root, &format!("0000:00:{slot:02x}.2"), "0x1022")?;
            (id == "0x1102").then_some((slot, path))
        })
        .collect();
    if !devices.is_empty() {
        if !k8_cpu(system) {
            return None;
        }
        let mut nodes = Nodes::new();
        for (&slot, path) in &devices {
            let Some(file) = open_config(path) else {
                continue;
            };
            if word(&file, 0)? != 0x1102_1022 {
                return None;
            }
            if let [Some(a), Some(b), Some(c), Some(d)] =
                [0x88, 0x8c, 0x90, 0x94].map(|off| word(&file, off))
            {
                nodes.insert(slot, [a, b, c, d]);
            }
        }
        // Either direct or one protected publication, never a mixture.
        if nodes.is_empty() {
            let Some(saved) = snapshot(system, &devices) else {
                result.status = "sampler_unavailable";
                return Some(result);
            };
            nodes = saved;
        }
        for (slot, regs) in nodes {
            if let Some((timings, modes)) = k8(regs) {
                result.group_channel(format!("00:{slot:02x}.2"), timings, modes);
            } else {
                result.undecoded += 1;
            }
        }
        result.source = Some("amd_k8");
    } else {
        let (path, id) = identify(&root, "0000:00:00.0", "0x8086")?;
        let expected = match id.as_str() {
            "0x1a30" => 0x1a30_8086,
            "0x2560" => 0x2560_8086,
            _ => return None,
        };
        let file = open_config(&path)?;
        if word(&file, 0)? != expected {
            return None;
        }
        let (timings, modes) = i845(id == "0x2560", word(&file, 0x78)?, word(&file, 0x7c)?)?;
        result.group_channel("00:00.0".into(), timings, modes);
        result.source = Some("intel_845");
    }
    if result.sets.is_empty() {
        return None;
    }
    result.kind = Some("DDR1");
    result.status = "";
    Some(result)
}
