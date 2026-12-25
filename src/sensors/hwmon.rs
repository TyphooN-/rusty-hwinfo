use super::*;
use Kind::*;
use std::collections::{BTreeMap, HashMap, HashSet};

// Replay-derived pin labels and multipliers. Not a physical calibration.
const MSI: [(&str, i64, i64); 15] = [
    ("VCCIN", 8, 2),
    ("+5V", 8, 5),
    ("+3.3V (AVCC)", 16, 1),
    ("+3.3V (3VCC)", 16, 1),
    ("+12V", 8, 12),
    ("CPU SA", 8, 1),
    ("CPU VCCIO", 8, 1),
    ("3VSB", 16, 1),
    ("VBAT", 16, 1),
    ("VTT", 8, 1),
    ("Vcore", 8, 1),
    ("Ring", 8, 1),
    ("DRAM CH_C/D", 8, 2),
    ("DRAM CH_A/B", 8, 2),
    ("VIN7", 8, 1),
];

fn label<'a>(chip: &str, stem: &str, kernel: &'a str) -> &'a str {
    if chip == "amdgpu" {
        return match stem {
            "in0" => "GPU core voltage (VDDGFX)",
            "in1" => "Northbridge voltage (VDDNB)",
            "temp1" => "GPU edge temperature",
            "temp2" => "GPU hotspot temperature",
            "temp3" => "GPU memory temperature",
            "freq1" => "Graphics clock",
            "freq2" => "Memory clock",
            "power1" => "GPU power (PPT)",
            "fan1" => "GPU fan",
            _ => kernel,
        };
    }
    if kernel.is_empty() && re!(r"^nct(6779|679[12356789])$").is_match(chip) {
        return match stem {
            "in2" => "AVSB (analog supply)",
            "in3" => "3VCC (chip supply)",
            "in7" => "3VSB (standby supply)",
            "in8" => "VBAT (RTC battery)",
            _ => kernel,
        };
    }
    kernel
}

fn metric(feature: &str) -> (Kind, f64) {
    match feature {
        "in" => (Voltage, 1e3),
        "curr" => (Current, 1e3),
        "power" => (Power, 1e6),
        "temp" => (Temperature, 1e3),
        "fan" => (Fan, 1.0),
        "freq" => (Clock, 1e6),
        _ => (Percent, 1e3),
    }
}

pub(super) fn amd_names() -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(data) = bytes(Path::new("/usr/share/libdrm/amdgpu.ids"), 1 << 20) {
        for line in String::from_utf8_lossy(&data).lines().take(4096) {
            let mut parts = line.splitn(3, ',').map(str::trim);
            if let (Some(id), Some(rev), Some(model)) = (parts.next(), parts.next(), parts.next()) {
                map.insert(format!("0x{id}:0x{rev}").to_ascii_lowercase(), clean(model));
            }
        }
    }
    map
}

fn device_group(c: &Collector, chip: &str, device: &Path, board: &str) -> Group {
    let slot = device
        .ancestors()
        .map(name)
        .find(|s| re!(r"^[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]$").is_match(s))
        .unwrap_or("");
    let detail = if slot.is_empty() {
        chip.to_owned()
    } else {
        format!("{chip} · {slot}")
    };
    let mut id = format!(
        "hwmon:{chip}:{}",
        device.strip_prefix(&c.root).unwrap_or(device).display()
    );
    let (kind, model) = match chip {
        "amdgpu" | "radeon" | "nouveau" | "i915" | "xe" | "nvidia" => {
            if !slot.is_empty() {
                id = format!("gpu:{slot}");
            }
            let key = format!(
                "{}:{}",
                text(device.join("device")),
                text(device.join("revision"))
            );
            (
                "gpu",
                if chip == "amdgpu" {
                    c.amd.get(&key).cloned().unwrap_or_default()
                } else {
                    String::new()
                },
            )
        }
        "coretemp" | "k10temp" | "zenpower" | "amd_energy" | "fam15h_power" | "sbrmi"
        | "cpu_thermal" | "x86_pkg_temp" => ("cpu", c.cpu.clone()),
        "nvme" | "drivetemp" => ("storage", text(device.join("model"))),
        _ if [
            "nct", "it87", "w83", "f718", "asus", "gigabyte", "asrock", "msi",
        ]
        .iter()
        .any(|s| chip.starts_with(s)) =>
        {
            ("board", board.to_owned())
        }
        _ => ("other", String::new()),
    };
    Group::new(
        id,
        kind,
        if model.is_empty() { chip } else { &model },
        &detail,
    )
}

