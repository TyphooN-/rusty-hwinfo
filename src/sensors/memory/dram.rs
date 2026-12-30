// SPDX-License-Identifier: GPL-3.0-only
//! Identify chips from an already validated SPD image or an explicit marking.
//! Module revision and chip stepping are not universal die codes.
use super::{Profile, vendor};
use serde::Serialize;

struct Entry {
    kind: &'static str,
    maker: &'static str,
    density: u32,
    die: &'static str,
    markings: &'static str,
    label: &'static str,
    parts: [&'static str; 2],
    xmp: &'static str,
    note: &'static str,
}

fn catalog() -> impl Iterator<Item = Entry> {
    include_str!("../../../dram-ics.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let fields = line.split('\t').collect::<Vec<_>>();
            let &[
                kind,
                maker,
                density,
                die,
                markings,
                label,
                single,
                dual,
                xmp,
                note,
            ] = fields.as_slice()
            else {
                return None;
            };
            Some(Entry {
                kind,
                maker,
                density: density.parse().ok()?,
                die,
                markings,
                label,
                parts: [single, dual],
                xmp,
                note,
            })
        })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dram {
    pub manufacturer: &'static str,
    pub density_mbit: Option<u32>,
    pub organization: String,
    pub stepping: String,
    pub die: &'static str,
    pub confidence: &'static str,
    pub evidence: &'static str,
    pub note: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Lookup {
    #[serde(rename = "type")]
    kind: &'static str,
    manufacturer: &'static str,
    density_mbit: Option<u32>,
    die: &'static str,
    confidence: &'static str,
    evidence: &'static str,
    note: &'static str,
}

/// Look up a printed IC marking or G.Skill 042 suffix without collecting anything.
/// Do not include the supplied string in the result or attach it to a slot.
pub fn dram_lookup(code: &str) -> impl Serialize {
    let unknown = Lookup {
        kind: "",
        manufacturer: "",
        density_mbit: None,
        die: "",
        confidence: "unknown",
        evidence: "No exact marking or label match",
        note: "",
    };
    if code.len() > 32 || !code.is_ascii() || code == "-" {
        return unknown;
    }
    let input = code.to_ascii_uppercase();
    let label = if input.len() == 11
        && input.starts_with("042")
        && input.bytes().all(|c| c.is_ascii_alphanumeric())
    {
        &input[6..]
    } else {
        &input
    };
    let mut result = None;
    for row in catalog() {
        let (confidence, evidence) = if row.markings.split(',').any(|s| s == input) {
            ("confirmed", "Exact IC marking")
        } else if row.label == label {
            ("high", "G.Skill 042 label (community decoding)")
        } else {
            continue;
        };
        if result.is_some() {
            return unknown;
        }
        result = Some(Lookup {
            kind: row.kind,
            manufacturer: row.maker,
            density_mbit: Some(row.density),
            die: row.die,
            confidence,
            evidence,
            note: row.note,
        });
    }
    result.unwrap_or(unknown)
}

fn matches_xmp(part: &str, profile: &Profile, signature: &str) -> bool {
    if profile.kind != "xmp" || profile.mv != 1350 {
        return false;
    }
    let (cas, rcd, rp, ras) = profile.cycles;
    signature == format!("{part}@{}:{}-{rcd}-{rp}-{ras}", profile.rate, cas.clocks())
}

// Called only after the size, generation and base CRC have been verified.
// The chip ID has its own parity, outside that CRC.
pub(super) fn identify(d: &[u8], maker: &str, part: &str, profiles: &[Profile]) -> Option<Dram> {
    const DDR4: &[u32] = &[256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 12288, 24576];
    const DDR5: &[u32] = &[0, 4096, 8192, 12288, 16384, 24576, 32768, 49152, 65536];
    let (kind, pos, org, width, density, simple) = match d[2] {
        11 => (
            "DDR3",
            148,
            d[7],
            d[7] & 7,
            DDR4[..7].get(usize::from(d[4] & 15)),
            d[33] & 0x80 == 0 && d[8] == 3,
        ),
        12 => (
            "DDR4",
            350,
            d[12],
            d[12] & 7,
            DDR4.get(usize::from(d[4] & 15)),
            d[6] == 0 && d[13] == 3,
        ),
        18 => (
            "DDR5",
            552,
            d[234],
            d[6] >> 5,
            DDR5.get(usize::from(d[4] & 31)),
            d[4] >> 5 == 0 && d[235] == 0x22,
        ),
        _ => return None,
    };
    let ranks = 1 + ((org >> 3) & 7);
    let uniform = org & 0xc0 == 0;
    let unknown = Dram {
        manufacturer: vendor(d[pos], d[pos + 1]),
        density_mbit: density.copied().filter(|&v| uniform && v > 0),
        organization: if uniform && width <= 3 {
            format!("{ranks}Rx{}", 4 << width)
        } else {
            String::new()
        },
        stepping: if kind == "DDR3" || d[pos + 2] == 255 {
            String::new()
        } else {
            format!("0x{:02X}", d[pos + 2])
        },
        die: "",
        confidence: "unknown",
        evidence: "Insufficient or conflicting SPD evidence",
        note: "",
    };
    if !simple || d[3] != 2 || width != 1 || ranks > 2 || matches!(part, "" | "-") {
        return Some(unknown);
    }
    let mut found = None;
    for row in catalog().filter(|r| {
        r.kind == kind && r.maker == unknown.manufacturer && Some(r.density) == unknown.density_mbit
    }) {
        let (confidence, evidence) = if maker == row.maker
            && row.parts[usize::from(ranks - 1)]
                .split(',')
                .any(|p| p == part)
        {
            ("high", "SPD part + chip ID + geometry")
        } else if maker == "G.Skill"
            && ranks == 1
            && profiles.iter().any(|p| matches_xmp(part, p, row.xmp))
        {
            ("probable", "SPD part + chip ID + geometry + XMP")
        } else {
            continue;
        };
        if found.is_some() {
            return Some(unknown);
        }
        found = Some((row, confidence, evidence));
    }
    let Some((row, confidence, evidence)) = found else {
        return Some(unknown);
    };
    Some(Dram {
        die: row.die,
        note: row.note,
        confidence,
        evidence,
        ..unknown
    })
}
