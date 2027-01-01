//! Cached hardware inventory, separate from sensor samples and DIMM inventory.

use super::{clean, resolve};
use rustix::fs::{Mode, OFlags, open};
use serde::Serialize;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize)]
pub struct Section {
    pub kind: &'static str,
    pub title: String,
    pub fields: Vec<[String; 2]>,
}

impl Section {
    fn new(kind: &'static str, title: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            fields: Vec::new(),
        }
    }

    fn put(&mut self, key: &str, value: impl AsRef<str>) {
        let value = value.as_ref();
        if !value.is_empty() {
            self.fields.push([key.into(), value.into()]);
        }
    }
}

// The inputs are type-specific allowlists. Also suppress obvious identifiers
// embedded in free-form firmware strings, e.g. a Bluetooth battery's model.
fn label(raw: &str) -> String {
    // Normalize the complete bounded string *before* checking for private
    // identifiers. Clipping first could expose the beginning of an address.
    let value = raw
        .chars()
        .filter(|c| {
            !c.is_control()
                && (c.is_ascii()
                    || c.is_alphanumeric()
                    || c.is_whitespace()
                    || "®™©×°µ–—…".contains(*c))
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let placeholder = matches!(
        value.to_ascii_lowercase().as_str(),
        "unknown"
            | "none"
            | "n/a"
            | "not specified"
            | "default string"
            | "to be filled by o.e.m."
            | "to be filled by oem"
            | "system product name"
            | "system manufacturer"
            | "system version"
            | "base board product name"
    );
    if placeholder || re!(r"(?i-u:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}|^(?:enx|wlx)?[0-9a-f]{12,}$)").is_match(&value) {
        return String::new();
    }
    value
}

struct Scan<'a> {
    products: &'a super::gpu::Products,
    sys: PathBuf,
    sections: Vec<Section>,
    remaining: usize,
    truncated: bool,
}

// Class and bus directories are normally symlinks; attribute files are not.
// Never follow an attribute into another tree, or open a FIFO/device as text.
fn attribute(root: &Path, file: &Path, limit: u64) -> Option<Vec<u8>> {
    let parent = resolve(file.parent()?, root)?;
    let path = parent.join(file.file_name()?);
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW;
    let file = fs::File::from(open(&path, flags, Mode::empty()).ok()?);
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(limit + 1).read_to_end(&mut buf).ok()?;
    (buf.len() as u64 <= limit).then_some(buf)
}

fn decimal(raw: &str, low: u64, high: u64) -> Option<u64> {
    if raw.len() > 20 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok().filter(|n| (low..=high).contains(n))
}

impl Scan<'_> {
    fn read(&self, dir: &Path, file: &str) -> String {
        attribute(&self.sys, &dir.join(file), 4096)
            .and_then(|b| String::from_utf8(b).ok())
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    }

    fn attrs(&self, section: &mut Section, dir: &Path, attrs: &[(&str, &str)]) {
        for (key, file) in attrs {
            section.put(key, self.read(dir, file));
        }
    }

    fn add(&mut self, mut s: Section) {
        let title = label(&s.title);
        self.truncated |= title.chars().count() > 120;
        s.title = clean(&title);
        // Keep long descriptions lossless when they fit on continuation rows.
        // Report actual loss (overlong tokens or fields beyond the budget).
        for [key, raw] in std::mem::take(&mut s.fields) {
            let mut line = String::new();
            let mut number = 1;
            let mut push = |line: String| {
                let k = if number == 1 {
                    key.clone()
                } else {
                    format!("{key} ({number})")
                };
                if k.is_ascii() && !k.is_empty() && k.len() <= 48 {
                    s.fields.push([k, line]);
                }
                number += 1;
            };
            for word in label(&raw).split_whitespace() {
                let length = word.chars().count();
                if !line.is_empty() && line.chars().count() + length + 1 > 120 {
                    push(std::mem::take(&mut line));
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                self.truncated |= length > 120;
                line.extend(word.chars().take(120));
            }
            if !line.is_empty() {
                push(line);
            }
        }
        if s.fields.is_empty() || s.title.is_empty() {
            return;
        }
        if self.sections.len() == 64 || self.remaining == 0 {
            self.truncated = true;
            return;
        }
        let limit = self.remaining.min(24);
        self.truncated |= s.fields.len() > limit;
        s.fields.truncate(limit);
        self.remaining -= s.fields.len();
        self.sections.push(s);
    }

    fn system(&mut self) {
        let dmi = self.sys.join("class/dmi/id");
        let mut s = Section::new("system", "System and chassis");
        self.attrs(
            &mut s,
            &dmi,
            &[
                ("Manufacturer", "sys_vendor"),
                ("Product", "product_name"),
                ("Family", "product_family"),
                ("Version", "product_version"),
                ("Chassis vendor", "chassis_vendor"),
            ],
        );
        const TYPES: &[&str] = &[
            "",
            "",
            "",
            "Desktop",
            "Low profile desktop",
            "Pizza box",
            "Mini tower",
            "Tower",
            "Portable",
            "Laptop",
            "Notebook",
            "Handheld",
            "Docking station",
            "All-in-one",
            "Subnotebook",
            "Space-saving",
            "Lunch box",
            "Main server chassis",
            "Expansion chassis",
            "Subchassis",
            "Bus expansion chassis",
            "Peripheral chassis",
            "RAID chassis",
            "Rack mount",
            "Sealed-case PC",
            "Multi-system chassis",
            "CompactPCI",
            "AdvancedTCA",
            "Blade",
            "Blade enclosure",
            "Tablet",
            "Convertible",
            "Detachable",
            "IoT gateway",
            "Embedded PC",
            "Mini PC",
            "Stick PC",
        ];
        if let Some(n) = decimal(&self.read(&dmi, "chassis_type"), 3, TYPES.len() as u64 - 1) {
            s.put("Chassis type", TYPES[n as usize]);
        }
        s.put("Chassis version", self.read(&dmi, "chassis_version"));
        s.put(
            "Device tree model",
            self.read(&self.sys, "firmware/devicetree/base/model"),
        );
        self.add(s);
    }

    fn board(&mut self) {
        let mut s = Section::new("board", "Motherboard and firmware");
        self.attrs(
            &mut s,
            &self.sys.join("class/dmi/id"),
            &[
                ("Board vendor", "board_vendor"),
                ("Board", "board_name"),
                ("Board version", "board_version"),
                ("BIOS vendor", "bios_vendor"),
                ("BIOS version", "bios_version"),
                ("BIOS date", "bios_date"),
                ("BIOS release", "bios_release"),
                ("EC firmware", "ec_firmware_release"),
            ],
        );
        if resolve(&self.sys.join("firmware/efi"), &self.sys).is_some_and(|p| p.is_dir()) {
            s.put("Boot mode", "UEFI");
        }
        self.add(s);
    }
}

fn token(value: &str) -> &str {
    if re!(r"^[a-zA-Z0-9][a-zA-Z0-9_.+-]{0,63}$").is_match(value) {
        value
    } else {
        ""
    }
}

// Kernel frequencies are kHz. Keep fractional MHz without rounding or floats.
fn scaled(n: u64, decimals: u32, unit: &str) -> String {
    let div = 10u64.pow(decimals);
    let fraction = format!("{:0width$}", n % div, width = decimals as usize);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        format!("{} {unit}", n / div)
    } else {
        format!("{}.{fraction} {unit}", n / div)
    }
}

fn binary(raw: &str, zero: &'static str, one: &'static str) -> &'static str {
    match raw {
        "0" => zero,
        "1" => one,
        _ => "",
    }
}

fn ranges(numbers: &[u32]) -> String {
    let mut out = Vec::new();
    let mut i = 0;
    while i < numbers.len() {
        let first = numbers[i];
        while i + 1 < numbers.len() && numbers[i + 1] == numbers[i] + 1 {
            i += 1;
        }
        let last = numbers[i];
        out.push(if first == last {
            first.to_string()
        } else {
            format!("{first}-{last}")
        });
        i += 1;
    }
    out.join(", ")
}

