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
    let driver = chip.to_ascii_lowercase().replace('-', "_");
    let (kind, model) = match driver.as_str() {
        s if matches!(
            s,
            "amdgpu"
                | "radeon"
                | "nouveau"
                | "i915"
                | "xe"
                | "nvidia"
                | "nvidia_gpu"
                | "panfrost"
                | "panthor"
                | "mali"
                | "lima"
                | "msm_gpu"
                | "adreno"
                | "vc4"
                | "v3d"
                | "asahi"
                | "gpu_thermal"
        ) || s.starts_with("xe_gt")
            || s.starts_with("i915_gt")
            || (!slot.is_empty() && gpu::display(&text(device.join("class")))) =>
        {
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
        s if matches!(
            s,
            "coretemp"
                | "k8temp"
                | "k10temp"
                | "zenpower"
                | "zenpower3"
                | "amd_energy"
                | "fam15h_power"
                | "sbrmi"
                | "sbtsi"
                | "sbtsi_temp"
                | "amd_hsmp"
                | "via_cputemp"
                | "intel_peci"
                | "peci_cputemp"
                | "peci_cpu"
                | "power_meter_cpu"
        ) || cpu_zone(s) =>
        {
            ("cpu", c.cpu.clone())
        }
        "mpt2sas" | "mpt3sas" | "mpi3mr" => ("storage", "SAS controller".into()),
        "nvme" | "drivetemp" => ("storage", text(device.join("model"))),
        s if board_zone(s)
            || [
                "nct",
                "it86",
                "it87",
                "it88",
                "it89",
                "w83",
                "wpc",
                "f718",
                "f753",
                "sch56",
                "sch31",
                "smsc",
                "dme17",
                "asus",
                "gigabyte",
                "asrock",
                "msi",
                "biostar",
                "evga",
                "supermicro",
                "dell_smm",
                "dell_ddv",
                "dell_wmi",
                "thinkpad",
                "thinkstation",
                "lenovo",
                "ideapad",
                "hp_wmi",
                "hp_smm",
                "hp_omen",
                "omen",
                "apple_smc",
                "applesmc",
                "macsmc",
                "framework",
                "cros_ec",
                "acer_wmi",
                "fujitsu",
                "fsc",
                "scylla",
                "intel_pch",
                "pch_",
                "ipmisensor",
                "ipmi_",
                "via686",
                "sis5595",
                "abit",
            ]
            .iter()
            .any(|prefix| s.starts_with(prefix)) =>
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

fn board_name(root: &Path, dmi: &Path, vendor: &str, model: &str) -> String {
    // Do not use fallback DMI fields for the exact board calibration gate.
    let usable = |v: &str| {
        let label = clean(v);
        match label.to_ascii_lowercase().as_str() {
            ""
            | "unknown"
            | "undefined"
            | "not specified"
            | "not provided"
            | "not available"
            | "none"
            | "n/a"
            | "to be filled by o.e.m."
            | "default string"
            | "system product name"
            | "base board product name"
            | "system manufacturer"
            | "base board manufacturer" => None,
            _ => Some(label),
        }
    };
    let vendor = usable(vendor)
        .or_else(|| usable(&text(dmi.join("sys_vendor"))))
        .unwrap_or_default();
    let model = usable(model)
        .or_else(|| usable(&text(dmi.join("product_name"))))
        .unwrap_or_default();
    let name = clean(&format!("{vendor} {model}"));
    if name.is_empty() {
        clean(&text(root.join("firmware/devicetree/base/model")))
    } else {
        name
    }
}

fn cpu_zone(s: &str) -> bool {
    re!(r"^(?:x86_pkg_temp|cpu[0-9]*_(?:(?:big|little)_)?therm(?:al)?[0-9]*|cpu_temp[0-9]*|cpuss_[0-9]+_therm|soc_therm(?:al)?[0-9]*|bigcore_thermal|littlecore_thermal)$").is_match(s)
}
fn board_zone(s: &str) -> bool {
    re!(r"^(?:acpitz|pch_[a-z0-9_]+|board_thermal|motherboard|motherboard_thermal|system_thermal)$")
        .is_match(s)
}

// Avoid duplicating a thermal zone already exposed via hwmon.
fn thermal_zones(c: &Collector, board: &str, groups: &mut Vec<Group>) {
    let mut measured = HashSet::new();
    let mut cpu_temp = false;
    for g in groups.iter() {
        for r in g
            .sensors
            .iter()
            .filter(|r| r.kind == Temperature && r.value.is_some())
        {
            if let Some((chip, _)) = r.source.split_once('/') {
                measured.insert(chip.to_ascii_lowercase().replace('-', "_"));
            }
            cpu_temp |= g.kind == "cpu" && g.id != "cpu:board";
        }
    }
    for entry in entries(c.root.join("class/thermal")) {
        let id = name(&entry);
        if !re!(r"^thermal_zone[0-9]+$").is_match(id) {
            continue;
        }
        let Some(zone) = resolve(&entry, &c.root) else {
            continue;
        };
        let label = clean(&text(zone.join("type")))
            .chars()
            .take(48)
            .collect::<String>();
        let tag = label.to_ascii_lowercase().replace('-', "_");
        if measured.contains(&tag) {
            continue;
        }
        let (kind, title) = if !cpu_temp && cpu_zone(&tag) {
            ("cpu", if c.cpu.is_empty() { "CPU" } else { &c.cpu[..] })
        } else if board_zone(&tag) {
            (
                "board",
                if board.is_empty() {
                    "Motherboard"
                } else {
                    board
                },
            )
        } else {
            continue;
        };
        let v = number(zone.join("temp")).and_then(|n| {
            (-100000..=250000)
                .contains(&n)
                .then_some(n as f64 / 1000.)
                .ok_or("unavailable")
        });
        let mut g = Group::new(format!("thermal:{id}"), kind, title, &label);
        g.sensors.push(Sensor::new(
            "temp",
            &label,
            Temperature,
            v,
            "reading",
            &format!("thermal/{id}/temp"),
        ));
        groups.push(g);
    }
}

pub(super) fn collect(c: &mut Collector, supplies: &HashSet<PathBuf>) -> Vec<Group> {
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
    let board = board_name(root, &dmi, &vendor, &model);
    let msi =
        ms7883(&dmi, &vendor, &model) && chips.values().filter(|v| *v == "nct6792").count() == 1;
    let mut groups = vec![];
    let mut memory = Group::new("memory:dram", "memory", "Memory / DIMMs", "System DRAM");
    let mut used = HashSet::new();
    let mut next_energy = HashMap::new();
    let mut cpu = Group::new(
        "cpu:board",
        "cpu",
        if c.cpu.is_empty() { "CPU" } else { &c.cpu },
        "Motherboard sensors",
    );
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
        if used.contains(&g.id) {
            g.id.push_str(&format!(":{}", name(&path)));
        }
        let sleeping = g.kind == "gpu" && gpu::sleeping(&device);
        let read = |file: &str| {
            if sleeping {
                Err("sleeping")
            } else {
                number(path.join(file))
            }
        };
        let mut channels: BTreeMap<String, HashSet<String>> = BTreeMap::new();
        let mut counters = Vec::new();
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
            } else if re!(r"^energy[0-9]{1,3}_input$").is_match(key) {
                counters.push(file);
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
        // Cumulative microjoules; only substitute for missing power channels.
        if matches!(g.kind, "cpu" | "gpu" | "board") {
            for path in counters {
                let file = name(&path);
                let (stem, _) = file.split_once('_').unwrap();
                let power = format!("power{}", &stem[6..]);
                if channels
                    .get(&power)
                    .is_some_and(|m| m.contains("input") || m.contains("average"))
                {
                    continue;
                }
                let watts = read(file).and_then(|raw| {
                    if raw < 0 {
                        return Err("unavailable");
                    }
                    let (counter, watts) = power::Counter::hwmon(raw, c.hwmon_energy.get(&path));
                    next_energy.insert(path.clone(), counter);
                    watts
                });
                let label = text(path.with_file_name(format!("{stem}_label")));
                let title = if label.is_empty() { stem } else { &label };
                g.sensors.push(Sensor::new(
                    file,
                    &format!("{title} power"),
                    Power,
                    watts,
                    "counter",
                    &format!("{chip}/{file}"),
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
            let processor=g.kind=="board" && matches!(kind,Voltage|Power|Current|Temperature)
                && re!(r"(?i-u)^(?:cpu[0-9]*(?:[ _-]+(?:core|vcore|soc|package|vccsa|vccio|sa|vddcr|die|temp|temperature|power|voltage|current))?|vcore|vddcr[ _-]cpu)(?:[ _-]+(?:voltage|current|power|temp|temperature))?$").is_match(&kernel);
            if memory_row || processor {
                if !rows.is_empty() {
                    used.insert(g.id.clone());
                }
                let target = if memory_row { &mut memory } else { &mut cpu };
                for mut row in rows {
                    row.id = format!("{}/{}", g.id, row.id);
                    target.sensors.push(row);
                }
            } else {
                g.sensors.extend(rows);
            }
        }
        if matches!(chip.as_str(), "power_meter" | "acpi_power_meter") {
            // The firmware's meter scope need not be the entire wall supply.
            match text(path.join("power1_is_battery")).as_str() {
                "1" => {
                    g.kind = "supply";
                    g.label = "ACPI battery meter".into();
                }
                "0" | "" => {
                    g.kind = "system";
                    g.label = "System".into();
                    g.detail = "ACPI power meter".into();
                    for r in &mut g.sensors {
                        if matches!(r.id.as_str(), "power1_average" | "power1_input")
                            && r.label == "power1"
                        {
                            r.label = "ACPI meter power".into();
                        }
                    }
                }
                _ => {}
            }
        }
        bus.estimates(&chip, &mut g.sensors);
        if chip == "amdgpu" && !sleeping {
            navi21(&device, &mut g.sensors);
        }
        if !g.sensors.is_empty() {
            used.insert(g.id.clone());
            groups.push(g);
        }
    }
    c.hwmon_energy = next_energy;
    if !cpu.sensors.is_empty() {
        groups.push(cpu);
    }
    thermal_zones(c, &board, &mut groups);
    if !board.is_empty() && !groups.iter().any(|g| g.kind == "board") {
        let mut g = Group::new("board:identity", "board", &board, "Motherboard");
        g.sensors.push(Sensor::new(
            "board/telemetry",
            "Board telemetry",
            Availability,
            Err("unavailable"),
            "reading",
            "hwmon / thermal",
        ));
        groups.push(g);
    }
    if !memory.sensors.is_empty() {
        groups.push(memory);
    }
    groups
}