fn navi21(device: &Path, rows: &mut Vec<Sensor>) {
    if !matches!(
        text(device.join("device")).as_str(),
        "0x73a1" | "0x73a3" | "0x73ab" | "0x73af" | "0x73bf"
    ) {
        return;
    }
    let Ok(data) = bytes(&device.join("gpu_metrics"), 120) else {
        return;
    };
    if data.len() != 120 || data[..4] != [120, 0, 1, 3] {
        return;
    }
    let measured = rows
        .iter()
        .any(|s| s.id == "in0_input" && s.value.is_some());
    for (rail, key, i) in [
        ("GFX", "gfx", 106),
        ("SoC", "soc", 104),
        ("memory", "mem", 108),
    ] {
        let mv = u16::from_le_bytes([data[i], data[i + 1]]);
        if (1..=5000).contains(&mv) && !(measured && key == "gfx") {
            rows.push(Sensor::new(
                format!("gpu_metrics/voltage_{key}"),
                &format!("GPU {rail} VID"),
                Vid,
                Ok(f64::from(mv) / 1e3),
                "firmware",
                &format!("amdgpu/gpu_metrics v1.3/voltage_{key}"),
            ));
        }
    }
}

// Only pair unambiguous, instantaneous values on the same PMBus page.
#[derive(Default)]
struct Pmbus {
    direct: HashSet<String>,
    inputs: BTreeMap<(Kind, String), Option<f64>>,
}
impl Pmbus {
    fn observe(&mut self, label: &str, s: &Sensor) {
        if s.kind == Power {
            self.direct.insert(label.to_owned());
        }
        if matches!(s.kind, Voltage | Current) && s.id.ends_with("_input") && s.value.is_some() {
            self.inputs
                .entry((s.kind, label.to_owned()))
                .and_modify(|v| *v = None)
                .or_insert(s.value);
        }
    }
    fn estimates(self, chip: &str, rows: &mut Vec<Sensor>) {
        if self
            .direct
            .iter()
            .any(|l| !re!(r"^p(in|out)([0-9]+(\.[0-9]+)?)?$").is_match(l))
        {
            return;
        }
        for ((kind, label), volts) in &self.inputs {
            let Some(v) = *volts else { continue };
            if *kind != Voltage || v <= 0.0 {
                continue;
            }
            let title = if label == "vin" && !self.direct.iter().any(|s| s.starts_with("pin")) {
                "Input power".to_owned()
            } else if re!(r"^vout[0-9]+$").is_match(label) {
                format!("Output rail {} power", &label[4..])
            } else {
                continue;
            };
            let amps = format!("i{}", &label[1..]);
            let watts = format!("p{}", &label[1..]);
            if !self.direct.contains(&watts)
                && let Some(Some(a)) = self.inputs.get(&(Current, amps.clone()))
            {
                rows.push(Sensor::new(
                    format!("pmbus:{watts}"),
                    &title,
                    Power,
                    Ok(v * a),
                    "estimated",
                    &format!("{chip}/{label} × {amps}"),
                ));
            }
        }
    }
}

pub(super) fn ms7883(dmi: &Path, vendor: &str, model: &str) -> bool {
    vendor == "MSI"
        && model == "X99A GODLIKE GAMING (MS-7883)"
        && text(dmi.join("board_version")) == "1.0"
}