impl Scan<'_> {
    fn paths(&mut self, relative: &str) -> Vec<PathBuf> {
        let Some(dir) = resolve(&self.sys.join(relative), &self.sys) else {
            return vec![];
        };
        let Ok(entries) = fs::read_dir(dir) else {
            return vec![];
        };
        let mut out = Vec::new();
        for (n, entry) in entries.take(2049).enumerate() {
            if n == 2048 {
                self.truncated = true;
                break;
            }
            if let Ok(entry) = entry
                && resolve(&entry.path(), &self.sys).is_some()
            {
                out.push(entry.path());
            }
        }
        out.sort();
        out
    }

    // Sibling CPUs can repeat core and package notifications. Keep the
    // largest observed value per counter, breaking ties by logical CPU ID.
    fn throttle(&mut self) {
        const METRICS: [(&str, &str, &str); 8] = [
            ("core_throttle_count", "Core thermal events", ""),
            ("core_throttle_total_time_ms", "Core thermal time", " ms"),
            ("core_throttle_max_time_ms", "Core longest event", " ms"),
            ("core_power_limit_count", "Core power limit events", ""),
            ("package_throttle_count", "Package thermal events", ""),
            (
                "package_throttle_total_time_ms",
                "Package thermal time",
                " ms",
            ),
            (
                "package_throttle_max_time_ms",
                "Package longest event",
                " ms",
            ),
            (
                "package_power_limit_count",
                "Package power limit events",
                "",
            ),
        ];
        let mut peaks = [None; METRICS.len()];
        for cpu in self.paths("devices/system/cpu") {
            let Some(id) = super::name(&cpu)
                .strip_prefix("cpu")
                .filter(|s| s.len() <= 6)
                .and_then(|s| decimal(s, 0, 999999))
            else {
                continue;
            };
            let dir = cpu.join("thermal_throttle");
            for ((file, _, _), peak) in METRICS.iter().zip(&mut peaks) {
                if let Some(value) = decimal(&self.read(&dir, file), 0, u64::MAX) {
                    *peak = (*peak).max(Some((value, std::cmp::Reverse(id))));
                }
            }
        }
        let mut s = Section::new("cpu", "CPU throttle history (max per counter)");
        for ((_, key, unit), peak) in METRICS.into_iter().zip(peaks) {
            if let Some((value, std::cmp::Reverse(id))) = peak {
                s.put(key, format!("{value}{unit} (CPU {id})"));
            }
        }
        self.add(s);
    }

    fn edac(&mut self) {
        const BASE: &str = "devices/system/edac/mc";
        for mc in self.paths(BASE) {
            let name = super::name(&mc);
            if !re!(r"^mc[0-9]{1,4}$").is_match(name) {
                continue;
            }
            let title = format!("EDAC memory errors {name}");
            let mut s = Section::new("memory", &title);
            for (key, file) in [("Corrected", "ce_count"), ("Uncorrected", "ue_count")] {
                if let Some(n) = decimal(&self.read(&mc, file), 0, u64::MAX) {
                    s.put(key, n.to_string());
                }
            }
            if let Some(n) = decimal(&self.read(&mc, "seconds_since_reset"), 0, u64::MAX) {
                s.put("Time since reset", format!("{n} s"));
            }
            for slot in self.paths(&format!("{BASE}/{name}")) {
                let Some(parts) = re!(r"^(dimm|rank)([0-9]{1,6})$").captures(super::name(&slot))
                else {
                    continue;
                };
                let kind = if &parts[1] == "dimm" { "DIMM" } else { "Rank" };
                let key = format!("{kind} {}", &parts[2]);
                let ce = decimal(&self.read(&slot, "dimm_ce_count"), 0, u64::MAX);
                let ue = decimal(&self.read(&slot, "dimm_ue_count"), 0, u64::MAX);
                if ce.is_none() && ue.is_none() {
                    continue;
                }
                let label = self.read(&slot, "dimm_label");
                // Don't split a slot across sections or lose the final DIMM.
                let rows = usize::from(!label.is_empty())
                    + usize::from(ce.is_some())
                    + usize::from(ue.is_some());
                if s.fields.len() + rows > 24 {
                    self.add(s);
                    s = Section::new("memory", format!("{title} (continued)"));
                }
                s.put(&key, label);
                if let Some(n) = ce {
                    s.put(&format!("{key} corrected"), n.to_string());
                }
                if let Some(n) = ue {
                    s.put(&format!("{key} uncorrected"), n.to_string());
                }
            }
            if s.fields.iter().any(|[k, _]| k != "Time since reset") {
                self.add(s);
            }
        }
    }

    fn aer(&mut self, pci: &[PathBuf]) {
        const SEVERITIES: [(&str, &str, &str); 3] = [
            ("Correctable", "correctable", "cor"),
            ("Non-fatal", "nonfatal", "nonfatal"),
            ("Fatal", "fatal", "fatal"),
        ];
        for dev in pci {
            if !self.awake(dev, true) {
                continue;
            }
            let mut s = Section::new("pci", format!("PCIe AER errors {}", super::name(dev)));
            // A message can set several bits. Only TOTAL_ERR_* counts messages.
            for (key, file, code) in SEVERITIES {
                let raw = self.read(dev, &format!("aer_dev_{file}"));
                let total = format!("TOTAL_ERR_{}", code.to_ascii_uppercase());
                if let Some(n) = property(&raw, &total, u64::MAX).filter(|&n| n > 0) {
                    s.put(key, n.to_string());
                }
            }
            for (key, _, code) in SEVERITIES {
                let raw = self.read(dev, &format!("aer_rootport_total_err_{code}"));
                if let Some(n) = decimal(&raw, 1, u64::MAX) {
                    s.put(
                        &format!("Root port {}", key.to_ascii_lowercase()),
                        n.to_string(),
                    );
                }
            }
            self.add(s);
        }
    }

    fn cpu(&mut self, system: &Path) {
        let base = self.sys.join("devices/system/cpu");
        let mut s = Section::new("cpu", "CPU capabilities and control");
        // Use the first record only. A feature bit isn't a claim that a VM can run.
        if !system.join("proc").is_symlink()
            && let Some(data) = attribute(system, &system.join("proc/cpuinfo"), 16 << 20)
        {
            let mut flags = "";
            let mut address = "";
            let mut arch = "";
            let info = String::from_utf8_lossy(&data);
            let mut seen = false;
            for line in info.lines().take(128) {
                if line.trim().is_empty() {
                    break;
                }
                let Some((key, value)) = line.split_once(':') else {
                    continue;
                };
                match key.trim() {
                    "processor" if seen => break,
                    "processor" => seen = true,
                    "flags" => flags = value.trim(),
                    "address sizes" => address = value.trim(),
                    "CPU architecture" => arch = value.trim(),
                    _ => (),
                }
            }
            let names = [
                ("vmx", "VT-x"),
                ("svm", "AMD-V"),
                ("hypervisor", "Hypervisor"),
            ]
            .into_iter()
            .filter_map(|(flag, name)| flags.split_whitespace().any(|f| f == flag).then_some(name))
            .collect::<Vec<_>>();
            s.put("Virtualization flags", names.join(", "));
            if re!(r"^(?:[1-5][0-9]|6[0-4]) bits physical, (?:[1-5][0-9]|6[0-4]) bits virtual$")
                .is_match(address)
            {
                s.put("Address sizes", address);
            }
            if decimal(arch, 1, 99).is_some() {
                s.put("CPU architecture", arch);
            }
        }
        for (key, file) in [("SMT active", "smt/active"), ("Boost", "cpufreq/boost")] {
            s.put(key, binary(&self.read(&base, file), "Disabled", "Enabled"));
        }
        s.put(
            "Intel Turbo",
            binary(
                &self.read(&base, "intel_pstate/no_turbo"),
                "Enabled",
                "Disabled",
            ),
        );
        for (key, file) in [
            ("Intel P-state", "intel_pstate/status"),
            ("AMD P-state", "amd_pstate/status"),
        ] {
            s.put(key, token(&self.read(&base, file)));
        }
        for (key, file) in [
            ("Intel minimum performance", "intel_pstate/min_perf_pct"),
            ("Intel maximum performance", "intel_pstate/max_perf_pct"),
        ] {
            if let Some(n) = decimal(&self.read(&base, file), 0, 100) {
                s.put(key, format!("{n}%"));
            }
        }
        self.add(s);
        // Many kernels expose one policy per thread. Coalesce only identical observations.
        let mut policies = self
            .paths("devices/system/cpu/cpufreq")
            .into_iter()
            .filter_map(|dir| {
                let id = decimal(super::name(&dir).strip_prefix("policy")?, 0, 999999)?;
                Some((id as u32, dir))
            })
            .collect::<Vec<_>>();
        policies.sort_by_key(|p| p.0);
        let mut groups = std::collections::BTreeMap::<_, Vec<u32>>::new();
        for (id, path) in policies {
            let mut item = Section::new("cpu", "CPU frequency policy");
            for (key, file) in [
                ("Driver", "scaling_driver"),
                ("Governor", "scaling_governor"),
                ("Energy preference", "energy_performance_preference"),
            ] {
                item.put(key, token(&self.read(&path, file)));
            }
            for (key, file) in [
                ("Base frequency", "base_frequency"),
                ("Hardware minimum", "cpuinfo_min_freq"),
                ("Hardware maximum", "cpuinfo_max_freq"),
                ("Policy minimum", "scaling_min_freq"),
                ("Policy maximum", "scaling_max_freq"),
                ("Firmware limit", "bios_limit"),
                ("AMD P-state maximum", "amd_pstate_max_freq"),
            ] {
                if let Some(n) = decimal(&self.read(&path, file), 1, 100_000_000) {
                    item.put(key, scaled(n, 3, "MHz"));
                }
            }
            item.put(
                "Boost",
                binary(&self.read(&path, "boost"), "Disabled", "Enabled"),
            );
            if !item.fields.is_empty() {
                groups.entry(item.fields).or_default().push(id);
            }
        }
        let mut groups = groups.into_iter().collect::<Vec<_>>();
        groups.sort_by_key(|(_, ids)| ids[0]);
        for (mut fields, ids) in groups {
            let mut item = Section::new("cpu", "CPU frequency policy");
            item.put("Policies", ranges(&ids));
            item.fields.append(&mut fields);
            self.add(item);
        }
    }
}

