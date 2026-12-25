//! Active Xeon E5 v4 DDR4 timings, independent of the profiles stored on DIMMs.
use super::*;
mod source;

// Bus, controller, channel within controller. Only decoded data is serializable.
type Place = (u8, usize, usize);
type Words = [u32; 11];
type Timings = BTreeMap<&'static str, u32>;

struct Sample {
    channels: BTreeMap<Place, Words>,
    modules: BTreeMap<Place, [u32; 3]>,
    scrambling: Option<bool>,
}

#[derive(Serialize)]
pub struct Controller {
    pub status: &'static str,
    pub undecoded: usize,
    pub sets: Vec<TimingSet>,
    pub grade: Option<u32>,
    pub scrambling: Option<bool>,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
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
    pub timings: Timings,
    pub chips: Timings,
    pub below: Timings,
}

impl TimingSet {
    // Keep the display in controller order rather than lexicographic JSON order.
    pub fn cycles(&self) -> impl Iterator<Item = (&'static str, u32)> {
        FIELDS.iter().map(|&(name, ..)| (name, self.timings[name]))
    }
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

pub(super) fn collect(system: &Path, modules: &[Module]) -> Controller {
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
        scrambling: sample.scrambling,
        ..Controller::default()
    };
    let rate = modules
        .iter()
        .all(|m| m.kind == "DDR4" && m.configured_mts.is_some())
        .then(|| modules.iter().filter_map(|m| m.configured_mts).max())
        .flatten();
    let mut layout = BTreeMap::new();
    for &(bus, _, ch) in sample.channels.keys() {
        let count = layout.entry(bus).or_insert(2);
        if ch > 1 {
            *count = 4;
        }
    }
    for (place @ (bus, controller, ch), words) in sample.channels {
        let Some((timings, chips)) = decode(&words) else {
            result.undecoded += 1;
            continue;
        };
        let mut below = Timings::new();
        if let Some(rate) = rate {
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
            });
        }
        result.status = "";
    }
    result
}