pub(super) fn collect(c: &Collector, supplies: &HashSet<PathBuf>) -> Vec<Group> {
    let root = &c.root;
    let chips: BTreeMap<_, _> = entries(root.join("class/hwmon"))
        .iter()
        .filter(|p| re!(r"^hwmon[0-9]+$").is_match(name(p)))
        .filter_map(|p| resolve(p, root))
        .map(|p| {
            let chip = text(p.join("name"));
            (p, chip)
        })
        .collect();
    let dmi = root.join("class/dmi/id");
    let (vendor, model) = (text(dmi.join("board_vendor")), text(dmi.join("board_name")));
    let board = clean(&format!("{vendor} {model}"));
    let msi =
        ms7883(&dmi, &vendor, &model) && chips.values().filter(|v| *v == "nct6792").count() == 1;
    let mut groups = vec![];
    let mut memory = Group::new("memory:dram", "memory", "Memory / DIMMs", "System DRAM");
    let mut used = HashSet::new();
    for (path, chip) in chips {
        let Some(parent) = path.parent() else {
            continue;
        };
        let fallback = if parent == root.join("class/hwmon") {
            path.as_path()
        } else if name(parent) == "hwmon" {
            parent.parent().unwrap_or(parent)
        } else {
            parent
        };
        let device = resolve(&path.join("device"), root).unwrap_or_else(|| fallback.to_owned());
        if chip.is_empty()
            || device == *root
            || !device.starts_with(root)
            || supplies.contains(&device)
        {
            continue;
        }
        let profile = msi
            && chip == "nct6792"
            && resolve(&device.join("driver"), root)
                == Some(root.join("bus/platform/drivers/nct6775"));
        let chip = clean(&chip);
        let mut g = device_group(c, &chip, &device, &board);
        if !used.insert(g.id.clone()) {
            g.id.push_str(&format!(":{}", name(&path)));
        }
        let sleeping = g.kind == "gpu"
            && matches!(
                text(device.join("power/runtime_status")).as_str(),
                "suspended" | "suspending"
            );
        let read = |file: &str| {
            if sleeping {
                Err("sleeping")
            } else {
                number(path.join(file))
            }
        };
        let mut channels: BTreeMap<String, HashSet<String>> = BTreeMap::new();
        for file in entries(&path) {
            let key = name(&file);
            if let Some(m) =
                re!(r"^((?:in|curr|power|temp|fan|freq|humidity)[0-9]{1,3})_(input|average|cap)$")
                    .captures(key)
            {
                channels
                    .entry(m[1].to_owned())
                    .or_default()
                    .insert(m[2].to_owned());
            } else if re!(r"^cpu[0-9]{1,3}_vid$").is_match(key) {
                g.sensors.push(Sensor::new(
                    key,
                    &key.to_ascii_uppercase(),
                    Vid,
                    read(key).map(|v| v as f64 / 1e3),
                    "request",
                    &format!("{chip}/{key}"),
                ));
            }
        }
        let mut bus = Pmbus::default();
        for (stem, modes) in channels {
            let prefix = stem.trim_end_matches(|c: char| c.is_ascii_digit());
            let (kind, div) = metric(prefix);
            let kernel = text(path.join(format!("{stem}_label")));
            let known = label(&chip, &stem, &kernel);
            let title = if known.is_empty() { &stem } else { known };
            let dimm = kind == Temperature && matches!(chip.as_str(), "jc42" | "spd5118");
            let dram = g.kind == "board"
                && re!(r"(?i-u)^(dram|dimm(s|[0-9]{1,3})?|ddr[2-5]?)($|[\s_:/-])")
                    .is_match(&kernel);
            let mut chosen = None;
            for mode in ["input", "average"] {
                if !modes.contains(mode) {
                    continue;
                }
                let key = format!("{stem}_{mode}");
                let raw = read(&key);
                if chosen.is_some() && raw.is_err() {
                    continue;
                }
                let method = if kind == Voltage && known.is_empty() {
                    "raw"
                } else if mode == "average" {
                    "driver_avg"
                } else {
                    "reading"
                };
                let mut row = Sensor::new(
                    &key,
                    title,
                    kind,
                    raw.map(|v| v as f64 / div),
                    method,
                    &format!("{chip}/{key}"),
                );
                if profile
                    && kernel.is_empty()
                    && mode == "input"
                    && kind == Voltage
                    && let Ok(i) = stem[2..].parse::<usize>()
                    && stem == format!("in{i}")
                    && let Some(&(rail, step, scale)) = MSI.get(i)
                    && raw
                        .ok()
                        .is_none_or(|v| (0..=255 * step).contains(&v) && v % step == 0)
                {
                    row.label = rail.to_owned();
                    row.method = "hwinfo_profile";
                    row.raw_mv = raw.ok();
                    row.scale = Some(scale);
                    row.value = raw.ok().map(|v| (v * scale) as f64 / div);
                }
                chosen = Some(row);
                if raw.is_ok() {
                    break;
                }
            }
            let mut rows = Vec::new();
            let mut memory_row = dimm || dram;
            if let Some(mut row) = chosen {
                bus.observe(&kernel, &row);
                memory_row |= row.scale.is_some() && matches!(stem.as_str(), "in12" | "in13");
                if dimm {
                    let addr = name(&device);
                    if kernel.is_empty() {
                        row.label = "DIMM temperature".into();
                    }
                    if re!(r"^[0-9]{1,6}-[0-9a-f]{4}$").is_match(addr) {
                        row.source = format!("{chip}/{addr}/{}", row.id);
                        if kernel.is_empty() {
                            row.label = format!("DIMM temp ({addr})");
                        }
                    }
                }
                rows.push(row);
            }
            if kind == Power && modes.contains("cap") {
                let key = format!("{stem}_cap");
                rows.push(Sensor::new(
                    &key,
                    &format!("{title} limit"),
                    Limit,
                    read(&key).map(|v| v as f64 / 1e6),
                    "limit",
                    &format!("{chip}/{key}"),
                ));
            }
            if memory_row {
                for mut row in rows {
                    row.id = format!("{}/{}", g.id, row.id);
                    memory.sensors.push(row);
                }
            } else {
                g.sensors.extend(rows);
            }
        }
        bus.estimates(&chip, &mut g.sensors);
        if chip == "amdgpu" && !sleeping {
            navi21(&device, &mut g.sensors);
        }
        if !g.sensors.is_empty() {
            groups.push(g);
        }
    }
    if !memory.sensors.is_empty() {
        groups.push(memory);
    }
    groups
}
