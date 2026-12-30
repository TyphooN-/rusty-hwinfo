//! On-demand inventory, separate from telemetry. Never infer a slot from a bus address.
use super::*;
use rustix::fs::OFlags;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};
#[cfg(test)]
mod active_tests;
mod controller;
mod dram;
mod spd;
pub use dram::{Dram, dram_lookup};

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    pub firmware: bool,
    pub modules: Vec<Module>,
    pub spd: Vec<Spd>,
    pub spd_unreadable: usize,
    pub controller: controller::Controller,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Module {
    pub slot: String,
    pub bank: String,
    pub part: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub form: String,
    #[serde(rename = "sizeMiB")]
    pub size_mib: u64,
    pub ranks: Option<u32>,
    pub max_mts: Option<u32>,
    pub configured_mts: Option<u32>,
    pub configured_mv: Option<u32>,
    pub manufacturer: String,
    pub manufacturer_source: &'static str,
}
#[derive(Serialize)]
pub struct Spd {
    pub address: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub manufacturer: String,
    pub part: String,
    #[serde(rename = "moduleRevision", skip_serializing_if = "Option::is_none")]
    pub module_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dram: Option<Dram>,
    pub profiles: Vec<Profile>,
}
#[derive(Serialize)]
pub struct Profile {
    pub kind: &'static str,
    pub number: u32,
    pub rate: u32,
    pub cycles: (ProfileCas, u32, u32, u32),
    pub mv: u32,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub secondary: BTreeMap<&'static str, u32>,
}

// Only CAS can be a half clock. Store twice CL, but keep whole counts integral on the wire.
#[derive(Clone, Copy)]
pub struct ProfileCas(u32);

impl ProfileCas {
    pub fn clocks(self) -> f64 {
        f64::from(self.0) / 2.0
    }
}

impl Serialize for ProfileCas {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0.is_multiple_of(2) {
            serializer.serialize_u32(self.0 / 2)
        } else {
            serializer.serialize_f64(self.clocks())
        }
    }
}

