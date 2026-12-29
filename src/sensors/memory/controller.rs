//! Active controller timings, independent of the profiles stored on DIMMs.
use super::*;
mod corefreq;
#[cfg(test)]
mod corefreq_tests;
mod ddr1;
#[cfg(test)]
mod ddr1_tests;
mod source;
mod umc;
#[cfg(test)]
mod umc_tests;

// Bus, controller, channel within controller. Only decoded data is serializable.
type Place = (u8, usize, usize);
type Words = [u32; 11];
type Timings = BTreeMap<&'static str, u32>;

enum Registers {
    Ddr3 { words: Vec<u32>, ivy: bool },
    Ddr4(Words),
}
struct Sample {
    ddr3: bool,
    channels: BTreeMap<Place, Registers>,
    modules: BTreeMap<Place, [u32; 3]>,
    scrambling: Option<bool>,
}

#[derive(Serialize)]
pub struct Controller {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    pub status: &'static str,
    pub undecoded: usize,
    pub sets: Vec<TimingSet>,
    pub grade: Option<u32>,
    pub scrambling: Option<bool>,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            source: None,
            kind: None,
            status: "unsupported",
            undecoded: 0,
            sets: vec![],
            grade: None,
            scrambling: None,
        }
    }
}

#[derive(Serialize)]
pub struct TimingSet {
    pub channels: Vec<String>,
    #[serde(serialize_with = "serialize_timings")]
    pub timings: Timings,
    pub chips: Timings,
    pub below: Timings,
    // Keep provider mode switches out of the cycle list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modes: Option<BTreeMap<&'static str, String>>,
}

// DDR1 CAS is the only timing that can be a half clock. Keep the other
// counters integral, and expose the same numeric CL key for every provider.
fn serialize_timings<S: serde::Serializer>(t: &Timings, serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let mut map = serializer.serialize_map(Some(t.len()))?;
    for (&key, &n) in t {
        match key {
            "CLx2" if n % 2 == 1 => map.serialize_entry("CL", &(f64::from(n) / 2.0))?,
            "CLx2" => map.serialize_entry("CL", &(n / 2))?,
            _ => map.serialize_entry(key, &n)?,
        }
    }
    map.end()
}

impl TimingSet {
    pub fn cas(&self) -> String {
        match self.timings.get("CLx2") {
            Some(&n) => (f64::from(n) / 2.0).to_string(),
            None => self.timings["CL"].to_string(),
        }
    }

    // Keep the display in controller order rather than lexicographic JSON order.
    pub fn cycles(&self) -> impl Iterator<Item = (&'static str, u32)> {
        FIELDS
            .iter()
            .filter_map(|&(name, ..)| self.timings.get(name).map(|&n| (name, n)))
            .chain(self.timings.iter().filter_map(|(&name, &n)| {
                (name != "CLx2" && !FIELDS.iter().any(|field| field.0 == name)).then_some((name, n))
            }))
    }
}

impl Controller {
    fn group_channel(
        &mut self,
        label: String,
        timings: Timings,
        modes: BTreeMap<&'static str, String>,
    ) {
        if let Some(set) = self
            .sets
            .iter_mut()
            .find(|s| s.timings == timings && s.modes.as_ref() == Some(&modes))
        {
            set.channels.push(label);
        } else {
            self.sets.push(TimingSet {
                channels: vec![label],
                timings,
                modes: Some(modes),
                chips: Timings::new(),
                below: Timings::new(),
            });
        }
    }
}

const KINDS: [&str; 10] = [
    "DDR", "DDR1", "DDR2", "DDR3", "DDR4", "DDR5", "LPDDR2", "LPDDR3", "LPDDR4", "LPDDR5",
];
fn memory_type_matches(kind: &str, modules: &[Module]) -> bool {
    if kind == "DDR1" {
        return modules
            .iter()
            .all(|m| matches!(m.kind.as_str(), "" | "DDR" | "DDR1"));
    }
    modules
        .iter()
        .all(|m| !KINDS.contains(&m.kind.as_str()) || m.kind == kind)
}

pub(super) fn fallback(modules: &[Module]) -> Option<Controller> {
    query::Query::Umc
        .output()
        .and_then(|report| umc::parse(&report, modules))
        .or_else(|| corefreq::parse(&query::Query::CoreFreq.output()?, modules))
}