fn capacity(bytes: u64) -> String {
    for (div, unit) in [
        (1u64 << 40, "TiB"),
        (1 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
    ] {
        if bytes >= div {
            if bytes.is_multiple_of(div) {
                return format!("{} {unit}", bytes / div);
            }
            let hundredths = (bytes / div) * 100 + (bytes % div) * 100 / div;
            return format!("{} ({bytes} B)", scaled(hundredths, 2, unit));
        }
    }
    format!("{bytes} B")
}

fn pci_slot(s: &str) -> bool {
    re!(r"^[0-9a-f]{4}:[0-9a-f]{2}:[01][0-9a-f]\.[0-7]$").is_match(s)
}

fn pci_role(class: &str) -> Option<(&'static str, &'static str)> {
    if !re!(r"^0x[0-9a-f]{6}$").is_match(class) {
        return None;
    }
    let code = &class[2..6];
    if code.starts_with("03") {
        return Some(("gpu", "GPU"));
    }
    if code.starts_with("01") {
        return Some((
            "storage",
            match code {
                "0100" => "SCSI controller",
                "0101" => "IDE controller",
                "0104" => "RAID controller",
                "0106" => "SATA controller",
                "0107" => "SAS controller",
                "0108" if class.ends_with("02") => "NVMe controller",
                _ => "Storage controller",
            },
        ));
    }
    Some((
        "pci",
        match code {
            "0200" => "Ethernet controller",
            "0280" => "Network controller",
            "0401" | "0403" => "Audio controller",
            "0400" | "0480" => "Multimedia controller",
            "0600" => "Host bridge",
            "0601" => "ISA bridge",
            "0805" => "SD host controller",
            "0c03" => "USB controller",
            "0c05" => "SMBus controller",
            "0c80" => "Serial bus controller",
            "1180" => "Signal processor",
            "1200" => "Accelerator",
            _ => return None,
        },
    ))
}

struct Pci {
    dir: PathBuf,
    slot: String,
    class: String,
    kind: &'static str,
    role: &'static str,
    card: Option<PathBuf>,
}

impl Scan<'_> {
    fn devices(&mut self, pci: &[PathBuf]) -> Vec<Pci> {
        let mut slots = std::collections::BTreeMap::new();
        for path in pci {
            slots.insert(super::name(path).to_owned(), (path.to_owned(), None));
        }
        for card in self.paths("class/drm") {
            if re!(r"^card[0-9]{1,5}$").is_match(super::name(&card))
                && let Some(dev) = resolve(&card.join("device"), &self.sys)
                && pci_slot(super::name(&dev))
            {
                slots
                    .entry(super::name(&dev).to_owned())
                    .or_insert((dev, None))
                    .1 = Some(card);
            }
        }
        slots
            .into_iter()
            .filter_map(|(slot, (dir, card))| {
                let class = self.read(&dir, "class").to_ascii_lowercase();
                let (kind, role) = if class.is_empty() && card.is_some() {
                    ("gpu", "GPU")
                } else {
                    pci_role(&class)?
                };
                Some(Pci {
                    dir,
                    slot,
                    class,
                    kind,
                    role,
                    card,
                })
            })
            .collect()
    }

    fn driver(&self, s: &mut Section, dev: &Path) {
        let Some(dir) = resolve(&dev.join("driver"), &self.sys) else {
            return;
        };
        let name = token(super::name(&dir));
        if name.is_empty() || name == "driver" {
            return;
        }
        s.put("Driver", name);
        let mut version = self.read(&dir, "module/version");
        if version.is_empty() {
            version = self.read(
                &self.sys,
                &format!("module/{}/version", name.replace('-', "_")),
            );
        }
        s.put("Driver version", version);
    }

    // Runtime status and PCI power state are cached kernel attributes. Do
    // not ask a suspended (or transitioning) device for link or driver data.
    // Class objects often have no PM driver ("unsupported"). Cached metadata
    // is still safe there; keep the stricter check for PCIe links and clocks.
    fn awake(&self, dev: &Path, cached: bool) -> bool {
        for (file, active) in [("power/runtime_status", "active"), ("power_state", "D0")] {
            let path = dev.join(file);
            if path.symlink_metadata().is_ok() {
                let status = self.read(dev, file);
                if status != active && !(cached && active == "active" && status == "unsupported") {
                    return false;
                }
            }
        }
        true
    }

    fn pci(&mut self, devices: &[Pci], kind: &str) {
        for dev in devices.iter().filter(|dev| dev.kind == kind) {
            if self.sections.len() == 64 || self.remaining == 0 {
                self.truncated = true;
                break;
            }
            let dir = &dev.dir;
            let vendor = self.read(dir, "vendor").to_ascii_lowercase();
            let brand = if kind == "gpu" {
                match vendor.as_str() {
                    "0x1002" => "AMD ",
                    "0x8086" => "Intel ",
                    "0x10de" => "NVIDIA ",
                    "0x1a03" => "ASPEED ",
                    "0x102b" => "Matrox ",
                    "0x15ad" => "VMware ",
                    "0x1af4" => "Virtio ",
                    "0x1234" => "QEMU ",
                    _ => "PCI ",
                }
            } else {
                ""
            };
            let mut s = Section::new(dev.kind, format!("{brand}{} {}", dev.role, dev.slot));
            for (key, vid, did) in [
                ("PCI ID", vendor, "device"),
                (
                    "Subsystem ID",
                    self.read(dir, "subsystem_vendor").to_ascii_lowercase(),
                    "subsystem_device",
                ),
            ] {
                let id = self.read(dir, did).to_ascii_lowercase();
                let valid = |v: &str| re!(r"^0x[0-9a-f]{4}$").is_match(v) && v != "0xffff";
                if valid(&vid) && valid(&id) && vid != "0x0000" {
                    s.put(key, format!("{}:{}", &vid[2..], &id[2..]));
                }
            }
            let rev = self.read(dir, "revision").to_ascii_lowercase();
            if re!(r"^0x[0-9a-f]{2}$").is_match(&rev) {
                s.put("Revision", rev);
            }
            s.put("PCI class", &dev.class);
            self.driver(&mut s, dir);
            let status = self.read(dir, "power/runtime_status");
            if matches!(
                status.as_str(),
                "active" | "suspending" | "suspended" | "resuming" | "unsupported" | "error"
            ) {
                s.put("Runtime power", status);
            }
            if self.awake(dir, false) {
                for (key, prefix) in [("PCIe current", "current"), ("PCIe maximum", "max")] {
                    let speed = self.read(dir, &format!("{prefix}_link_speed"));
                    let width = self.read(dir, &format!("{prefix}_link_width"));
                    let mut parts = Vec::new();
                    if let Some(c) = re!(r"^(2\.5|(?:5|8|16|32|64|128)(?:\.0)?) GT/s(?: PCIe)?$")
                        .captures(&speed)
                    {
                        parts.push(format!("{} GT/s", &c[1]));
                    }
                    if matches!(width.as_str(), "1" | "2" | "4" | "8" | "12" | "16" | "32") {
                        parts.push(format!("x{width}"));
                    }
                    s.put(key, parts.join(" "));
                }
                if kind == "gpu" {
                    self.gpu(&mut s, dev);
                }
            }
            self.add(s);
        }
    }

    fn gpu(&self, s: &mut Section, dev: &Pci) {
        let dir = &dev.dir;
        let product = self.products.get(&dev.slot);
        let name = self.read(dir, "product_name");
        if name.is_empty()
            && let Some(p) = product
        {
            s.put("Product", &p.name);
        } else {
            s.put("Product", name);
        }
        if let Some(mib) = product.and_then(|p| p.vram_mib)
            && self.read(dir, "mem_info_vram_total").is_empty()
        {
            s.put("VRAM", format!("{mib:.0} MiB"));
        }
        s.put(
            "Boot display",
            binary(&self.read(dir, "boot_vga"), "No", "Yes"),
        );
        for (key, file) in [
            ("VRAM", "mem_info_vram_total"),
            ("GTT", "mem_info_gtt_total"),
            ("CPU-visible VRAM", "mem_info_vis_vram_total"),
        ] {
            if let Some(n) = decimal(&self.read(dir, file), 1, 1 << 60) {
                s.put(key, capacity(n));
            }
        }
        s.put("VRAM vendor", self.read(dir, "mem_info_vram_vendor"));
        s.put("VBIOS", self.read(dir, "vbios_version"));
        s.put("VBIOS build", self.read(dir, "vbios_build"));
        // Drop the active marker; these are advertised states, not live clocks.
        for (key, file) in [
            ("Core clock states", "pp_dpm_sclk"),
            ("Memory clock states", "pp_dpm_mclk"),
            ("SoC clock states", "pp_dpm_socclk"),
            ("Fabric clock states", "pp_dpm_fclk"),
        ] {
            let data = self.read(dir, file);
            let mut states = Vec::new();
            for line in data.lines() {
                if let Some(c) =
                    re!(r"^[0-9]{1,3}:[ \t]*([0-9]{1,6})[ \t]*[Mm][Hh][Zz](?:[ \t]*\*)?$")
                        .captures(line.trim())
                    && let Some(mhz) = decimal(&c[1], 1, 100000)
                    && !states.contains(&mhz.to_string())
                {
                    states.push(mhz.to_string());
                }
            }
            if !states.is_empty() {
                s.put(key, format!("{} MHz", states.join(", ")));
            }
        }
        if let Some(card) = &dev.card {
            for (key, file) in [
                ("GT minimum", "gt_RPn_freq_mhz"),
                ("GT efficient", "gt_RP1_freq_mhz"),
                ("GT maximum", "gt_RP0_freq_mhz"),
                ("GT boost", "gt_boost_freq_mhz"),
            ] {
                if let Some(n) = decimal(&self.read(card, file), 1, 100000) {
                    s.put(key, format!("{n} MHz"));
                }
            }
        }
    }
}

