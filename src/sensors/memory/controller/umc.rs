//! Only consume the packaged read-only helper, never a raw SMN device or a
//! user-supplied command. A UMC has one active bank but per-CS refresh values.
use super::*;
use serde::{Deserialize, Deserializer, de};

const COMMON: &str =
    "CL tRAS tRCD_RD tRCD_WR tRP tRC CR tRRD_S tRRD_L tRRD_DLR tRTP tFAW tFAW_SLR tFAW_DLR
tCWL tWTR_S tWTR_L tWR tPPD tRCPage tRDRDDD tRDRDSD tRDRDSC tRDRDSC_DLR tRDRDSCL
tWRWRDD tWRWRSD tWRWRSC tWRWRSC_DLR tWRWRSCL tWRRD tRDWR tWRRDSC_DLR tZQCS tZQoper
tREFI tMRD tMOD tMRD_PDA tMOD_PDA tXS tDLL tALERT_CRC tALERT_PARITY tRANK_BUSY tPD
tPOWERDOWN tPRE_PD tSTAG tXP tCACSH tCPDED tCKE tRDDATA tPHYWRL tPHYRDL tPHYWRD tPARIN_LAT tWRMPR";
const DDR5: &str = "tRCPB tRPPB tRDRDBAN tWRWRBAN tSTAGsb tRDPRE tWRPRE tRDPOST tWRPOST";
const ZERO: &str = "tPPD tWRRD tRDRDBAN tWRWRBAN tSTAGsb tPHYWRD tRDPOST tWRPOST";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    version: u8,
    #[serde(rename = "type")]
    kind: String,
    channels: Vec<Channel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Channel {
    id: u8,
    pstate: u8,
    modes: Modes,
    timings: Fields,
    refresh: Vec<Fields>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Modes {
    #[serde(rename = "GDM")]
    gdm: String,
}

// BTreeMap's default deserializer silently keeps the last of two readings.
struct Fields(BTreeMap<String, u16>);
impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Unique;
        impl<'de> de::Visitor<'de> for Unique {
            type Value = Fields;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("unique UMC fields")
            }
            fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Fields, M::Error> {
                let mut fields = BTreeMap::new();
                while let Some((key, value)) = map.next_entry()? {
                    if fields.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate UMC field"));
                    }
                }
                Ok(Fields(fields))
            }
        }
        input.deserialize_map(Unique)
    }
}

fn timings(data: Fields, gen5: bool) -> Option<Timings> {
    let mut t = Timings::new();
    for (name, n) in data.0 {
        let key = COMMON
            .split_whitespace()
            .chain(if gen5 { DDR5 } else { "" }.split_whitespace())
            .find(|&k| k == name)?;
        let max = match key {
            "CL" | "tRCD_RD" | "tRCD_WR" | "tRP" => 63,
            "tRAS" => 127,
            "CR" => 2,
            _ => u16::MAX,
        };
        if n > max || (n == 0 && !ZERO.split_whitespace().any(|k| k == key)) {
            return None;
        }
        t.insert(key, u32::from(n));
    }
    ["CL", "tRP", "tRCD_RD", "tRAS"]
        .iter()
        .all(|k| t.contains_key(k))
        .then_some(t)
}

pub(super) fn parse(report: &str, modules: &[Module]) -> Option<Controller> {
    if report.len() > 65_536 || !report.is_ascii() {
        return None;
    }
    // Derived structs also accept positional arrays. Require named objects.
    let raw: serde_json::Value = serde_json::from_str(report).ok()?;
    if !raw
        .get("channels")?
        .as_array()?
        .iter()
        .all(|c| c["modes"].is_object())
    {
        return None;
    }
    let data: Report = serde_json::from_str(report).ok()?;
    let kind = ["DDR4", "DDR5", "LPDDR4", "LPDDR5"]
        .into_iter()
        .find(|&k| k == data.kind)?;
    if data.version != 1
        || !(1..=12).contains(&data.channels.len())
        || !memory_type_matches(kind, modules)
    {
        return None;
    }
    let mut result = Controller {
        source: Some("amd_umc"),
        kind: Some(kind),
        status: "",
        ..Controller::default()
    };
    let gen5 = kind.ends_with('5');
    let allowed = if gen5 {
        "tRFC1 tRFC2 tRFCsb tREFSBRD"
    } else {
        "tRFC1 tRFC2 tRFC4"
    };
    let mut seen = HashSet::new();
    for ch in data.channels {
        if ch.id > 11
            || !seen.insert(ch.id)
            || ch.pstate > 3
            || ch.refresh.len() > 4
            || !matches!(ch.modes.gdm.as_str(), "ON" | "OFF")
        {
            return None;
        }
        let times = timings(ch.timings, gen5)?;
        let modes = BTreeMap::from([("GDM", ch.modes.gdm)]);
        let label = format!("UMC{}:P{}", ch.id, ch.pstate);
        if ch.refresh.is_empty() {
            result.group_channel(label, times, modes);
            continue;
        }
        let mut ranks = HashSet::new();
        for Fields(mut rank) in ch.refresh {
            let cs = rank.remove("cs")?;
            if cs > 3 || !ranks.insert(cs) || !rank.contains_key("tRFC1") {
                return None;
            }
            // Each independently displayed CS owns the common channel values.
            let mut values = times.clone();
            for (name, n) in rank {
                let key = allowed.split_whitespace().find(|&k| k == name)?;
                if n == 0 {
                    return None;
                }
                values.insert(key, u32::from(n));
            }
            result.group_channel(format!("{label}:CS{cs}"), values, modes.clone());
        }
    }
    Some(result)
}