// Register order is also the sampler's wire order. Each field is a name,
// word index, least significant bit and width. Word 7 holds the MR0 copy.
const OFFSETS: [u64; 11] = [
    0x200, 0x204, 0x208, 0x20c, 0x214, 0x218, 0x220, 0x22c, 0x23c, 0x298, 0x2a0,
];
const FIELDS: [(&str, usize, u32, u32); 34] = [
    ("CL", 0, 9, 5),
    ("tRCD", 0, 0, 5),
    ("tRP", 0, 27, 5),
    ("tRAS", 0, 19, 6),
    ("CR", 1, 30, 2),
    ("tCWL", 0, 14, 5),
    ("tRFC", 4, 15, 10),
    ("tREFI", 4, 0, 15),
    ("tWR", 1, 24, 5),
    ("tRTP", 1, 4, 4),
    ("tWTR", 1, 12, 4),
    ("tWTR_L", 10, 8, 8),
    ("tRRD", 1, 0, 3),
    ("tRRD_L", 10, 0, 8),
    ("tFAW", 1, 16, 6),
    ("tCCD_L", 10, 16, 8),
    ("tCCD_WR_L", 10, 24, 8),
    ("tRDRDDR", 2, 0, 3),
    ("tRDRDDD", 2, 3, 3),
    ("tWRWRDR", 2, 6, 3),
    ("tWRWRDD", 2, 9, 3),
    ("tWRRDDR", 2, 18, 3),
    ("tRDWRSR", 9, 10, 5),
    ("tRDWRDR", 9, 0, 5),
    ("tRDWRDD", 9, 5, 5),
    ("tCKE", 1, 8, 4),
    ("tXP", 3, 5, 3),
    ("tXPDLL", 3, 0, 5),
    ("tPRPDEN", 1, 22, 2),
    ("tMOD", 5, 27, 5),
    ("tMRD", 8, 0, 4),
    ("tZQoper", 5, 16, 10),
    ("tZQCS", 6, 8, 8),
    ("tXSDLL", 5, 0, 12),
];
const MODE_CL: [u32; 16] = [
    9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 23, 17, 19, 21,
];
const MODE_WRITE: [(u32, u32); 8] = [
    (10, 5),
    (12, 6),
    (14, 7),
    (16, 8),
    (18, 9),
    (20, 10),
    (24, 12),
    (22, 11),
];

fn decode(words: &Words) -> Option<(Timings, Timings)> {
    let timings: Timings = FIELDS
        .iter()
        .map(|&(name, word, shift, width)| {
            let bits = (words[word] >> shift) & ((1 << width) - 1);
            let clocks = match name {
                "CR" => bits.max(1),
                "tCCD_L" | "tCCD_WR_L" => bits + 4,
                _ => bits,
            };
            (name, clocks)
        })
        .collect();
    let mr0 = words[7] as usize;
    let cl = MODE_CL[((mr0 >> 4) & 7) << 1 | ((mr0 >> 2) & 1)];
    if timings["CL"] != cl || timings["tREFI"] < 1000 || timings["tRFC"] < 100 {
        return None;
    }
    let (wr, rtp) = MODE_WRITE[(mr0 >> 9) & 7];
    Some((timings, Timings::from([("tWR", wr), ("tRTP", rtp)])))
}

// Speed grade, tCCD_L, and tRRD/tRRD_L/tFAW in ns for x4, x8 and x16 chips.
type Grade = (u32, f64, [[f64; 3]; 3]);
#[rustfmt::skip]
const GRADES: [Grade; 7] = [
    (1600, 6.25,  [[5.0, 6.0, 20.0],   [5.0, 6.0, 25.0], [6.0, 7.5, 35.0]]),
    (1866, 5.355, [[4.2, 5.3, 17.0],   [4.2, 5.3, 23.0], [5.3, 6.4, 30.0]]),
    (2133, 5.355, [[3.7, 5.3, 15.0],   [3.7, 5.3, 21.0], [5.3, 6.4, 30.0]]),
    (2400, 5.0,   [[3.3, 4.9, 13.0],   [3.3, 4.9, 21.0], [5.3, 6.4, 30.0]]),
    (2666, 5.0,   [[3.0, 4.9, 12.0],   [3.0, 4.9, 21.0], [5.3, 6.4, 30.0]]),
    (2933, 5.0,   [[2.7, 4.9, 10.875], [2.7, 4.9, 21.0], [5.3, 6.4, 30.0]]),
    (3200, 5.0,   [[2.5, 4.9, 10.0],   [2.5, 4.9, 21.0], [5.3, 6.4, 30.0]]),
];

