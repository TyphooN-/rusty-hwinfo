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
    if chip == "corsairpsu" {
        return match stem {
            "in0" => "AC input voltage",
            "curr1" => "AC input current",
            "power1" => "PSU total power",
            "temp1" => "PSU VRM temperature",
            "temp2" => "PSU case temperature",
            "fan1" => "PSU fan",
            "in1" => "+12 V voltage",
            "curr2" => "+12 V current",
            "power2" => "+12 V power",
            "in2" => "+5 V voltage",
            "curr3" => "+5 V current",
            "power3" => "+5 V power",
            "in3" => "+3.3 V voltage",
            "curr4" => "+3.3 V current",
            "power4" => "+3.3 V power",
            _ => kernel,
        };
    }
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

// Match complete hwmon names, not vendor prefixes: coolers, PSUs and graphics
// cards can carry the very same branding as the motherboard.
#[rustfmt::skip]
const BOARD_DRIVERS: &[&str] = &[
    "asus", "asusec", "asus_ec_sensors", "asus_wmi", "asus_wmi_sensors", "asus_atk0110", "atk0110",
    "asb100", "as99127f",
    "asrock", "gigabyte_wmi", "msi_ec", "msi_wmi_platform", "abituguru", "abituguru3",
    "dell_smm", "dell_smm_hwmon", "dell_ddv", "dell_wmi", "dell_wmi_ddv", "alienware_wmi",
    "supermicro",
    "ipmisensor", "ipmisensors", "ipmi_sensor", "ipmi_sensors",
    "it87", "it87952", "nct6106", "nct6116", "nct6126", "nct6683", "nct6686", "nct6687", "nct6694",
    "nct6775", "nct6776", "nct6779",
    "nct6791", "nct6792", "nct6793", "nct6795", "nct6796", "nct6797", "nct6798", "nct6799",
    "nct7904",
    "w83627hf", "w83627thf", "w83697hf", "w83637hf", "w83687thf", "w83627ehf", "w83627dhg",
    "w83627uhg", "w83667hg",
    "w83781d", "w83782d", "w83783s", "w83791d", "w83792d", "w83793", "w83795", "w83795g",
    "w83795adg",
    "f71805f", "f71872f", "f71808e", "f71808a", "f71858fg", "f71862fg", "f71868a", "f71869",
    "f71869a", "f71882fg",
    "f71889fg", "f71889ed", "f71889a", "f8000", "f81768d", "f81865f", "f81866a",
    "smsc47b397", "smsc47m1", "smsc47m2", "smsc47m192", "dme1737", "sch5027", "sch5127", "sch311x",
    "sch5627", "sch5636", "theseus",
    "pc87360", "pc87363", "pc87364", "pc87365", "pc87366", "pc87427", "via686a", "vt1211", "vt8231",
    "sis5595", "intel_pch", "intel5500",
    "fscpos", "fscher", "fscscy", "fschrc", "fschmd", "fschds", "fscsyl", "scylla", "ftsteutates",
    "fujitsu",
    "acer", "acer_wmi", "hp", "hp_wmi", "hp_wmi_sensors", "hp_smm", "hp_omen", "omen", "thinkpad",
    "thinkstation", "ideapad",
    "lenovo", "lenovo_ec", "lenovo_ec_sensors", "lenovo_wmi_other", "apple_smc", "applesmc",
    "macsmc", "framework", "cros_ec", "cros_ec_hwmon",
];
// These monitors can also live on expansion cards or external adapters.
#[rustfmt::skip]
const SHARED_MONITORS: &[&str] = &[
    "lm78", "lm79", "lm80", "lm81", "lm85", "lm85b", "lm85c", "lm87", "lm93", "lm94", "lm96000",
    "lm96080", "ds1780",
    "adm1024", "adm1025", "adm1026", "adm1027", "adm1029", "adm1030", "adm1031", "adm9240",
    "asc7621", "asc7621a",
    "adt7462", "adt7463", "adt7468", "adt7470", "adt7473", "adt7475", "adt7476", "adt7490",
    "emc6d100", "emc6d101", "emc6d102", "emc6d103", "emc6d103s",
    "gl518sm", "gl520sm", "nct7363", "nct7802", "w83l786ng", "f75373", "f75375", "f75387",
];