// KFD topology uses a PCI domain plus a packed bus/device/function. The
// node index and DRM minor are not stable IDs. Reject ambiguous partitions.
fn property(data: &str, key: &str, high: u64) -> Option<u64> {
    let mut lines = data
        .lines()
        .map(str::split_whitespace)
        .filter(|p| p.clone().next() == Some(key));
    let mut parts = lines.next()?;
    let n = decimal(parts.nth(1)?, 0, high)?;
    (parts.next().is_none() && lines.next().is_none()).then_some(n)
}

impl Scan<'_> {
    fn compute(&mut self, devices: &[Pci]) {
        let mut cards = std::collections::BTreeMap::new();
        for node in self.paths("class/kfd/kfd/topology/nodes") {
            if decimal(super::name(&node), 0, 65535).is_none() {
                continue;
            }
            let raw = self.read(&node, "properties");
            let num = |key| property(&raw, key, 65535);
            let (Some(domain), Some(loc), Some(4098), Some(id)) = (
                num("domain"),
                num("location_id"),
                num("vendor_id"),
                num("device_id"),
            ) else {
                continue;
            };
            let slot = format!(
                "{domain:04x}:{:02x}:{:02x}.{}",
                loc >> 8,
                (loc >> 3) & 31,
                loc & 7
            );
            cards
                .entry(slot)
                .and_modify(|pair| *pair = None)
                .or_insert(Some((node, raw, id)));
        }
        for gpu in devices.iter().filter(|d| d.kind == "gpu") {
            let Some(Some((node, raw, id))) = cards.remove(&gpu.slot) else {
                continue;
            };
            if id == 0
                || id == 65535
                || self.read(&gpu.dir, "vendor") != "0x1002"
                || self.read(&gpu.dir, "device").to_ascii_lowercase() != format!("0x{id:04x}")
                || !self.awake(&gpu.dir, false)
            {
                continue;
            }
            let mut s = Section::new("gpu", format!("AMD compute {}", gpu.slot));
            if let Some(v @ 1..) = property(&raw, "gfx_target_version", 999999) {
                s.put("GFX target version", v.to_string());
            }
            if let Some(n @ 1..) = property(&raw, "simd_count", 65535)
                && let Some(per @ 1..) = property(&raw, "simd_per_cu", 128)
                && n % per == 0
            {
                s.put("Compute units", (n / per).to_string());
                s.put("SIMDs per CU", per.to_string());
            }
            if let Some(w @ (32 | 64)) = property(&raw, "wave_front_size", 64) {
                s.put("Wavefront size", w.to_string());
            }
            // Public and private framebuffer banks can refer to the same bus.
            let mut banks = std::collections::BTreeSet::new();
            for bank in self.paths(&format!(
                "class/kfd/kfd/topology/nodes/{}/mem_banks",
                super::name(&node)
            )) {
                if decimal(super::name(&bank), 0, 65535).is_none() {
                    continue;
                }
                let b = self.read(&bank, "properties");
                if matches!(property(&b, "heap_type", 5), Some(1 | 2)) {
                    banks.insert((
                        property(&b, "width", 65536),
                        property(&b, "mem_clk_max", 100000),
                    ));
                }
            }
            if banks.len() == 1
                && let Some((width, clock)) = banks.pop_first()
            {
                if let Some(n @ 1..) = width {
                    s.put("VRAM bus width", format!("{n} bits"));
                }
                if let Some(n @ 1..) = clock {
                    s.put("Memory clock maximum", format!("{n} MHz"));
                }
            }
            self.add(s);
        }
    }
}

// DRM exports cached EDID. Decode only checksummed base-block model fields;
// neither the numeric serial nor text descriptors other than 0xfc are labels.
fn edid(s: &mut Section, data: &[u8]) {
    let Some(b) = data.get(..128) else { return };
    if b[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || b[18] != 1
        || b[19] > 4
        || b.iter().fold(0u8, |sum, n| sum.wrapping_add(*n)) != 0
    {
        return;
    }
    s.put("EDID", format!("1.{}", b[19]));
    let code = u16::from_be_bytes([b[8], b[9]]);
    let letters = [10, 5, 0].map(|shift| ((code >> shift) & 31) as u8);
    if code < 0x8000 && letters.iter().all(|l| (1..=26).contains(l)) {
        s.put(
            "Manufacturer",
            letters
                .map(|v| char::from(b'A' - 1 + v))
                .iter()
                .collect::<String>(),
        );
    }
    s.put(
        "Product code",
        format!("0x{:04x}", u16::from_le_bytes([b[10], b[11]])),
    );
    for d in b[54..126].as_chunks::<18>().0 {
        if d[..5] == [0, 0, 0, 0xfc, 0] {
            let model = d[5..]
                .split(|c| matches!(c, 0 | b'\n'))
                .next()
                .unwrap_or_default();
            if model.iter().all(|v| (32..=126).contains(v)) {
                s.put("Model", String::from_utf8_lossy(model));
                break;
            }
        }
    }
    if (1..=120).contains(&b[17]) {
        s.put(
            if b[16] == 255 {
                "Model year"
            } else {
                "Manufacture year"
            },
            (1990 + u16::from(b[17])).to_string(),
        );
    }
    if b[21] > 0 && b[22] > 0 {
        s.put("Size", format!("{} x {} cm", b[21], b[22]));
    }
    let depth = (b[20] >> 4) & 7;
    if b[19] == 4 && b[20] & 0x80 != 0 && (1..=6).contains(&depth) {
        s.put(
            "Digital input depth",
            format!("{} bits per channel", 4 + depth * 2),
        );
    }
    // First detailed timing, not necessarily the current or native mode.
    let d = &b[54..72];
    let h = u16::from(d[2]) + (u16::from(d[4] >> 4) << 8);
    let v = u16::from(d[5]) + (u16::from(d[7] >> 4) << 8);
    if d[..2] != [0, 0] && d[17] & 128 == 0 && h > 0 && v > 0 {
        s.put("First detailed timing", format!("{h}x{v}"));
    }
}

impl Scan<'_> {
    fn displays(&mut self) {
        for path in self.paths("class/drm") {
            let name = super::name(&path);
            let Some(parts) =
                re!(r"^(card[0-9]{1,5})-[A-Za-z0-9-]{1,40}-[0-9]{1,5}$").captures(name)
            else {
                continue;
            };
            let card = self.sys.join("class/drm").join(&parts[1]);
            if [&path, &path.join("device"), &card, &card.join("device")]
                .iter()
                .any(|dir| resolve(dir, &self.sys).is_some_and(|p| !self.awake(&p, true)))
                || self.read(&path, "status") != "connected"
            {
                continue;
            }
            let mut s = Section::new("display", format!("Display {name}"));
            s.put("Status", "connected");
            let enabled = self.read(&path, "enabled");
            if matches!(enabled.as_str(), "enabled" | "disabled") {
                s.put("Enabled", enabled);
            }
            if let Some(data) = attribute(&self.sys, &path.join("edid"), 32768) {
                edid(&mut s, &data);
            }
            let modes = self.read(&path, "modes");
            let mut seen = std::collections::HashSet::new();
            let mut list = String::new();
            let mut key = "Modes".to_owned();
            let mut number = 1;
            for mode in modes.lines().map(str::trim) {
                let Some(c) = re!(r"^([1-9][0-9]{0,4})x([1-9][0-9]{0,4})i?$").captures(mode) else {
                    continue;
                };
                if decimal(&c[1], 1, 65535).is_none()
                    || decimal(&c[2], 1, 65535).is_none()
                    || !seen.insert(mode)
                {
                    continue;
                }
                if list.len() + mode.len() + 2 > 120 {
                    s.put(&key, &list);
                    list.clear();
                    number += 1;
                    key = format!("Modes {number}");
                }
                if !list.is_empty() {
                    list.push_str(", ");
                }
                list.push_str(mode);
            }
            s.put(&key, list);
            self.add(s);
        }
    }

    fn disks(&mut self) {
        let mut paths = self.paths("class/block");
        if paths.is_empty() {
            paths = self.paths("block");
        }
        for path in paths {
            let disk = super::name(&path);
            let Some(parts) = re!(r"^(?:[hsv]d[a-z]{1,4}|xvd[a-z]{1,4}|dasd[a-z]{1,4}|(nvme[0-9]{1,6})(?:c[0-9]{1,6})?n[0-9]{1,8}|(?:mmcblk|pmem|sr)[0-9]{1,6})$").captures(disk) else { continue };
            if path.join("partition").exists() {
                continue;
            }
            let mut s = Section::new("storage", format!("Disk {disk}"));
            let mut sources = vec![path.join("device")];
            if let Some(ctrl) = parts.get(1) {
                sources.push(self.sys.join("class/nvme").join(ctrl.as_str()));
            }
            let devices = sources
                .iter()
                .filter_map(|p| resolve(p, &self.sys))
                .collect::<Vec<_>>();
            if self.awake(&path, true) && devices.iter().all(|p| self.awake(p, true)) {
                for (key, files) in [
                    ("Vendor", &["vendor"][..]),
                    ("Model", &["model", "name"]),
                    ("Firmware", &["firmware_rev", "rev", "fwrev"]),
                    ("Transport", &["transport"]),
                ] {
                    if let Some(v) = devices
                        .iter()
                        .flat_map(|p| files.iter().map(|f| self.read(p, f)))
                        .find(|v| !v.is_empty())
                    {
                        s.put(key, v);
                    }
                }
                if let Some(dev) = devices.first() {
                    self.driver(&mut s, dev);
                }
            }
            // Linux reports disk size in 512-byte units even for 4Kn media.
            if let Some(n) = decimal(&self.read(&path, "size"), 1, u64::MAX / 512) {
                s.put("Capacity", capacity(n * 512));
            }
            for (key, file) in [
                ("Logical sector", "queue/logical_block_size"),
                ("Physical sector", "queue/physical_block_size"),
            ] {
                if let Some(n) = decimal(&self.read(&path, file), 512, 1 << 20)
                    && n.is_power_of_two()
                {
                    s.put(key, format!("{n} B"));
                }
            }
            for (key, file) in [
                ("Rotational", "queue/rotational"),
                ("Removable", "removable"),
                ("Read-only", "ro"),
            ] {
                s.put(key, binary(&self.read(&path, file), "No", "Yes"));
            }
            let cache = self.read(&path, "queue/write_cache");
            if matches!(cache.as_str(), "write back" | "write through") {
                s.put("Write cache", cache);
            }
            if let Some(n) = decimal(&self.read(&path, "queue/discard_max_bytes"), 1, u64::MAX) {
                s.put("Discard maximum", capacity(n));
            }
            self.add(s);
        }
    }
}