fn below_minimum(timings: &Timings, rate: u32, slots: &[u32]) -> (u32, Timings) {
    // sb_edac: bit 14 marks a populated slot. The widest chip wins; if the
    // width is unknown, apply only the least restrictive (x4) limits.
    let column = slots
        .iter()
        .filter(|word| *word & 0x4000 != 0)
        .map(|word| ((word >> 8) & 3) as usize)
        .max()
        .filter(|&n| n < 3)
        .unwrap_or(0);
    let &(grade, ccd, widths) = GRADES
        .iter()
        .rfind(|(grade, ..)| *grade <= rate + 8)
        .unwrap_or(&GRADES[0]);
    let [rrd, rrd_l, faw] = widths[column];
    let mut below = Timings::new();
    for (name, cycles, ns) in [
        ("tCKE", 3, 5.0),
        ("tWR", 10, 15.0),
        ("tRTP", 4, 7.5),
        ("tWTR", 2, 2.5),
        ("tWTR_L", 4, 7.5),
        ("tMOD", 24, 15.0),
        ("tMRD", 8, 0.0),
        ("tZQCS", 128, 0.0),
        ("tRRD", 4, rrd),
        ("tRRD_L", 4, rrd_l),
        ("tCCD_L", 5, ccd),
        ("tCCD_WR_L", 5, ccd),
        ("tFAW", [16, 20, 28][column], faw),
    ] {
        // DDR4's rounding allowance applies at the configured transfer rate,
        // not the nominal bin. Write recovery must be an even number of clocks.
        let mut need = cycles.max((ns * f64::from(rate) / 2000.0 + 0.974) as u32);
        if name == "tWR" {
            need += need % 2;
        }
        if timings[name] < need {
            below.insert(name, need);
        }
    }
    (grade, below)
}

// Intel 326509 §4.4.11 (v1), 329188 §§2.6.10–25 (v2). The old sampler
// published just TCDBP, TCRAP and TCRFTP. No DDR4 minima or MR0 here.
fn decode_ddr3(words: &[u32], ivy: bool) -> Option<(Timings, Timings)> {
    if !matches!(words.len(), 3 | 7 | 11) || words.contains(&u32::MAX) {
        return None;
    }
    let (dbp, rap) = (words[0], words[1]);
    let refresh = words[if words.len() == 3 { 2 } else { 5 }];
    let cr = rap >> 30;
    let cwl = dbp >> 14 & 31;
    if cr == 1 || cwl < 5 {
        return None;
    }
    // Use the counter definition, not the repeated v1 examples. Ivy's
    // field provides bits 15:1, with a hardwired zero least significant bit.
    let refi = (refresh & 32767) << u32::from(ivy);
    let mut t = Timings::from([
        ("CL", dbp >> 9 & 31),
        ("tRCD", dbp & 31),
        ("tRP", dbp >> 5 & 15),
        ("tRAS", dbp >> 19 & 63),
        ("CR", cr.max(1)),
        ("tCWL", cwl),
        ("tRFC", refresh >> 15 & 1023),
        ("tREFI", refi),
        ("tWR", rap >> 24 & 31),
        ("tRTP", rap >> 4 & 15),
        ("tWTR", rap >> 12 & 15),
        ("tRRD", rap & 7),
        ("tFAW", rap >> 16 & 63),
        ("tCKE", rap >> 8 & 15),
    ]);
    if t.values().any(|&v| v == 0)
        || !(4..=18).contains(&t["CL"])
        || t["tRAS"] < t["tRCD"]
        || t["tRFC"] < 32
        || t["tREFI"] < 1000
    {
        return None;
    }
    // Internal T_WTR is distinct from the same-rank command separation.
    // All command formulas use TCDBP.T_CWL, before the DDR flyby adjustment.
    t.insert("tWRRDSR", cwl + 4 + t["tWTR"]);
    if ivy && rap >> 22 & 3 != 0 {
        t.insert("tPRPDEN", rap >> 22 & 3);
    }
    if refresh >> 25 != 0 {
        t.insert("tREFIx9", (refresh >> 25) * 1024);
    }
    if words.len() == 3 {
        return Some((t, Timings::new()));
    }
    let (rwp, other, sr) = (words[2], words[3], words[6]);
    let adj = other >> 8 & 7;
    if adj >= 4 && cwl == 5 {
        return None;
    }
    let cl = t["CL"];
    let upper = if ivy { (rwp >> 30) << 3 } else { 0 };
    t.extend([
        ("tCWL", if adj < 4 { cwl + adj } else { cwl - 1 }),
        ("tCCD", 4 + (rwp >> 27 & 7)),
        ("tRDRDDR", 5 + (rwp & 7)),
        ("tRDRDDD", 5 + (rwp >> 3 & 7)),
        ("tWRWRDR", 5 + (rwp >> 6 & 7)),
        ("tWRWRDD", 5 + (rwp >> 9 & 7)),
        (
            "tWRRDDR",
            (6 + cwl + upper + (rwp >> 18 & 7)).checked_sub(cl)?,
        ),
        ("tWRRDDD", (6 + cwl + (rwp >> 21 & 7)).checked_sub(cl)?),
    ]);
    // Production v1 uses TCOTHP. Intel points to TCOTHP2 on v2, but
    // doesn't document its layout. Don't use either obsolete copy.
    if !ivy {
        for (name, shift) in [("tRDWRSR", 20), ("tRDWRDR", 12), ("tRDWRDD", 16)] {
            t.insert(name, (6 + cl + (other >> shift & 15)).checked_sub(cwl)?);
        }
    }
    if t.values().any(|&v| v == 0) {
        return None;
    }
    let offset = sr >> 12 & 15;
    if (3..=11).contains(&offset) {
        t.insert("tXS", t["tRFC"] + offset);
    }
    let mut optional = |name, n, min| {
        if n >= min {
            t.insert(name, n);
        }
    };
    optional("tXP", other >> 5 & 7, 1);
    optional("tXPDLL", other & 31, 1);
    optional("tCS_OE", other >> 28, 1);
    optional("tODT_OE", other >> 24 & 15, 1);
    optional("OREFNI", words[4] & 255, 1);
    optional("tMOD", sr >> 27, 1);
    optional("tZQoper", sr >> 16 & 1023, 1);
    optional("tXSDLL", sr & 4095, 128);
    if words.len() == 11 {
        let zq = words[7];
        optional("tZQCS", zq >> 8 & 255, 32);
        optional("tZQCSperiod", (zq & 255) * 128 * refi, 2 * 128 * refi);
        optional("tSTAB", words[8] >> 16 & 8191, 1);
        // RDIMM command words (23c) are distinct from DDR3 MRS (244).
        optional("tMRD_RDIMM", words[8] & 15, 1);
        optional("tCKOFF", words[9] & 15, 2);
        optional("tMRD", words[10] & 15, 1);
    }
    Some((t, Timings::new()))
}

