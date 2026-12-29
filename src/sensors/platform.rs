//! Read-only PCI platform evidence, independent of board calibration and RAM type.
use super::*;
use std::collections::HashMap;

// Keep the full shared family when the PCI ID does not identify a retail model.
fn fallback<'a>(id: &str, role: &'a str) -> &'a str {
    match id {
        "1022:1100" => "K8 HyperTransport",
        "1022:1101" => "K8 Address Map",
        "1022:1102" => "K8 DRAM Controller",
        "1022:1103" => "K8 Miscellaneous Control",
        "8086:1a30" => "845 (Brookdale) host bridge",
        "8086:2560" => "845G/GL/GE/PE MCH",
        "8086:2570" => "865G/PE/P MCH",
        "8086:2578" => "875P/E7210 MCH",
        "8086:2440" => "82801BA LPC",
        "8086:2480" => "82801CA LPC",
        "8086:24c0" => "ICH4/ICH4-L LPC",
        "8086:24cc" => "ICH4-M LPC",
        "8086:24d0" => "ICH5/ICH5R LPC",
        "8086:24dc" => "ICH5 LPC",
        "8086:2443" => "82801BA/BAM SMBus",
        "8086:2483" => "82801CA/CAM SMBus",
        "8086:24c3" => "ICH4/ICH4-L/ICH4-M SMBus",
        "8086:24d3" => "ICH5/ICH5R SMBus",
        "8086:27b8" => "ICH7 LPC",
        "8086:2810" => "ICH8/R LPC",
        "8086:29a0" => "P965/G965 MCH",
        "8086:1d40" | "8086:1d41" => "C600/X79 LPC",
        "8086:1d22" => "C600/X79 SMBus",
        "8086:0e00" => "Xeon E7 v2/Xeon E5 v2/Core i7 DMI2",
        "8086:8d22" => "C610/X99 SMBus",
        _ if id.starts_with("8086:8d4") => "C610/X99 LPC",
        "8086:7a84" => "Z690 eSPI",
        "8086:7a04" => "Z790 eSPI",
        "1002:438d" => "SB600 LPC",
        "1002:439d" => "SB7x0/SB8x0/SB9x0 LPC",
        "1002:4385" => "SBx00 SMBus",
        "1022:780b" | "1022:790b" => "FCH SMBus",
        "1022:780e" | "1022:790e" => "FCH LPC",
        "1022:1450" => "Family 17h (00h-0fh) Root Complex",
        "1022:1480" => "Starship/Matisse Root Complex",
        "1022:14d8" => "Raphael/Granite Ridge Root Complex",
        _ => role,
    }
}

fn names(system: &Path, devices: &HashMap<&str, String>) -> HashMap<String, String> {
    let mut result = HashMap::new();
    for directory in [
        "usr/share/hwdata",
        "usr/share/misc",
        "usr/share",
        "var/lib/pciutils",
    ] {
        let Ok(data) = bytes(&system.join(directory).join("pci.ids"), 4 << 20) else {
            continue;
        };
        if data.is_empty() {
            continue;
        }
        let mut vendor = String::new();
        for line in String::from_utf8_lossy(&data).lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if !line.starts_with('\t') {
                vendor = line
                    .split_once(' ')
                    .filter(|(id, _)| id.len() == 4)
                    .map(|(id, _)| id.to_ascii_lowercase())
                    .unwrap_or_default();
            } else if !line.starts_with("\t\t")
                && !vendor.is_empty()
                && let Some((id, title)) = line[1..].split_once(' ')
                && id.len() == 4
            {
                // A second tab denotes a subsystem, not the bridge itself.
                let key = format!("{vendor}:{}", id.to_ascii_lowercase());
                if devices.values().any(|d| d == &key) {
                    result.insert(key, clean(title));
                }
            }
        }
        break;
    }
    result
}

pub(super) struct Platform {
    chipset: String,
    bridges: String,
}

impl Platform {
    pub(super) fn detect(system: &Path) -> Option<Self> {
        let root = system.join("sys");
        let mut devices = HashMap::new();
        // Pick one representative of each class in stable PCI address order.
        for path in entries(root.join("bus/pci/devices")) {
            if !re!(r"^[0-9a-f]{4}:[0-9a-f]{2}:[01][0-9a-f]\.[0-7]$").is_match(name(&path))
                || resolve(&path, &root).is_none()
            {
                continue;
            }
            let class = text(path.join("class")).to_ascii_lowercase();
            if !re!(r"^0x[0-9a-f]{6}$").is_match(&class) {
                continue;
            }
            let role = match &class[2..6] {
                "0601" => "ISA bridge",
                "0c05" => "SMBus",
                "0600" => "host bridge",
                _ => continue,
            };
            if devices.contains_key(role) {
                continue;
            }
            let vendor = text(path.join("vendor")).to_ascii_lowercase();
            let device = text(path.join("device")).to_ascii_lowercase();
            if matches!(vendor.as_str(), "0x8086" | "0x1022" | "0x1002")
                && re!(r"^0x[0-9a-f]{4}$").is_match(&device)
                && device != "0xffff"
            {
                devices.insert(role, format!("{}:{}", &vendor[2..], &device[2..]));
            }
        }
        let primary = ["ISA bridge", "SMBus", "host bridge"]
            .into_iter()
            .find(|role| devices.contains_key(role))?;
        let names = names(system, &devices);
        let describe = |role: &str| {
            let key = &devices[role];
            let brand = if key.starts_with("8086:") {
                "Intel"
            } else {
                "AMD"
            };
            let title = names
                .get(key)
                .filter(|s| !s.is_empty())
                .map_or_else(|| fallback(key, role), String::as_str);
            let short: String = format!("{brand} {title}").chars().take(54).collect();
            format!("{} [{key}]", short.trim_end())
        };
        let mut extra = Vec::new();
        if primary != "host bridge" && devices.contains_key("host bridge") {
            extra.push(describe("host bridge"));
        }
        if primary == "ISA bridge"
            && let Some(id) = devices.get("SMBus")
        {
            extra.push(format!("SMBus [{id}]"));
        }
        Some(Self {
            chipset: describe(primary),
            bridges: extra.join(" · "),
        })
    }

    pub(super) fn annotate(&self, groups: &mut Vec<Group>) {
        if !groups
            .iter()
            .any(|g| g.kind == "board" && !g.sensors.is_empty())
        {
            let mut board = Group::new("board:identity", "board", "", "Motherboard");
            board.sensors.push(Sensor::new(
                "board/telemetry",
                "Board telemetry",
                Kind::Availability,
                Err("unavailable"),
                "reading",
                "hwmon / thermal",
            ));
            groups.push(board);
        }
        for group in groups.iter_mut().filter(|g| g.kind == "board") {
            append(&mut group.label, &self.chipset);
            append(&mut group.detail, &self.bridges);
        }
    }
}

fn append(title: &mut String, suffix: &str) {
    if suffix.is_empty() {
        return;
    }
    if title.is_empty() {
        title.push_str(suffix);
    } else {
        let prefix: String = title.chars().take(117 - suffix.chars().count()).collect();
        *title = format!("{} · {suffix}", prefix.trim_end());
    }
}