// Linux PMBus families, not product names: e.g. raa229004 binds to isl68137.
#[rustfmt::skip]
const VRM_DRIVERS: &[&str] = &[
    "ir35221", "ir38064", "xdpe12284", "xdpe152c4", "isl68137",
    "mp2856", "mp2975", "mp2888", "mp2891", "tps53679",
];

fn board_monitor(root: &Path, driver: &str, device: &Path, slot: &str) -> bool {
    // MSI's DMI-matched onboard controller uses USB. Only the kernel knows
    // the rail layout; the same USB product ID occurs on different boards.
    if driver == "msi_mystic_light" {
        return true;
    }
    // The NCT6694 is itself a USB multifunction Super I/O. Only accept
    // its hwmon child, not an I2C peripheral downstream of the chip.
    let mut parents = device.ancestors().take_while(|p| *p != root).map(name);
    if parents.clone().any(|s| s == "power_supply") {
        return false;
    }
    if parents.any(|s| re!(r"^usb[0-9]+$").is_match(s)) {
        return driver == "nct6694"
            && resolve(&device.join("driver"), root)
                .is_some_and(|p| p == root.join("bus/platform/drivers/nct6694-hwmon"));
    }
    let mut bus = String::new();
    if !slot.is_empty() {
        let Some(parent) = device
            .ancestors()
            .take_while(|p| *p != root)
            .find(|p| name(p) == slot)
        else {
            return false;
        };
        bus = text(parent.join("class")).to_ascii_lowercase();
        if !re!(r"^0x(?:060[01]|0c05|1180|0880)[0-9a-f]{2}$").is_match(&bus) {
            return false;
        }
    }
    if BOARD_DRIVERS.contains(&driver)
        || re!(r"^it8[67][0-9]{2}[ef]?$").is_match(driver)
        || board_zone(driver)
    {
        return true;
    }
    if SHARED_MONITORS.contains(&driver) {
        return bus.starts_with("0x0c05")
            || device.parent() == Some(root.join("devices/platform").as_path());
    }
    // A vendor kernel may publish an unfamiliar name. Check the bound
    // platform driver, never a substring of the device path or DMI.
    resolve(&device.join("driver"), root).is_some_and(|bound| {
        if bound.parent() == Some(root.join("bus/i2c/drivers").as_path()) {
            return bus.starts_with("0x0c05") && VRM_DRIVERS.contains(&name(&bound));
        }
        bound.parent() == Some(root.join("bus/platform/drivers").as_path())
            && BOARD_DRIVERS.contains(&name(&bound).replace('-', "_").as_str())
    })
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
        _ if chip == "corsairpsu" => ("supply", "Corsair PSU".into()),
        "mpt2sas" | "mpt3sas" | "mpi3mr" => ("storage", "SAS controller".into()),
        "nvme" | "drivetemp" => ("storage", text(device.join("model"))),
        s if board_monitor(&c.root, s, device, slot) => ("board", board.to_owned()),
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
        match label.to_ascii_lowercase().replace('.', "").as_str() {
            ""
            | "unknown"
            | "undefined"
            | "not specified"
            | "not provided"
            | "not available"
            | "none"
            | "n/a"
            | "to be filled by oem"
            | "default string"
            | "system product name"
            | "base board product name"
            | "system manufacturer"
            | "base board manufacturer"
            | "baseboard product name"
            | "baseboard manufacturer" => None,
            _ => Some(label),
        }
    };
    let vendor = usable(vendor)
        .or_else(|| usable(&text(dmi.join("sys_vendor"))))
        .unwrap_or_default();
    let model = usable(model)
        .or_else(|| usable(&text(dmi.join("product_name"))))
        .unwrap_or_default();
    if model
        .to_ascii_lowercase()
        .starts_with(&format!("{} ", vendor.to_ascii_lowercase()))
    {
        return model;
    }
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

// Index by the directory owning the ABI to coalesce class aliases.
fn hwmon_devices(root: &Path) -> BTreeMap<PathBuf, (String, PathBuf)> {
    let mut chips = BTreeMap::new();
    for entry in entries(root.join("class/hwmon")) {
        if !re!(r"^hwmon[0-9]+$").is_match(name(&entry)) {
            continue;
        }
        let Some(path) = resolve(&entry, root) else {
            continue;
        };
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
        if device == root || !device.starts_with(root) {
            continue;
        }
        // hwmon_device_register() leaves name and all readings on the physical
        // device. Never mix those files into a named modern class device.
        let attrs = if path.join("name").exists() {
            path
        } else {
            device.clone()
        };
        let chip = text(attrs.join("name"));
        if !chip.is_empty() {
            chips.insert(attrs, (chip, device));
        }
    }
    chips
}