impl Scan<'_> {
    fn network(&mut self) {
        let mut index = 0;
        for path in self.paths("class/net") {
            // Virtual interfaces have no physical device. Never use the interface
            // name as a label: some naming schemes encode a hardware address.
            let Some(dev) = resolve(&path.join("device"), &self.sys) else {
                continue;
            };
            index += 1;
            let mut s = Section::new("network", format!("Network adapter {index}"));
            let wireless = resolve(&path.join("wireless"), &self.sys).is_some()
                || resolve(&path.join("phy80211"), &self.sys).is_some();
            let kind = match self.read(&path, "type").as_str() {
                _ if wireless => "Wi-Fi",
                "1" => "Ethernet",
                "32" => "InfiniBand",
                "280" => "CAN",
                "512" => "PPP",
                _ => "",
            };
            s.put("Type", kind);
            self.driver(&mut s, &dev);
            if pci_slot(super::name(&dev)) {
                s.put("PCI function", super::name(&dev));
            }
            let state = self.read(&path, "operstate");
            if matches!(
                state.as_str(),
                "up" | "down" | "dormant" | "testing" | "lowerlayerdown" | "notpresent"
            ) {
                s.put("Link state", &state);
            }
            if state == "up" && self.awake(&dev, false) {
                if let Some(n) = decimal(&self.read(&path, "speed"), 1, 10_000_000) {
                    s.put("Speed", format!("{n} Mb/s"));
                }
                let duplex = self.read(&path, "duplex");
                if matches!(duplex.as_str(), "full" | "half") {
                    s.put("Duplex", duplex);
                }
            }
            if let Some(n) = decimal(&self.read(&path, "mtu"), 1, 1 << 20) {
                s.put("MTU", n.to_string());
            }
            self.add(s);
        }
    }

    fn audio(&mut self) {
        let paths = self.paths("class/sound");
        let mut codecs = std::collections::BTreeMap::<String, Vec<_>>::new();
        for path in paths
            .iter()
            .cloned()
            .chain(self.paths("bus/hdaudio/devices"))
        {
            if let Some(c) =
                re!(r"^(?:hw|hdaudio)C([0-9]{1,4})D([0-9]{1,3})$").captures(super::name(&path))
            {
                codecs
                    .entry(c[1].to_owned())
                    .or_default()
                    .push((c[2].to_owned(), path));
            }
        }
        for path in paths {
            let Some(card) = re!(r"^card([0-9]{1,4})$").captures(super::name(&path)) else {
                continue;
            };
            let mut s = Section::new("audio", format!("Sound card {}", &card[1]));
            s.put("Card", token(&self.read(&path, "id")));
            if let Some(dev) = resolve(&path.join("device"), &self.sys) {
                self.driver(&mut s, &dev);
                if pci_slot(super::name(&dev)) {
                    s.put("PCI function", super::name(&dev));
                }
                if !self.awake(&dev, true) {
                    self.add(s);
                    continue;
                }
            }
            for (number, dir) in codecs.remove(&card[1]).unwrap_or_default() {
                let key = format!("Codec {number}");
                if s.fields.iter().any(|f| f[0] == key) {
                    continue;
                }
                let vendor = self.read(&dir, "vendor_name");
                let name = self.read(&dir, "chip_name");
                if !name.is_empty() {
                    s.put(&key, format!("{vendor} {name}").trim());
                }
            }
            self.add(s);
        }
    }

    fn usb(&mut self) {
        for path in self.paths("bus/usb/devices") {
            let name = super::name(&path);
            if !re!(r"^[0-9]{1,4}-[0-9]{1,3}(?:\.[0-9]{1,3}){0,6}$").is_match(name) {
                continue;
            }
            let vendor = self.read(&path, "idVendor").to_ascii_lowercase();
            let product = self.read(&path, "idProduct").to_ascii_lowercase();
            if ![&vendor, &product]
                .iter()
                .all(|v| re!(r"^[0-9a-f]{4}$").is_match(v))
            {
                continue;
            }
            if self.sections.len() == 64 || self.remaining == 0 {
                self.truncated = true;
                break;
            }
            let mut s = Section::new("usb", format!("USB {name}"));
            s.put("USB ID", format!("{vendor}:{product}"));
            self.attrs(
                &mut s,
                &path,
                &[("Manufacturer", "manufacturer"), ("Product", "product")],
            );
            let speed = self.read(&path, "speed");
            if matches!(
                speed.as_str(),
                "1.5" | "12" | "480" | "5000" | "10000" | "20000" | "40000" | "80000" | "120000"
            ) {
                s.put("Speed", format!("{speed} Mb/s"));
            }
            let version = self.read(&path, "version");
            if re!(r"^[1-9]\.[0-9]{2}$").is_match(&version) {
                s.put("USB version", version);
            }
            for (key, file, width) in [
                ("Device release", "bcdDevice", 4),
                ("Device class", "bDeviceClass", 2),
            ] {
                let hex = self.read(&path, file).to_ascii_lowercase();
                if hex.len() == width && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    s.put(key, format!("0x{hex}"));
                }
            }
            if let Some(n) = decimal(&self.read(&path, "bNumInterfaces"), 1, 255) {
                s.put("Interfaces", n.to_string());
            }
            if let Some(n) = self
                .read(&path, "bMaxPower")
                .strip_suffix("mA")
                .and_then(|v| decimal(v.trim(), 0, 10000))
            {
                s.put("Declared maximum", format!("{n} mA"));
            }
            self.add(s);
        }
    }

    fn batteries(&mut self) {
        let mut index = 0;
        for path in self.paths("class/power_supply") {
            if self.read(&path, "type") != "Battery" || self.read(&path, "present") == "0" {
                continue;
            }
            index += 1;
            let mut s = Section::new("battery", format!("Battery {index}"));
            self.attrs(
                &mut s,
                &path,
                &[
                    ("Manufacturer", "manufacturer"),
                    ("Model", "model_name"),
                    ("Technology", "technology"),
                ],
            );
            for (key, file, unit) in [
                ("Design energy", "energy_full_design", "Wh"),
                ("Full energy", "energy_full", "Wh"),
                ("Design charge", "charge_full_design", "Ah"),
                ("Full charge", "charge_full", "Ah"),
                ("Design minimum", "voltage_min_design", "V"),
                ("Design maximum", "voltage_max_design", "V"),
            ] {
                if let Some(n) = decimal(&self.read(&path, file), 1, 1_000_000_000_000) {
                    s.put(key, scaled(n, 6, unit));
                }
            }
            if let Some(n) = decimal(&self.read(&path, "cycle_count"), 0, 10_000_000) {
                s.put("Cycle count", n.to_string());
            }
            self.add(s);
        }
    }
}

pub(super) fn collect(system: &Path, products: &super::gpu::Products) -> (Vec<Section>, bool) {
    let sys = system.join("sys");
    if sys.is_symlink() {
        return (vec![], false);
    }
    let mut scan = Scan {
        products,
        sys,
        sections: vec![],
        remaining: 512,
        truncated: false,
    };
    scan.system();
    scan.cpu(system);
    scan.board();
    scan.throttle();
    scan.edac();
    // AER also covers bridges outside the selected PCI inventory roles.
    let pci: Vec<_> = scan
        .paths("bus/pci/devices")
        .into_iter()
        .filter(|p| pci_slot(super::name(p)))
        .collect();
    let devices = scan.devices(&pci);
    scan.pci(&devices, "gpu");
    scan.compute(&devices);
    scan.displays();
    scan.disks();

    scan.pci(&devices, "storage");
    scan.network();
    scan.audio();
    scan.usb();
    scan.batteries();
    scan.aer(&pci);
    scan.pci(&devices, "pci");

    (scan.sections, scan.truncated)
}

#[cfg(test)]
mod tests {
    use super::super::Collector;
    use serde_json::{Value, json};
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;