fn label(value: &str) -> String {
    let s = clean(value);
    match s.to_ascii_lowercase().as_str() {
        "unknown"
        | "undefined"
        | "not specified"
        | "not provided"
        | "not available"
        | "none"
        | "n/a"
        | "to be filled by o.e.m." => String::new(),
        _ => s,
    }
}
fn vendor(bank: u8, code: u8) -> &'static str {
    if bank.count_ones() % 2 != 1 || code.count_ones() % 2 != 1 {
        return "";
    }
    match (bank & 127, code & 127) {
        (0, 44) => "Micron",
        (0, 45) => "SK hynix",
        (0, 78) => "Samsung",
        (1, 24) => "Kingston",
        (2, 30) => "Corsair",
        (4, 77) => "G.Skill",
        (4, 111) => "Team Group",
        (5, 2) => "Patriot Memory",
        (5, 27) => "Crucial",
        _ => "",
    }
}
fn voltage(raw: &str) -> Option<u32> {
    if !re!(r"^[0-9](?:\.[0-9]{1,3})?$").is_match(raw) {
        return None;
    }
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    let mv = whole.parse::<u32>().ok()? * 1000 + format!("{fraction:0<3}").parse::<u32>().ok()?;
    (500..=3600).contains(&mv).then_some(mv)
}
fn firmware(data: &str) -> Inventory {
    let mut inv = Inventory::default();
    let mut slots = BTreeMap::new();
    for line in data.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key == "MEMORY_ARRAY_NUM_DEVICES" && value.parse::<u16>().is_ok_and(|v| v > 0) {
            inv.firmware = true;
        }
        let Some(m)=re!(r"^MEMORY_DEVICE_([0-9]{1,4})_(PRESENT|LOCATOR|BANK_LOCATOR|SIZE|TYPE|FORM_FACTOR|RANK|SPEED_MTS|CONFIGURED_SPEED_MTS|CONFIGURED_VOLTAGE|MANUFACTURER|PART_NUMBER)$").captures(key) else{continue};
        if let Ok(index) = m[1].parse::<u32>() {
            inv.firmware = true;
            slots
                .entry(index)
                .or_insert_with(HashMap::new)
                .insert(m[2].to_owned(), value);
        }
    }
    for (i, row) in slots {
        let get = |key: &str| row.get(key).copied().unwrap_or_default();
        let num = |key: &str, max| {
            get(key)
                .parse::<u32>()
                .ok()
                .filter(|v| (1..=max).contains(v))
        };
        let Ok(size) = get("SIZE").parse::<u64>() else {
            continue;
        };
        if get("PRESENT") == "0" || !(1 << 20..=0x7fffffff << 20).contains(&size) {
            continue;
        }
        let mut slot = label(get("LOCATOR"));
        if slot.is_empty() {
            slot = (i + 1).to_string()
        }
        let part = label(get("PART_NUMBER"));
        let mut maker = label(get("MANUFACTURER"));
        if maker.len() == 4
            && maker.bytes().all(|b| b.is_ascii_hexdigit())
            && let Ok(id) = u16::from_str_radix(&maker, 16)
        {
            let [bank, code] = id.to_be_bytes();
            maker = vendor(bank, code).into();
        }
        let mut source = if maker.is_empty() { "" } else { "firmware" };
        if maker.is_empty() && re!(r"^F4-[0-9]{4}C[0-9]{2}-[0-9]{1,3}GTZ(?:R|NC)$").is_match(&part)
        {
            maker = "G.Skill".into();
            source = "part_number";
        }
        inv.modules.push(Module {
            slot,
            bank: label(get("BANK_LOCATOR")),
            part,
            kind: label(get("TYPE")),
            form: label(get("FORM_FACTOR")),
            size_mib: size >> 20,
            ranks: num("RANK", 15),
            max_mts: num("SPEED_MTS", 65534),
            configured_mts: num("CONFIGURED_SPEED_MTS", 65534),
            configured_mv: voltage(get("CONFIGURED_VOLTAGE")),
            manufacturer: maker,
            manufacturer_source: source,
        });
        if inv.modules.len() == 64 {
            break;
        }
    }
    inv
}
fn read_profiles(inv: &mut Inventory, root: &Path) {
    let mut seen = HashSet::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    for (driver, size) in [
        ("eeprom", 256),
        ("at24", 256),
        ("ee1004", 512),
        ("spd5118", 1024),
    ] {
        let expected = if driver == "at24" { "spd" } else { driver };
        for alias in entries(root.join("bus/i2c/drivers").join(driver)) {
            if seen.len() >= 64 {
                return;
            }
            let addr = name(&alias);
            if !re!(r"^[0-9]{1,6}-005[0-7]$").is_match(addr) {
                continue;
            }
            let Some(device) = resolve(&alias, &root.join("devices")) else {
                continue;
            };
            if name(&device) != addr
                || text(device.join("name")) != expected
                || !seen.insert(addr.to_owned())
            {
                continue;
            }
            if Instant::now() < deadline
                && let Some(profile) = spd::read(&device.join("eeprom"), addr, size)
            {
                inv.spd.push(profile)
            } else {
                inv.spd_unreadable += 1
            }
        }
    }
}
pub fn inventory() -> Inventory {
    let properties = query::Query::Firmware.output().unwrap_or_default();
    inventory_at(Path::new("/"), &properties)
}
fn inventory_at(system: &Path, properties: &str) -> Inventory {
    let mut inv = firmware(properties);
    read_profiles(&mut inv, &system.join("sys"));
    inv.controller = controller::collect(system, &inv.modules);
    // Never mix controller samples or query the host for a synthetic root.
    if inv.controller.sets.is_empty()
        && system == Path::new("/")
        && let Some(active) = controller::fallback(&inv.modules)
    {
        inv.controller = active;
    }
    inv
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn populated_only_units_and_provenance() {
        let inv = firmware(
            "MEMORY_DEVICE_0_SIZE=8589934592\nMEMORY_DEVICE_0_PRESENT=0\nMEMORY_DEVICE_3_SIZE=17179869184\nMEMORY_DEVICE_3_PART_NUMBER=F4-3200C16-16GTZR\nMEMORY_DEVICE_3_CONFIGURED_VOLTAGE=1.35\nMEMORY_DEVICE_3_MANUFACTURER=Undefined\nMEMORY_DEVICE_3_SERIAL_NUMBER=private",
        );
        assert!(inv.firmware);
        assert_eq!(inv.modules.len(), 1);
        let m = &inv.modules[0];
        assert_eq!(
            (m.size_mib, m.configured_mv, m.manufacturer_source),
            (16384, Some(1350), "part_number")
        );
        assert_eq!(m.manufacturer, "G.Skill");
        assert_eq!(m.slot, "4");
        assert!(!serde_json::to_string(&inv).unwrap().contains("private"));
        assert_eq!(voltage("0.003"), None);
        assert_eq!(vendor(0, 44), "");
        assert_eq!(vendor(128, 44), "Micron");
    }
}