pub(super) fn collect(c: &mut Collector, supplies: &HashSet<PathBuf>) -> Vec<Group> {
    let root = &c.root;
    let chips = hwmon_devices(root);
    let dmi = root.join("class/dmi/id");
    let (vendor, model) = (text(dmi.join("board_vendor")), text(dmi.join("board_name")));
    let board = board_name(root, &dmi, &vendor, &model);
    let msi = ms7883(&dmi, &vendor, &model)
        && chips.values().filter(|(chip, _)| chip == "nct6792").count() == 1;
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
    for (path, (chip, device)) in chips {
        if supplies.contains(&device) {
            continue;
        }
        let exact_nct = chip == "nct6792";
        let chip = clean(&chip);
        let mut g = device_group(c, &chip, &device, &board);
        let profile = msi
            && exact_nct
            && path != device
            && g.kind == "board"
            && resolve(&device.join("driver"), root)
                == Some(root.join("bus/platform/drivers/nct6775"));
        if used.contains(&g.id) {
            g.id.push_str(&format!(":{}", name(&path)));
        }
        let sleeping = (g.kind == "gpu" || chip == "corsairpsu") && gpu::sleeping(&device);
        let files = entries(&path);
        let flags: HashSet<_> = files
            .iter()
            .map(|p| name(p))
            .filter(|k| k.ends_with("_enable") || k.ends_with("_fault"))
            .collect();
        let read = |file: &str| {
            if sleeping {
                return Err("sleeping");
            }
            // Threshold alarms do not invalidate measurements. Faults and
            // disabled channels do, including an apparently valid zero RPM.
            if !flags.is_empty()
                && let Some((stem, "input" | "average")) = file.split_once('_')
            {
                for (flag, healthy, reason) in [("enable", 1, "disabled"), ("fault", 0, "fault")] {
                    let attr = format!("{stem}_{flag}");
                    if flags.contains(attr.as_str()) {
                        match number(path.join(attr))? {
                            n if n == healthy => (),
                            0 | 1 => return Err(reason),
                            _ => return Err("unavailable"),
                        }
                    }
                }
            }
            number(path.join(file))
        };
        let mut channels: BTreeMap<String, HashSet<String>> = BTreeMap::new();
        let mut counters = Vec::new();
        for file in &files {
            let key = name(file);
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
                let file = name(path);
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
                    let (counter, watts) = power::Counter::hwmon(raw, c.hwmon_energy.get(path));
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
            let kernel = if sleeping && chip == "corsairpsu" {
                String::new()
            } else {
                text(path.join(format!("{stem}_label")))
            };
            let known = label(&chip, &stem, &kernel);
            let title = if known.is_empty() { &stem } else { known };
            let dimm = kind == Temperature && matches!(chip.as_str(), "jc42" | "spd5118");
            let dram = g.kind == "board"
                && matches!(kind, Voltage | Current | Power | Temperature)
                && (re!(r"(?i-u)^(dram|vdimm|dimm(s|[0-9]{1,3})?|ddr[1-5]?)($|[\s_:/-])")
                    .is_match(&kernel)
                    || (kind == Temperature
                        && re!(r"^(?:(?:PECI|PCH) DIMM [0-3]|PCH_DIM[0-3]_TEMP)$")
                            .is_match(&kernel)));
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
                let method = if kind == Voltage
                    && (known.is_empty()
                        || re!(r"(?i-u)^(?:(?:vin|in)[ _-]?|voltage #)[0-9]{1,3}$").is_match(known))
                {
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
            let processor = g.kind == "board"
                && matches!(kind, Voltage | Power | Current | Temperature)
                && (re!(r"(?i-u)^(?:cpu[0-9]*(?:[ _-]+(?:core|vcore|soc|package|vccsa|vccio|sa|vddcr|die|temp|temperature|power|voltage|current))?|vcore|vddcr[ _-]cpu)(?:[ _-]+(?:voltage|current|power|temp|temperature))?$").is_match(&kernel)
                    || (kind == Voltage && re!(r"(?i-u)^cpu[ _-]+(?:1p8|vddp|vddio|vtt(?: 1\.2v)?|vdda 2\.5v)(?: voltage)?$").is_match(&kernel))
                    || (kind == Current && kernel.eq_ignore_ascii_case("CPU VRM Output Current")));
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