    struct Rig(TempDir);
    impl Rig {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }
        fn put(&self, path: &str, attrs: &[(&str, &str)]) -> PathBuf {
            let path = self.0.path().join("sys").join(path);
            fs::create_dir_all(&path).unwrap();
            for (file, value) in attrs {
                fs::write(path.join(file), value).unwrap();
            }
            path
        }
        fn snapshot(&self) -> Value {
            json!(Collector::at(self.0.path()).snapshot())
        }
    }

    #[test]
    fn empty_hardware_is_omitted() {
        assert!(Rig::new().snapshot().get("hardware").is_none());
    }

    #[test]
    fn health_edac_uses_real_slot_indices_and_preserves_zero() {
        let t = Rig::new();
        let base = "devices/system/edac/mc/mc3";
        t.put(
            base,
            &[
                ("ce_count", "7"),
                ("ue_count", "0"),
                ("seconds_since_reset", "96"),
            ],
        );
        t.put(
            &format!("{base}/dimm5"),
            &[
                ("dimm_label", "Channel A"),
                ("dimm_ce_count", "3"),
                ("dimm_ue_count", "0"),
            ],
        );
        t.put(
            &format!("{base}/rank9"),
            &[("dimm_label", "aa:bb:cc:dd:ee:ff"), ("dimm_ue_count", "1")],
        );
        t.put(
            &format!("{base}/dimm6"),
            &[("dimm_label", "label only"), ("dimm_ce_count", "-1")],
        );
        t.put(&format!("{base}x"), &[("ce_count", "11")]);
        assert_eq!(
            t.snapshot()["hardware"],
            json!([{
                "kind":"memory", "title":"EDAC memory errors mc3", "fields":[
                    ["Corrected","7"],["Uncorrected","0"],["Time since reset","96 s"],
                    ["DIMM 5","Channel A"],["DIMM 5 corrected","3"],["DIMM 5 uncorrected","0"],
                    ["Rank 9 uncorrected","1"]]
            }])
        );
    }

    #[test]
    fn health_edac_keeps_the_last_slot_on_large_controllers() {
        let t = Rig::new();
        let base = "devices/system/edac/mc/mc0";
        t.put(
            base,
            &[
                ("ce_count", "0"),
                ("ue_count", "1"),
                ("seconds_since_reset", "4"),
            ],
        );
        for i in 0..8 {
            t.put(
                &format!("{base}/dimm{i}"),
                &[
                    ("dimm_ce_count", "0"),
                    ("dimm_ue_count", if i == 7 { "1" } else { "0" }),
                    ("dimm_label", &format!("Slot {i}")),
                ],
            );
        }
        let data = t.snapshot();
        assert_eq!(data["truncated"], false);
        assert_eq!(
            data["hardware"][1]["fields"][2],
            json!(["DIMM 7 uncorrected", "1"])
        );
    }

    #[test]
    fn health_aer_uses_named_message_totals_and_separate_root_port_counts() {
        let t = Rig::new();
        t.put(
            "bus/pci/devices/0001:04:1f.2",
            &[
                (
                    "aer_dev_correctable",
                    "Receiver Error 4\nBad TLP 3\nTOTAL_ERR_COR 5\n",
                ),
                ("aer_dev_nonfatal", "TOTAL_ERR_NONFATAL 0"),
                ("aer_dev_fatal", "TOTAL_ERR_FATAL 1"),
                ("aer_rootport_total_err_cor", "8"),
                ("aer_rootport_total_err_nonfatal", "2"),
            ],
        );
        t.put(
            "bus/pci/devices/0000:00:20.0",
            &[("aer_dev_fatal", "TOTAL_ERR_FATAL 7")],
        );
        t.put(
            "bus/pci/devices/0000:04:01.0",
            &[("aer_dev_correctable", "TOTAL_ERR_COR 0")],
        );
        assert_eq!(
            t.snapshot()["hardware"],
            json!([{
                "kind":"pci", "title":"PCIe AER errors 0001:04:1f.2", "fields":[
                    ["Correctable","5"],["Fatal","1"],["Root port correctable","8"],["Root port non-fatal","2"]]
            }])
        );
    }

    #[test]
    fn health_ignores_malformed_or_unreadable_counters() {
        let t = Rig::new();
        let mc = t.put(
            "devices/system/edac/mc/mc0",
            &[
                ("seconds_since_reset", "9"),
                ("ue_count", "18446744073709551616"),
            ],
        );
        std::os::unix::fs::symlink(mc.join("seconds_since_reset"), mc.join("ce_count")).unwrap();
        let pci = "bus/pci/devices/0000:00:01.0";
        t.put(
            pci,
            &[
                (
                    "aer_dev_correctable",
                    "Bad TLP 1\nTOTAL_ERR_COR 1\nTOTAL_ERR_COR 2",
                ),
                ("aer_dev_nonfatal", "TOTAL_ERR_FATAL 6"),
                ("aer_dev_fatal", "Bad DLLP 3\nTOTAL_ERR_FATAL 2 trailing"),
                ("aer_rootport_total_err_cor", "-4"),
            ],
        );
        assert!(t.snapshot().get("hardware").is_none());
        t.put(pci, &[("aer_dev_fatal", "TOTAL_ERR_FATAL 8")]);
        t.put(&format!("{pci}/power"), &[("runtime_status", "suspended")]);
        assert!(t.snapshot().get("hardware").is_none());
    }

    #[test]
    fn health_throttle_peaks_do_not_sum_broadcast_counters() {
        let t = Rig::new();
        for cpu in [2, 10] {
            t.put(
                &format!("devices/system/cpu/cpu{cpu}/thermal_throttle"),
                &[
                    ("package_throttle_count", "5"),
                    ("core_throttle_count", &cpu.to_string()),
                    ("core_throttle_total_time_ms", "9"),
                    ("package_throttle_max_time_ms", "0"),
                    ("core_power_limit_count", "-2"),
                    ("package_power_limit_count", "4"),
                ],
            );
        }
        t.put(
            "devices/system/cpu/cpu0extra/thermal_throttle",
            &[("core_throttle_count", "999")],
        );
        assert_eq!(
            t.snapshot()["hardware"],
            json!([{
                "kind":"cpu", "title":"CPU throttle history (max per counter)", "fields":[
                    ["Core thermal events","10 (CPU 10)"],["Core thermal time","9 ms (CPU 2)"],
                    ["Package thermal events","5 (CPU 2)"],["Package longest event","0 ms (CPU 2)"],
                    ["Package power limit events","4 (CPU 2)"]]
            }])
        );
    }

    #[test]
    fn cpu_capabilities_and_distinct_policy_limits() {
        let rig = Rig::new();
        rig.put("../proc", &[("cpuinfo", "processor : 0\nflags : vmx hypervisor\naddress sizes : 46 bits physical, 48 bits virtual\n\nprocessor : 1\nflags : svm\n")]);
        rig.put("devices/system/cpu/intel_pstate", &[("no_turbo", "0")]);
        rig.put(
            "devices/system/cpu/cpufreq/policy10",
            &[
                ("base_frequency", "3200500"),
                ("cpuinfo_min_freq", "800000"),
                ("cpuinfo_max_freq", "4800000"),
                ("scaling_max_freq", "3600000"),
                ("scaling_min_freq", "-1"),
                ("scaling_driver", "intel_pstate"),
                ("scaling_governor", "powersave"),
                ("energy_performance_preference", "balance_power"),
            ],
        );
        rig.put(
            "devices/system/cpu/cpufreq/policy2",
            &[
                ("base_frequency", "3200500"),
                ("cpuinfo_min_freq", "800000"),
                ("cpuinfo_max_freq", "4800000"),
                ("scaling_max_freq", "3600000"),
                ("scaling_min_freq", "-1"),
                ("scaling_driver", "intel_pstate"),
                ("scaling_governor", "powersave"),
                ("energy_performance_preference", "balance_power"),
            ],
        );
        rig.put("devices/system/cpu/cpufreq/policy3", &[("base_frequency", "1800000"), ("cpuinfo_max_freq", "9999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999"), ("scaling_governor", "!invalid")]);
        let snapshot = rig.snapshot();
        assert_eq!(
            snapshot["hardware"],
            json!([
                {"kind": "cpu", "title": "CPU capabilities and control", "fields": [
                    ["Virtualization flags", "VT-x, Hypervisor"],
                    ["Address sizes", "46 bits physical, 48 bits virtual"],
                    ["Intel Turbo", "Enabled"]]},
                {"kind": "cpu", "title": "CPU frequency policy", "fields": [
                    ["Policies", "2, 10"], ["Driver", "intel_pstate"], ["Governor", "powersave"],
                    ["Energy preference", "balance_power"], ["Base frequency", "3200.5 MHz"],
                    ["Hardware minimum", "800 MHz"], ["Hardware maximum", "4800 MHz"],
                    ["Policy maximum", "3600 MHz"]]},
                {"kind": "cpu", "title": "CPU frequency policy", "fields": [
                    ["Policies", "3"], ["Base frequency", "1800 MHz"]]},
            ])
        );
        assert_eq!(snapshot["truncated"], false);
    }

    #[test]
    fn headless_gpu_links_clocks_and_sleep() {
        let rig = Rig::new();
        rig.put(
            "bus/pci/devices/0001:02:00.0",
            &[
                ("class", "0x030200"),
                ("vendor", "0x1002"),
                ("device", "0x73bf"),
                ("revision", "0xc1"),
                ("subsystem_vendor", "0x1234"),
                ("subsystem_device", "0xabcd"),
                ("current_link_speed", "8.0 GT/s PCIe"),
                ("current_link_width", "8"),
                ("max_link_speed", "16.0 GT/s PCIe"),
                ("max_link_width", "16"),
                ("mem_info_vram_total", "8589934592"),
                ("mem_info_gtt_total", "2147483648"),
                ("vbios_version", "V7"),
                ("pp_dpm_sclk", "0: 500Mhz\n1: 2200Mhz *\n2: -10Mhz"),
                ("pp_dpm_mclk", "0: 1000MHz *"),
                ("unique_id", "PRIVATE"),
            ],
        );
        rig.put(
            "bus/pci/devices/0001:02:00.0/power",
            &[("runtime_status", "active")],
        );
        rig.put("bus/pci/drivers/amdgpu/module", &[("version", "1.2")]);
        let device = rig.0.path().join("sys/bus/pci/devices/0001:02:00.0");
        std::os::unix::fs::symlink(
            rig.0.path().join("sys/bus/pci/drivers/amdgpu"),
            device.join("driver"),
        )
        .unwrap();
        let snapshot = rig.snapshot();
        assert_eq!(
            snapshot["hardware"],
            json!([
                {"kind": "gpu", "title": "AMD GPU 0001:02:00.0", "fields": [
                    ["PCI ID", "1002:73bf"], ["Subsystem ID", "1234:abcd"], ["Revision", "0xc1"],
                    ["PCI class", "0x030200"], ["Driver", "amdgpu"], ["Driver version", "1.2"],
                    ["Runtime power", "active"], ["PCIe current", "8.0 GT/s x8"],
                    ["PCIe maximum", "16.0 GT/s x16"], ["VRAM", "8 GiB"], ["GTT", "2 GiB"],
                    ["VBIOS", "V7"], ["Core clock states", "500, 2200 MHz"],
                    ["Memory clock states", "1000 MHz"]]},
            ])
        );
        assert_eq!(snapshot["truncated"], false);
        rig.put(
            "bus/pci/devices/0001:02:00.0/power",
            &[("runtime_status", "suspended")],
        );
        let sleeping = rig.snapshot();
        let rows = sleeping["hardware"][0]["fields"].as_array().unwrap();
        assert_eq!(
            &rows[..6],
            &snapshot["hardware"][0]["fields"].as_array().unwrap()[..6]
        );
        assert_eq!(&rows[6..], &[json!(["Runtime power", "suspended"])]);
    }

    #[test]
    fn display_validates_edid_and_ignores_serial() {
        let rig = Rig::new();
        rig.put(
            "class/drm/card0-DP-1",
            &[
                ("status", "connected"),
                ("enabled", "enabled"),
                ("modes", "1920x1080\n1920x1080\ninvalid\n800x600\n"),
            ],
        );
        rig.put("class/drm/card0-DP-2", &[("status", "disconnected")]);
        let mut edid = [0u8; 128];
        edid[..16].copy_from_slice(&[
            0, 255, 255, 255, 255, 255, 255, 0, 0x10, 0xac, 0x34, 0x12, 1, 2, 3, 4,
        ]);
        edid[18..23].copy_from_slice(&[1, 4, 0, 52, 29]);
        edid[57..65].copy_from_slice(b"\xfc\0Panel\n");
        edid[75..85].copy_from_slice(b"\xff\0PRIVATE\n");
        edid[127] = edid.iter().fold(0u8, |a, b| a.wrapping_sub(*b));
        let file = rig.0.path().join("sys/class/drm/card0-DP-1/edid");
        fs::write(&file, edid).unwrap();
        let snapshot = rig.snapshot();
        assert_eq!(
            snapshot["hardware"],
            json!([
                {"kind": "display", "title": "Display card0-DP-1", "fields": [
                    ["Status", "connected"], ["Enabled", "enabled"], ["EDID", "1.4"],
                    ["Manufacturer", "DEL"], ["Product code", "0x1234"], ["Model", "Panel"],
                    ["Size", "52 x 29 cm"], ["Modes", "1920x1080, 800x600"]]},
            ])
        );
        assert_eq!(snapshot["truncated"], false);
        edid[127] ^= 1;
        fs::write(file, edid).unwrap();
        let invalid = rig.snapshot();
        assert_eq!(
            invalid["hardware"][0]["fields"].as_array().unwrap().len(),
            3
        );
    }

    #[test]
    fn whole_disks_and_controllers() {
        let rig = Rig::new();
        rig.put(
            "class/block/nvme0n1",
            &[("size", "2097152"), ("removable", "0")],
        );
        rig.put(
            "class/block/nvme0n1/queue",
            &[
                ("logical_block_size", "4096"),
                ("physical_block_size", "4096"),
                ("rotational", "0"),
            ],
        );
        rig.put(
            "class/nvme/nvme0",
            &[
                ("model", "Fast SSD"),
                ("firmware_rev", "F1"),
                ("serial", "PRIVATE"),
                ("transport", "pcie"),
            ],
        );
        rig.put(
            "class/block/nvme0n1p1",
            &[("size", "42"), ("partition", "1")],
        );
        rig.put("class/block/sda", &[("size", "9223372036854775808")]);
        rig.put("class/block/sda/queue", &[("physical_block_size", "513")]);
        rig.put(
            "bus/pci/devices/0000:01:00.0",
            &[
                ("class", "0x010802"),
                ("vendor", "0x144d"),
                ("device", "0xa808"),
            ],
        );
        let snapshot = rig.snapshot();
        assert_eq!(
            snapshot["hardware"],
            json!([
                {"kind": "storage", "title": "Disk nvme0n1", "fields": [
                    ["Model", "Fast SSD"], ["Firmware", "F1"], ["Transport", "pcie"],
                    ["Capacity", "1 GiB"], ["Logical sector", "4096 B"],
                    ["Physical sector", "4096 B"], ["Rotational", "No"], ["Removable", "No"]]},
                {"kind": "storage", "title": "NVMe controller 0000:01:00.0", "fields": [
                    ["PCI ID", "144d:a808"], ["PCI class", "0x010802"]]},
            ])
        );
        assert_eq!(snapshot["truncated"], false);
    }

    #[test]
    fn peripherals_without_private_identifiers() {
        let rig = Rig::new();
        rig.put(
            "class/net/enx112233aabbcc",
            &[
                ("type", "1"),
                ("mtu", "1500"),
                ("operstate", "up"),
                ("speed", "1000"),
                ("duplex", "full"),
                ("address", "PRIVATE"),
            ],
        );
        rig.put("class/net/enx112233aabbcc/device", &[]);
        rig.put("class/net/lo", &[("type", "772"), ("mtu", "65536")]);
        rig.put("class/sound/card1", &[("id", "PCH")]);
        rig.put(
            "class/sound/hwC1D0",
            &[("vendor_name", "Realtek"), ("chip_name", "ALC1220")],
        );
        rig.put(
            "bus/usb/devices/1-3",
            &[
                ("idVendor", "1234"),
                ("idProduct", "beef"),
                ("manufacturer", "Acme"),
                ("product", "Keyboard"),
                ("speed", "12"),
                ("serial", "PRIVATE"),
            ],
        );
        rig.put(
            "bus/usb/devices/1-3:1.0",
            &[("idVendor", "1234"), ("idProduct", "beef")],
        );
        rig.put(
            "class/power_supply/BAT0",
            &[
                ("type", "Battery"),
                ("manufacturer", "Acme"),
                ("model_name", "AA:BB:CC:DD:EE:FF"),
                ("technology", "Li-ion"),
                ("energy_full_design", "60000000"),
                ("energy_full", "55000000"),
                ("cycle_count", "0"),
                ("serial_number", "PRIVATE"),
            ],
        );
        rig.put(
            "bus/pci/devices/0000:02:00.3",
            &[
                ("class", "0x0c0330"),
                ("vendor", "0x8086"),
                ("device", "0x1234"),
            ],
        );
        let snapshot = rig.snapshot();
        assert_eq!(
            snapshot["hardware"],
            json!([
                {"kind": "network", "title": "Network adapter 1", "fields": [
                    ["Type", "Ethernet"], ["Link state", "up"], ["Speed", "1000 Mb/s"],
                    ["Duplex", "full"], ["MTU", "1500"]]},
                {"kind": "audio", "title": "Sound card 1", "fields": [
                    ["Card", "PCH"], ["Codec 0", "Realtek ALC1220"]]},
                {"kind": "usb", "title": "USB 1-3", "fields": [
                    ["USB ID", "1234:beef"], ["Manufacturer", "Acme"], ["Product", "Keyboard"],
                    ["Speed", "12 Mb/s"]]},
                {"kind": "battery", "title": "Battery 1", "fields": [
                    ["Manufacturer", "Acme"], ["Technology", "Li-ion"], ["Design energy", "60 Wh"],
                    ["Full energy", "55 Wh"], ["Cycle count", "0"]]},
                {"kind": "pci", "title": "USB controller 0000:02:00.3", "fields": [
                    ["PCI ID", "8086:1234"], ["PCI class", "0x0c0330"]]},
            ])
        );
        assert_eq!(snapshot["truncated"], false);
    }

    #[test]
    fn refuse_external_attributes_and_devices() {
        let rig = Rig::new();
        rig.put("class/dmi/id", &[("product_name", "Local")]);
        rig.put(
            "../outside",
            &[
                ("model", "PRIVATE"),
                ("idVendor", "1234"),
                ("idProduct", "5678"),
            ],
        );
        rig.put("bus/usb/devices", &[]);
        rig.put("class/block/sda/device", &[("model", "")]);
        let sys = rig.0.path().join("sys");
        let other = rig.0.path().join("outside");
        std::os::unix::fs::symlink(&other, sys.join("bus/usb/devices/2-1")).unwrap();
        std::os::unix::fs::symlink(other.join("model"), sys.join("class/dmi/id/bios_version"))
            .unwrap();
        fs::write(sys.join("class/block/sda/device/model"), "x".repeat(4097)).unwrap();
        let snapshot = rig.snapshot();
        assert_eq!(
            snapshot["hardware"],
            json!([
                {"kind": "system", "title": "System and chassis", "fields": [
                    ["Product", "Local"]]},
            ])
        );
        assert_eq!(snapshot["truncated"], false);
    }

    #[test]
    fn section_field_and_label_budgets_are_visible() {
        let rig = Rig::new();
        for n in 1..=65 {
            rig.put(
                &format!("bus/usb/devices/1-{n}"),
                &[("idVendor", "0123"), ("idProduct", "5678")],
            );
        }
        let short = rig.snapshot();
        assert_eq!(short["truncated"], true);
        assert_eq!(short["hardware"].as_array().unwrap().len(), 64);
        for n in 1..=65 {
            rig.put(
                &format!("bus/usb/devices/1-{n}"),
                &[
                    ("manufacturer", "vendor"),
                    ("product", "device"),
                    ("speed", "480"),
                    ("version", "2.00"),
                    ("bcdDevice", "0214"),
                    ("bDeviceClass", "09"),
                    ("bNumInterfaces", "2"),
                    ("bMaxPower", "500mA"),
                ],
            );
        }
        let full = rig.snapshot();
        let items = full["hardware"].as_array().unwrap();
        assert_eq!(full["truncated"], true);
        assert_eq!(
            items
                .iter()
                .map(|s| s["fields"].as_array().unwrap().len())
                .sum::<usize>(),
            512
        );
        assert!(
            items
                .iter()
                .all(|s| (1..=24).contains(&s["fields"].as_array().unwrap().len()))
        );
        let one = Rig::new();
        one.put("class/dmi/id", &[("product_name", &"z".repeat(121))]);
        let long = one.snapshot();
        assert_eq!(long["truncated"], true);
        assert_eq!(long["hardware"][0]["fields"][0][1], "z".repeat(120));
    }

    #[test]
    fn unsupported_class_pm_is_not_a_sleeping_parent() {
        let rig = Rig::new();
        let dev = rig.put(
            "devices/0000:01:00.0",
            &[
                ("class", "0x030000"),
                ("vendor", "0x8086"),
                ("device", "0x1234"),
            ],
        );
        let power = rig.put(
            "devices/0000:01:00.0/power",
            &[("runtime_status", "active")],
        );
        let card = rig.put("class/drm/card2", &[("gt_RP0_freq_mhz", "1300")]);
        std::os::unix::fs::symlink(dev, card.join("device")).unwrap();
        rig.put(
            "class/drm/card2/power",
            &[("runtime_status", "unsupported")],
        );
        rig.put(
            "class/drm/card2-HDMI-A-1",
            &[("status", "connected"), ("modes", "1280x720")],
        );
        rig.put(
            "class/block/sdb/power",
            &[("runtime_status", "unsupported")],
        );
        rig.put(
            "class/block/sdb/device",
            &[("model", "Disk B"), ("rev", "12")],
        );
        let active = rig.snapshot();
        let items = active["hardware"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["fields"][3], json!(["GT maximum", "1300 MHz"]));
        assert_eq!(items[1]["fields"][1], json!(["Modes", "1280x720"]));
        assert_eq!(items[2]["fields"][0], json!(["Model", "Disk B"]));
        fs::write(power.join("runtime_status"), "suspending").unwrap();
        let sleeping = rig.snapshot();
        let items = sleeping["hardware"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["fields"].as_array().unwrap().len(), 3);
        assert_eq!(items[1]["kind"], "storage");
    }

    #[test]
    fn sanitize_before_clipping_and_limit_each_section() {
        let rig = Rig::new();
        rig.put(
            "class/dmi/id",
            &[
                ("product_name", "Bo\u{ad}x"),
                (
                    "product_version",
                    &format!("{}aa:bb:cc:dd:ee:ff", "x".repeat(115)),
                ),
            ],
        );
        rig.put("class/sound/card0", &[("id", "Main")]);
        for i in 0..25 {
            rig.put(&format!("class/sound/hwC0D{i}"), &[("chip_name", "Codec")]);
        }
        let snapshot = rig.snapshot();
        assert_eq!(
            snapshot["hardware"][0]["fields"],
            json!([["Product", "Box"]])
        );
        assert_eq!(
            snapshot["hardware"][1]["fields"].as_array().unwrap().len(),
            24
        );
        assert_eq!(snapshot["truncated"], true);
    }

    #[test]
    fn wrap_long_descriptions_without_losing_data() {
        let rig = Rig::new();
        let model = "A".repeat(120);
        rig.put("class/dmi/id", &[("board_name", &format!("X870 {model}"))]);
        let snapshot = rig.snapshot();
        assert_eq!(snapshot["truncated"], false);
        assert_eq!(
            snapshot["hardware"][0]["fields"],
            json!([["Board", "X870"], ["Board (2)", model]])
        );
    }

    #[test]
    fn cached_optional_hardware_wire() {
        let rig = Rig::new();
        let dmi = rig.put(
            "class/dmi/id",
            &[
                ("sys_vendor", " Acme  Corp\n"),
                ("product_name", "Desk\u{202e}top"),
                ("board_name", "B1"),
                ("bios_version", "2.1"),
                ("chassis_type", "9"),
                ("product_uuid", "PRIVATE"),
                ("board_serial", "PRIVATE"),
                ("chassis_asset_tag", "PRIVATE"),
            ],
        );
        let mut collector = Collector::at(rig.0.path());
        let expected = json!([
            {"kind":"system", "title":"System and chassis", "fields":[["Manufacturer","Acme Corp"], ["Product","Desktop"], ["Chassis type","Laptop"]]},
            {"kind":"board", "title":"Motherboard and firmware", "fields":[["Board","B1"], ["BIOS version","2.1"]]}
        ]);
        assert_eq!(json!(collector.snapshot())["hardware"], expected);
        fs::write(dmi.join("board_name"), "changed").unwrap();
        assert_eq!(json!(collector.snapshot())["hardware"], expected);
        assert_ne!(rig.snapshot()["hardware"], expected);
    }
    #[test]
    fn kfd_topology_requires_a_unique_matching_gpu() {
        let rig = Rig::new();
        let card = rig.put(
            "bus/pci/devices/0001:07:00.0",
            &[
                ("class", "0x030000"),
                ("vendor", "0x1002"),
                ("device", "0x73bf"),
                ("mem_info_vram_vendor", "Samsung"),
                ("vbios_build", "2024-06-01"),
            ],
        );
        let props = "location_id 1792\ndomain 1\nvendor_id 4098\ndevice_id 29631\nsimd_count 160\nsimd_per_cu 2\ngfx_target_version 100300\nwave_front_size 32\nunique_id 55555555\n";
        let path = "class/kfd/kfd/topology/nodes/4";
        let node = rig.put(path, &[("properties", props)]);
        rig.put(
            &format!("{path}/mem_banks/0"),
            &[("properties", "heap_type 0\nwidth 32\n")],
        );
        rig.put(
            &format!("{path}/mem_banks/1"),
            &[("properties", "heap_type 1\nwidth 256\nmem_clk_max 1000\n")],
        );
        let snap = rig.snapshot();
        assert!(
            snap["hardware"][0]["fields"]
                .as_array()
                .unwrap()
                .contains(&json!(["VRAM vendor", "Samsung"]))
        );
        assert_eq!(
            snap["hardware"][1],
            json!({"kind":"gpu","title":"AMD compute 0001:07:00.0","fields":[["GFX target version","100300"],["Compute units","80"],["SIMDs per CU","2"],["Wavefront size","32"],["VRAM bus width","256 bits"],["Memory clock maximum","1000 MHz"]]})
        );
        assert!(!snap.to_string().contains("55555555"));
        for bad in [
            props.replace("domain 1", "domain 0"),
            props.replace("29631", "29630"),
            format!("{props}domain 1\n"),
        ] {
            fs::write(node.join("properties"), bad).unwrap();
            assert_eq!(rig.snapshot()["hardware"].as_array().unwrap().len(), 1);
        }
        fs::write(node.join("properties"), props).unwrap();
        let pm = card.join("power");
        fs::create_dir_all(&pm).unwrap();
        fs::write(pm.join("runtime_status"), "suspended").unwrap();
        assert_eq!(rig.snapshot()["hardware"].as_array().unwrap().len(), 1);
        fs::write(pm.join("runtime_status"), "active").unwrap();
        rig.put("class/kfd/kfd/topology/nodes/7", &[("properties", props)]);
        assert_eq!(rig.snapshot()["hardware"].as_array().unwrap().len(), 1);
    }
}