pub(super) fn collect(system: &Path, modules: &[Module]) -> Controller {
    if memory_type_matches("DDR1", modules)
        && let Some(controller) = ddr1::collect(system)
    {
        return controller;
    }
    if modules
        .iter()
        .any(|m| matches!(m.kind.as_str(), "DDR" | "DDR1"))
    {
        return Controller::default();
    }
    let sample = match source::read(system) {
        Ok(sample) => sample,
        Err(status) => {
            return Controller {
                status,
                ..Controller::default()
            };
        }
    };
    let mut result = Controller {
        status: "undecoded",
        source: sample.ddr3.then_some("xeon_ddr3"),
        kind: sample.ddr3.then_some("DDR3"),
        scrambling: sample.scrambling,
        ..Controller::default()
    };
    let rate = modules
        .iter()
        .all(|m| m.kind == "DDR4" && m.configured_mts.is_some())
        .then(|| modules.iter().filter_map(|m| m.configured_mts).max())
        .flatten();
    let mut layout = BTreeMap::new();
    for &place @ (bus, _, ch) in sample.channels.keys() {
        let count = layout.entry(bus).or_insert(2);
        // Two-HA Ivy parts can enumerate unused upper channel functions.
        let populated = !sample.ddr3
            || sample.modules.get(&place).is_some_and(|slots| {
                !slots.contains(&u32::MAX) && slots.iter().any(|m| m & 0x4000 != 0)
            });
        if ch > 1 && populated {
            *count = 4;
        }
    }
    for (place @ (bus, controller, ch), words) in sample.channels {
        let decoded = match words {
            Registers::Ddr4(w) => decode(&w),
            Registers::Ddr3 { words, ivy } => match sample.modules.get(&place) {
                Some(slots) if !slots.contains(&u32::MAX) => {
                    if !slots.iter().any(|m| m & 0x4000 != 0) {
                        continue;
                    }
                    decode_ddr3(&words, ivy)
                }
                _ => None,
            },
        };
        let Some((timings, chips)) = decoded else {
            result.undecoded += 1;
            continue;
        };
        let mut below = Timings::new();
        if !sample.ddr3
            && let Some(rate) = rate
        {
            let slots = sample.modules.get(&place).map_or(&[][..], |s| &s[..]);
            let (grade, limits) = below_minimum(&timings, rate, slots);
            result.grade = Some(grade);
            below = limits;
        }
        let letter = char::from(b'A' + (layout[&bus] * controller + ch) as u8);
        let label = if layout.len() > 1 {
            format!("{bus:02x} {letter}")
        } else {
            letter.to_string()
        };
        if let Some(matched) = result
            .sets
            .iter_mut()
            .find(|s| s.timings == timings && s.chips == chips && s.below == below)
        {
            matched.channels.push(label);
        } else {
            result.sets.push(TimingSet {
                channels: vec![label],
                timings,
                chips,
                below,
                modes: None,
            });
        }
        result.status = "";
    }
    result
}
