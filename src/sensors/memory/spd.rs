//! Decode only the fields supported by known base layouts and timebases.
use super::*;
use rustix::fs::{Mode, open};

fn crc(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}
const DDR4: [u32; 8] = [1333, 1600, 1866, 2133, 2400, 2666, 2933, 3200];
#[derive(Clone, Copy)]
enum Layout {
    Ddr2,
    Ddr3,
    Ddr4,
    Ddr5,
}
fn timings(
    layout: Layout,
    number: u32,
    period: u32,
    times: [u32; 4],
    mv: u32,
    cas: Option<Vec<u32>>,
    secondary_ps: &[(&'static str, u32)],
) -> Option<Profile> {
    let max_period = if matches!(layout, Layout::Ddr2) {
        5000
    } else {
        2500
    };
    if !(125..=max_period).contains(&period)
        || !(500..=3600).contains(&mv)
        || times.iter().any(|v| !(1..=200000).contains(v))
    {
        return None;
    }
    // Use the same nominal period and 1 ps quantization tolerance for every
    // minimum in a profile. Refresh periods need a wider intermediate.
    let close = |r: &u32| (period * r).abs_diff(2_000_000) <= *r;
    let nominal = match layout {
        Layout::Ddr2 => None,
        Layout::Ddr5 if number > 0 => (3200..=12800).step_by(100).find(close),
        Layout::Ddr5 => (3200..=12800).step_by(400).find(close),
        _ if number > 0 => DDR4
            .into_iter()
            .chain((1600..=7200).step_by(100))
            .filter(close)
            .min(),
        Layout::Ddr3 => [800, 1066, 1333, 1600, 1866, 2133].into_iter().find(close),
        Layout::Ddr4 => DDR4.into_iter().find(close),
    };
    let rate = nominal.unwrap_or((2_000_000 + period / 2) / period);
    let clocks = |t: u32| match nominal {
        Some(r) => (u64::from(t - 1) * u64::from(r)).div_ceil(2_000_000).max(1) as u32,
        None => t.div_ceil(period),
    };
    let mut cycles = times.map(clocks);
    if let Some(allowed) = cas {
        cycles[0] = allowed.into_iter().find(|&cl| cl >= cycles[0])?;
    }
    if cycles.iter().any(|&v| v > 2048) {
        return None;
    }
    let mut secondary = BTreeMap::new();
    for &(name, ps) in secondary_ps {
        let max = if name.starts_with("tRFC") {
            1_000_000
        } else {
            200_000
        };
        if (125..=max).contains(&ps) {
            secondary.insert(name, clocks(ps));
        }
    }
    let [cl, rcd, rp, ras] = cycles;
    Some(Profile {
        kind: if number == 0 { "jedec" } else { "xmp" },
        number,
        rate,
        cycles: (ProfileCas(cl * 2), rcd, rp, ras),
        mv,
        secondary,
    })
}

fn word(d: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([d[i], d[i + 1]])
}
// DDR3/4: two different high nibbles can share a byte (tRAS/tRC, tWTR_S/L).
fn mtb(high: u8, low: u8) -> u32 {
    (u32::from(high & 15) * 256 + u32::from(low)) * 125
}
fn corrected(ps: u32, fine: u8) -> u32 {
    ps.saturating_add_signed(i32::from(fine as i8))
}

// JEDEC 21-C 4.1.2.4, Appendix D. Byte 18 bits 0..6 represent CL 1..4 in half clocks.
fn ddr1(d: &[u8]) -> Vec<Profile> {
    let mut profiles = Vec::new();
    if d[8] != 4 || !(1..=0x7f).contains(&d[18]) || d[27] < 4 || d[29] < 4 || d[30] == 0 {
        return profiles;
    }
    let highest = d[18].ilog2();
    // Byte 23 is always X-0.5 and byte 25 always X-1, even with gaps in the mask.
    for (step, offset) in [(0, 9), (1, 23), (2, 25)] {
        let Some(bit) = highest.checked_sub(step) else {
            break;
        };
        if d[18] & (1 << bit) == 0 {
            continue;
        }
        let (whole, tenth) = (d[offset] >> 4, d[offset] & 15);
        // Accept unambiguous 3.0..15.9 ns periods, not DDR2 fraction codes.
        if whole < 3 || tenth > 9 {
            if step == 0 {
                break;
            }
            continue;
        }
        let period = u32::from(whole) * 1000 + u32::from(tenth) * 100;
        let clocks = |v: u8, unit: u32| (u32::from(v) * unit).div_ceil(period);
        let mut secondary = BTreeMap::new();
        if d[28] >= 4 {
            secondary.insert("tRRD", clocks(d[28], 250));
        }
        if d[62] >> 4 == 1 {
            // Revision 1 added tRC and tRFC. Only tRC reserves FF.
            if (1..255).contains(&d[41]) {
                secondary.insert("tRC", clocks(d[41], 1000));
            }
            if d[42] != 0 {
                secondary.insert("tRFC", clocks(d[42], 1000));
            }
        }
        profiles.push(Profile {
            kind: "jedec",
            number: 0,
            rate: (2_000_000 + period / 2) / period,
            cycles: (
                ProfileCas(bit + 2),
                clocks(d[29], 250),
                clocks(d[27], 250),
                clocks(d[30], 1000),
            ),
            mv: 2500,
            secondary,
        });
    }
    profiles
}

// DDR2 byte 9: minimum tCK at the highest supported CAS latency.
fn ddr2(d: &[u8]) -> Option<Profile> {
    let fraction = match d[9] & 15 {
        v @ 0..=9 => u32::from(v) * 100,
        10 => 250,
        11 => 333,
        12 => 667,
        13 => 750,
        _ => return None,
    };
    let period = u32::from(d[9] >> 4) * 1000 + fraction;
    if d[8] != 5 || d[18] < 4 || !(1500..=5000).contains(&period) {
        return None;
    }
    let times = [
        period * d[18].ilog2(),
        u32::from(d[29]) * 250,
        u32::from(d[27]) * 250,
        u32::from(d[30]) * 1000,
    ];
    // Byte 40 extends tRFC to nine bits and holds both fractional codes.
    let extended = |ns: u32, code: u8| match [0, 250, 330, 500, 660, 750].get(usize::from(code & 7))
    {
        Some(delta) if ns > 0 => ns * 1000 + delta,
        _ => 0,
    };
    let quarter = |b: u8| if b == 255 { 0 } else { u32::from(b) * 250 };
    let rfc = u32::from(d[40] & 1) * 256 + u32::from(d[42]);
    timings(
        Layout::Ddr2,
        0,
        period,
        times,
        1800,
        None,
        &[
            ("tRC", extended(u32::from(d[41]), d[40] >> 4)),
            ("tRFC", extended(rfc, d[40] >> 1)),
            ("tRRD", quarter(d[28])),
            ("tWR", quarter(d[36])),
            ("tWTR", quarter(d[37])),
            ("tRTP", quarter(d[38])),
        ],
    )
}

fn ddr3_cas(mask: u16) -> Vec<u32> {
    (0..15)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| i + 4)
        .collect()
}
fn ddr3(d: &[u8]) -> Vec<Profile> {
    let mut profiles = vec![];
    if d[10..12] != [1, 8] || (d[1] >= 0x11 && d[9] != 0x11) {
        return profiles;
    }
    // XMP 1.1-1.3: independent 35-byte profiles, each with its own MTB.
    // Only 1.3 has the shared FTB and signed fine offsets at +26..+30.
    if d[176..178] == [12, 74]
        && matches!(d[179], 0x11..=0x13)
        && (d[179] != 0x13 || d[184] == 0x11)
    {
        for (i, pos) in [185, 220].into_iter().enumerate() {
            if d[178] & (1 << i) == 0 || d[180 + 2 * i..182 + 2 * i] != [1, 8] {
                continue;
            }
            let p = &d[pos..pos + 35];
            let fine = |j: usize| if d[179] == 0x13 { p[j] } else { 0 };
            let ps = |j: usize, f| corrected(mtb(0, p[j]), fine(f));
            let mv = u32::from((p[0] >> 5) & 3) * 1000 + u32::from(p[0] & 31) * 50;
            profiles.extend(timings(
                Layout::Ddr3,
                i as u32 + 1,
                ps(1, 26),
                [ps(2, 27), ps(7, 29), ps(6, 28), mtb(p[9], p[10])],
                mv,
                Some(ddr3_cas(word(p, 3))),
                &[
                    ("tRC", corrected(mtb(p[9] >> 4, p[11]), fine(30))),
                    ("tRFC", u32::from(word(p, 14)) * 125),
                    ("tCWL", mtb(0, p[5])),
                    ("tWR", mtb(0, p[8])),
                    ("tRRD", mtb(0, p[17])),
                    ("tWTR", mtb(0, p[20])),
                    ("tRTP", mtb(0, p[16])),
                    ("tFAW", mtb(p[18], p[19])),
                ],
            ));
        }
    }
    let fine = |i: usize| if d[1] >= 0x11 { d[i] } else { 0 };
    let ps = |i: usize, j| corrected(mtb(0, d[i]), fine(j));
    let mv = if d[6] & 4 != 0 {
        1250
    } else if d[6] & 2 != 0 {
        1350
    } else if d[6] & 1 == 0 {
        1500
    } else {
        return profiles;
    };
    profiles.extend(timings(
        Layout::Ddr3,
        0,
        ps(12, 34),
        [ps(16, 35), ps(18, 36), ps(20, 37), mtb(d[21], d[22])],
        mv,
        Some(ddr3_cas(word(d, 14))),
        &[
            ("tRC", corrected(mtb(d[21] >> 4, d[23]), fine(38))),
            ("tRFC", u32::from(word(d, 24)) * 125),
            ("tWR", mtb(0, d[17])),
            ("tRRD", mtb(0, d[19])),
            ("tWTR", mtb(0, d[26])),
            ("tRTP", mtb(0, d[27])),
            ("tFAW", mtb(d[28], d[29])),
        ],
    ));
    profiles
}
fn ddr4(d: &[u8]) -> Vec<Profile> {
    let mut result = vec![];
    if d[17] != 0 {
        return result;
    }
    let ps = |i: usize, j: usize| corrected(mtb(0, d[i]), d[j]);
    // JEDEC and XMP 2.0 pack tRAS through tRRD_L alike, but their fine
    // corrections live in separate blocks. Do not copy base-only timings.
    let common = |i: usize, f: usize| {
        [
            ("tRC", corrected(mtb(d[i] >> 4, d[i + 2]), d[f])),
            ("tRFC1", u32::from(word(d, i + 3)) * 125),
            ("tRFC2", u32::from(word(d, i + 5)) * 125),
            ("tRFC4", u32::from(word(d, i + 7)) * 125),
            ("tFAW", mtb(d[i + 9], d[i + 10])),
            ("tRRD_S", ps(i + 11, f - 1)),
            ("tRRD_L", ps(i + 12, f - 2)),
        ]
    };
    if d[384..386] == [0x0c, 0x4a] && d[387] == 0x20 {
        for (i, p) in [393, 440].into_iter().enumerate() {
            if d[386] & (1 << i) == 0 {
                continue;
            }
            let mv = u32::from(d[p] >> 7) * 1000 + u32::from(d[p] & 127) * 10;
            let values = [
                ps(p + 8, p + 37),
                ps(p + 9, p + 36),
                ps(p + 10, p + 35),
                mtb(d[p + 11], d[p + 12]),
            ];
            result.extend(timings(
                Layout::Ddr4,
                i as u32 + 1,
                ps(p + 3, p + 38),
                values,
                mv,
                None,
                &common(p + 11, p + 34),
            ));
        }
    }
    let start = if d[23] & 128 != 0 { 23 } else { 7 };
    let allowed = (0..30)
        .filter(|i| d[20 + i / 8] & (1 << (i % 8)) != 0)
        .map(|i| start + i as u32)
        .collect();
    let mut extra = common(27, 120).to_vec();
    extra.extend([
        ("tCCD_L", ps(40, 117)),
        ("tWR", mtb(d[41], d[42])),
        ("tWTR_S", mtb(d[43], d[44])),
        ("tWTR_L", mtb(d[43] >> 4, d[45])),
    ]);
    result.extend(timings(
        Layout::Ddr4,
        0,
        ps(18, 125),
        [ps(24, 123), ps(25, 122), ps(26, 121), mtb(d[27], d[28])],
        1200,
        Some(allowed),
        &extra,
    ));
    result
}

// DDR5 JEDEC and XMP 3.0 both store tAA through tWR in ps, then refresh
// in ns. The following (ps, lower limit in clocks) triples differ in order.
fn ddr5_profile(d: &[u8], number: u32) -> Option<Profile> {
    let xmp = number != 0;
    let (ck, cas, aa, triples) = if xmp {
        (5, 7, 13, 31)
    } else {
        (20, 24, 30, 70)
    };
    let allowed = (0..40)
        .filter(|i| d[cas + i / 8] & (1 << (i % 8)) != 0)
        .map(|i| 20 + 2 * i as u32)
        .collect();
    let mv = if xmp {
        if d[1] & 31 >= 20 {
            return None;
        }
        u32::from(d[1] >> 5) * 1000 + u32::from(d[1] & 31) * 50
    } else {
        1100
    };
    let ps = |i| u32::from(word(d, i));
    let mut extra = vec![
        ("tRC", ps(aa + 8)),
        ("tWR", ps(aa + 10)),
        ("tRFC1", ps(aa + 12) * 1000),
        ("tRFC2", ps(aa + 14) * 1000),
        ("tRFCsb", ps(aa + 16) * 1000),
    ];
    let mut names = if xmp {
        vec![
            "tRRD_L",
            "tCCD_L_WR",
            "tCCD_L_WR2",
            "tCCD_L_WTR",
            "tCCD_S_WTR",
            "tCCD_L",
            "tRTP",
            "tFAW",
        ]
    } else {
        if (2..=5).contains(&(d[4] >> 5)) {
            // 3DS packages only
            extra.extend([
                ("tRFC1_dlr", ps(48) * 1000),
                ("tRFC2_dlr", ps(50) * 1000),
                ("tRFCsb_dlr", ps(52) * 1000),
            ]);
        }
        vec![
            "tRRD_L",
            "tCCD_L",
            "tCCD_L_WR",
            "tCCD_L_WR2",
            "tFAW",
            "tCCD_L_WTR",
            "tCCD_S_WTR",
            "tRTP",
        ]
    };
    if !xmp && d[1] >= 0x12 {
        names.extend(["tCCD_M", "tCCD_M_WR", "tCCD_M_WTR"]);
    }
    let mut floors = vec![];
    for (i, name) in names.into_iter().enumerate() {
        let pos = triples + 3 * i;
        let floor = d[pos + 2];
        let time = ps(pos);
        if time != 65535 && floor != 255 {
            extra.push((name, time));
            floors.push((name, u32::from(floor)));
        }
    }
    let mut p = timings(
        Layout::Ddr5,
        number,
        ps(ck),
        [ps(aa), ps(aa + 2), ps(aa + 4), ps(aa + 6)],
        mv,
        Some(allowed),
        &extra,
    )?;
    for (name, floor) in floors {
        if let Some(value) = p.secondary.get_mut(name) {
            *value = (*value).max(floor);
        }
    }
    if xmp && (1..=3).contains(&(d[60] & 15)) {
        p.secondary.insert("CR", u32::from(d[60] & 15));
    }
    Some(p)
}
// AMD EXPO 1.0 (DDR5XMPEditor RawEXPOProfile). No CAS mask or nCK
// floors; tRFC values are ns, the other timing words are ps.
fn expo_profile(d: &[u8], number: u32) -> Option<Profile> {
    if d[0] & 31 >= 20 {
        return None;
    }
    let mv = u32::from(d[0] >> 5) * 1000 + u32::from(d[0] & 31) * 50;
    let ps = |i| u32::from(word(d, i));
    let extra = [
        "tRC",
        "tWR",
        "tRFC1",
        "tRFC2",
        "tRFCsb",
        "tRRD_L",
        "tCCD_L",
        "tCCD_L_WR",
        "tCCD_L_WR2",
        "tFAW",
        "tCCD_L_WTR",
        "tCCD_S_WTR",
        "tRTP",
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(i, name)| {
        let v = ps(14 + 2 * i);
        (v != 65535).then_some((
            name,
            if name.starts_with("tRFC") {
                v * 1000
            } else {
                v
            },
        ))
    })
    .collect::<Vec<_>>();
    let mut p = timings(
        Layout::Ddr5,
        number,
        ps(4),
        [ps(6), ps(8), ps(10), ps(12)],
        mv,
        None,
        &extra,
    )?;
    p.kind = "expo";
    Some(p)
}
fn ddr5(d: &[u8]) -> Vec<Profile> {
    let mut profiles = vec![];
    // Separate CRCs for the header and every enabled vendor profile.
    if d[640..643] == [12, 74, 0x30] && crc(&d[640..702]) == word(d, 702) {
        for (i, block) in d[704..896].as_chunks::<64>().0.iter().enumerate() {
            if d[643] & (1 << i) != 0
                && !block.starts_with(b"EXPO")
                && crc(&block[..62]) == word(block, 62)
            {
                profiles.extend(ddr5_profile(block, i as u32 + 1));
            }
        }
    }
    // EXPO overlaps XMP slot 3; its CRC covers both profiles together.
    if &d[832..837] == b"EXPO\x10" && crc(&d[832..958]) == word(d, 958) {
        for (i, block) in d[842..922].as_chunks::<40>().0.iter().enumerate() {
            profiles.extend(expo_profile(block, i as u32 + 1));
        }
    }
    if d[19] & 1 == 0 {
        profiles.extend(ddr5_profile(d, 0));
    }
    profiles
}
fn decode(d: &[u8], addr: &str) -> Option<Spd> {
    let (kind, signature, end, maker, start, len) = match d.len() {
        256 if d[2] == 7 && (d[62] == 0 || d[62] >> 4 == 1) => ("DDR1", 7, 63, 64, 73, 18),
        256 if d[2] == 8 => ("DDR2", 8, 63, 64, 73, 18),
        256 => ("DDR3", 11, 126, 117, 128, 18),
        512 => ("DDR4", 12, 126, 320, 329, 20),
        1024 => ("DDR5", 18, 510, 512, 521, 30),
        _ => return None,
    };
    let (manufacturer, profiles) = if matches!(signature, 7 | 8) {
        if d[..63].iter().copied().fold(0, u8::wrapping_add) != d[63] {
            return None;
        }
        let maker = d[64..72].iter().position(|&b| b != 127).map_or("", |bank| {
            let count = bank as u8;
            let parity = if count.count_ones().is_multiple_of(2) {
                128
            } else {
                0
            };
            vendor(count | parity, d[64 + bank])
        });
        let profiles = if signature == 7 {
            ddr1(d)
        } else {
            ddr2(d).into_iter().collect()
        };
        (maker, profiles)
    } else {
        let covered = if signature == 11 && d[0] & 128 != 0 {
            117
        } else {
            end
        };
        if d[2] != signature || d[1] >> 4 != 1 || crc(&d[..covered]) != word(d, end) {
            return None;
        }
        let profiles = match signature {
            11 => ddr3(d),
            12 => ddr4(d),
            _ => ddr5(d),
        };
        (vendor(d[maker], d[maker + 1]), profiles)
    };
    let mut part = &d[start..start + len];
    while matches!(part.last(), Some(0 | 32 | 255)) {
        part = &part[..part.len() - 1];
    }
    let raw = std::str::from_utf8(part)
        .ok()
        .filter(|s| s.is_ascii())
        .unwrap_or_default();
    Some(Spd {
        address: addr.into(),
        kind,
        manufacturer: manufacturer.into(),
        part: label(raw),
        module_revision: (signature == 12 && d[349] != 255).then(|| format!("0x{:02X}", d[349])),
        dram: dram::identify(d, manufacturer, raw, &profiles),
        profiles,
    })
}
pub(super) fn read(path: &Path, addr: &str, size: usize) -> Option<Spd> {
    let mut file = File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .ok()?,
    );
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() != size as u64 {
        return None;
    }
    let mut d = vec![0; size];
    file.read_exact(&mut d).ok()?;
    decode(&d, addr)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn seal(d: &mut [u8], end: usize) {
        let sum = crc(&d[..end]);
        d[end..end + 2].copy_from_slice(&sum.to_le_bytes());
    }
    fn put(d: &mut [u8], i: usize, words: &[u16]) {
        for (j, word) in words.iter().enumerate() {
            let pos = i + j * 2;
            d[pos..pos + 2].copy_from_slice(&word.to_le_bytes());
        }
    }

    // Reject a wire-format change from e.g. 5 to 5.0 on DDR2 and later.
    fn integer_cycles(p: &Profile) -> [u32; 4] {
        let mut value = serde_json::to_value(p).unwrap();
        serde_json::from_value(value["cycles"].take()).unwrap()
    }

    #[test]
    fn dram_identity_requires_corroboration() {
        let mut d = [0; 512];
        d[..5].copy_from_slice(&[0x23, 17, 12, 2, 0x85]);
        d[12..14].copy_from_slice(&[1, 3]);
        d[320..322].copy_from_slice(&[128, 206]);
        d[329..345].copy_from_slice(b"M378A1K43BB2-CRC");
        d[349..353].copy_from_slice(&[67, 128, 206, 0]);
        seal(&mut d, 126);
        let read = |d: &[u8]| serde_json::to_value(decode(d, "1-0050").unwrap()).unwrap();
        let a = read(&d);
        assert_eq!(a["dram"]["die"], "B-die");
        assert_eq!(a["dram"]["stepping"], "0x00");
        let inv = Inventory {
            spd: vec![decode(&d, "1-0050").unwrap()],
            ..Inventory::default()
        };
        let text = crate::display::modules(&inv, 80)
            .into_iter()
            .map(|line| line.text)
            .collect::<Vec<_>>()
            .join("\n");
        for label in ["B-die", "1Rx8", "high", "tRFC", "8 Gbit"] {
            assert!(text.contains(label), "{text}");
        }
        d[329..345].copy_from_slice(b"M378A1K43CB2-CTD");
        d[352] = 255;
        assert_eq!(read(&d)["dram"]["die"], "C-die");
        assert_eq!(read(&d)["dram"]["stepping"], "");
        for code in [173, 78] {
            d[351] = code;
            assert_eq!(read(&d)["dram"]["confidence"], "unknown");
        }
        d[351] = 206;
        d[12] = 9;
        seal(&mut d, 126);
        assert_eq!(read(&d)["dram"]["die"], "");
    }

    fn ddr1_image() -> [u8; 256] {
        let mut d = [0; 256];
        d[..3].copy_from_slice(&[128, 8, 7]);
        d[8..10].copy_from_slice(&[4, 0x60]);
        d[18] = 0x0e; // CL 2.5, 2 and 1.5 at 6, 7.5 and 10 ns
        d[23] = 0x75;
        d[25] = 0xa0;
        d[27..31].copy_from_slice(&[60, 41, 61, 40]);
        d[41..43].copy_from_slice(&[60, 75]);
        d[62] = 0x10;
        d[63] = 0x77;
        d[64..66].copy_from_slice(&[127, 0x98]);
        d[73..91].copy_from_slice(b"EX-DDR1           ");
        d
    }

    #[test]
    fn ddr1_bound_eeprom_and_spd_drivers_preserve_firmware_and_half_cycles() {
        let root = tempfile::tempdir().unwrap();
        let sys = root.path().join("sys");
        let d = ddr1_image();
        let mut bad = d;
        bad[30] ^= 1;
        for (addr, driver, name, bytes) in [
            ("1-0050", "eeprom", "eeprom", &d[..]),
            ("1-0051", "at24", "spd", &d[..]),
            ("1-0052", "at24", "24c02", &d[..]),
            ("1-0053", "eeprom", "eeprom", &bad[..]),
            ("1-0054", "at24", "spd", &d[..128]),
        ] {
            let device = sys.join("devices").join(addr);
            let aliases = sys.join("bus/i2c/drivers").join(driver);
            fs::create_dir_all(&device).unwrap();
            fs::create_dir_all(&aliases).unwrap();
            fs::write(device.join("name"), name).unwrap();
            fs::write(device.join("eeprom"), bytes).unwrap();
            std::os::unix::fs::symlink(device, aliases.join(addr)).unwrap();
        }
        let inv = inventory_at(
            root.path(),
            "MEMORY_DEVICE_0_SIZE=536870912\nMEMORY_DEVICE_0_TYPE=DDR\n\
             MEMORY_DEVICE_0_CONFIGURED_SPEED_MTS=333\nMEMORY_DEVICE_0_CONFIGURED_VOLTAGE=2.5\n\
             MEMORY_DEVICE_1_SIZE=536870912\nMEMORY_DEVICE_1_TYPE=DDR1\n\
             MEMORY_DEVICE_1_CONFIGURED_SPEED_MTS=333\nMEMORY_DEVICE_1_CONFIGURED_VOLTAGE=2.5",
        );
        assert_eq!(inv.modules[0].kind, "DDR");
        assert_eq!(inv.modules[1].kind, "DDR1");
        assert!(inv.controller.sets.is_empty());
        assert_eq!((inv.spd.len(), inv.spd_unreadable), (2, 2));
        for (s, addr) in inv.spd.iter().zip(["1-0050", "1-0051"]) {
            assert_eq!(
                serde_json::to_value(s).unwrap(),
                serde_json::json!({
                    "address": addr, "type": "DDR1", "manufacturer": "Kingston", "part": "EX-DDR1",
                    "profiles": [
                        {"kind":"jedec","number":0,"rate":333,"cycles":[2.5,3,3,7],"mv":2500,
                         "secondary":{"tRC":10,"tRFC":13,"tRRD":2}},
                        {"kind":"jedec","number":0,"rate":267,"cycles":[2,3,2,6],"mv":2500,
                         "secondary":{"tRC":8,"tRFC":10,"tRRD":2}},
                        {"kind":"jedec","number":0,"rate":200,"cycles":[1.5,2,2,4],"mv":2500,
                         "secondary":{"tRC":6,"tRFC":8,"tRRD":2}}
                    ]
                })
            );
        }
        let text = crate::display::modules(&inv, 100)
            .into_iter()
            .map(|l| l.text)
            .collect::<Vec<_>>()
            .join("\n");
        let (firmware, stored) = text.split_once("Stored SPD").unwrap();
        assert_eq!(firmware.matches("166.5 MHz equiv.").count(), 2);
        assert_eq!(firmware.matches("Configured 2.500 V").count(), 2);
        for point in [
            "333 MT/s · 2.5-3-3-7",
            "267 MT/s · 2-3-2-6",
            "200 MT/s · 1.5-2-2-4",
        ] {
            assert_eq!(stored.matches(point).count(), 2);
        }
    }

    #[test]
    fn ddr1_sparse_cas_revision_and_reserved_fields() {
        let changed = |changes: &[(usize, u8)]| {
            let mut d = ddr1_image();
            for &(pos, b) in changes {
                d[pos] = b;
            }
            d[63] = d[..63].iter().copied().fold(0, u8::wrapping_add);
            decode(&d, "1-0050")
        };
        let rev0 = changed(&[(18, 0x0a), (62, 0), (65, 0x18)]).expect("DDR1 revision 0");
        assert!(rev0.manufacturer.is_empty());
        assert_eq!(rev0.profiles.len(), 2);
        assert_eq!(rev0.profiles[0].secondary, BTreeMap::from([("tRRD", 2)]));
        assert_eq!(rev0.profiles[1].rate, 200);
        let rev1 = changed(&[(23, 0x7a), (41, 255), (42, 255)]).unwrap();
        assert_eq!(rev1.profiles.len(), 2);
        assert_eq!(rev1.profiles[1].rate, 200);
        assert_eq!(
            rev1.profiles[0].secondary,
            BTreeMap::from([("tRFC", 43), ("tRRD", 2)])
        );
        let high = changed(&[(18, 0x60), (9, 0x50), (23, 0x67), (41, 254)]).unwrap();
        assert_eq!(high.profiles.len(), 2);
        assert_eq!(integer_cycles(&high.profiles[0]), [4, 4, 3, 8]);
        assert_eq!(high.profiles[0].secondary["tRC"], 51);
        assert_eq!(high.profiles[1].rate, 299);
        let low = changed(&[(18, 1), (9, 0xa0), (28, 3), (41, 0), (42, 0)]).unwrap();
        assert_eq!(low.profiles.len(), 1);
        assert_eq!(integer_cycles(&low.profiles[0]), [1, 2, 2, 4]);
        assert!(low.profiles[0].secondary.is_empty());
        assert_eq!(changed(&[(25, 0xff)]).unwrap().profiles.len(), 2);
        for edit in [
            (8, 5),
            (9, 0),
            (9, 0x5a),
            (9, 6),
            (18, 0),
            (18, 0x8e),
            (27, 3),
            (29, 0),
            (30, 0),
        ] {
            assert!(changed(&[edit]).unwrap().profiles.is_empty(), "{edit:?}");
        }
        assert!(changed(&[(62, 0x20)]).is_none());
    }

    #[test]
    fn ddr2_fractional_and_extended_refresh() {
        let mut d = [0; 256];
        d[..3].copy_from_slice(&[128, 8, 8]);
        d[8..10].copy_from_slice(&[5, 0x30]);
        d[18] = 0x30;
        d[27..31].copy_from_slice(&[60, 30, 60, 45]);
        d[36..39].copy_from_slice(&[60, 30, 30]);
        d[40..43].copy_from_slice(&[0x17, 60, 2]); // 60.25 and 258.5 ns
        d[63] = d[..63].iter().copied().fold(0, u8::wrapping_add);
        let p = serde_json::to_value(decode(&d, "").unwrap().profiles).unwrap();
        assert_eq!(
            p[0]["secondary"],
            serde_json::json!({
                "tRC":21, "tRFC":87, "tRRD":3, "tWR":5, "tWTR":3, "tRTP":3
            })
        );
    }

    #[test]
    fn ddr3_xmp_has_independent_timebase_and_cas_mask() {
        let mut d = [0; 256];
        d[..3].copy_from_slice(&[0x12, 0x11, 11]);
        d[9..13].copy_from_slice(&[0x11, 1, 8, 12]);
        d[14..24].copy_from_slice(&[32, 0, 108, 120, 108, 60, 108, 0x11, 32, 140]);
        d[24..30].copy_from_slice(&[0, 5, 60, 60, 0, 240]);
        d[38] = 20;
        d[176..185].copy_from_slice(&[12, 74, 2, 0x13, 0, 0, 1, 8, 0x11]);
        d[220..232].copy_from_slice(&[0x2d, 10, 90, 32, 0, 80, 90, 100, 120, 16, 240, 74]);
        d[234..241].copy_from_slice(&[0, 5, 60, 60, 0, 200, 60]);
        d[249] = 3; // XMP 1.3 signed fine tRCD, not the base offset
        seal(&mut d, 126);
        let p = serde_json::to_value(decode(&d, "").unwrap().profiles).unwrap();
        assert_eq!(
            p[0],
            serde_json::json!({
                "kind":"xmp", "number":2, "rate":1600, "cycles":[9,11,9,24], "mv":1650,
                "secondary":{"tRC":33,"tRFC":128,"tCWL":8,"tRRD":6,"tWR":12,"tWTR":6,"tRTP":6,"tFAW":20}
            })
        );
        assert_eq!(
            p[1]["secondary"],
            serde_json::json!({
                "tRC":34,"tRFC":107,"tRRD":5,"tWR":10,"tWTR":5,"tRTP":5,"tFAW":20
            })
        );
        d[184] = 0;
        assert_eq!(decode(&d, "").unwrap().profiles.len(), 1);
    }

    #[test]
    fn ddr4_jedec_and_xmp_secondary_are_not_interchangeable() {
        let mut d = [0; 512];
        d[1..3].copy_from_slice(&[0x11, 12]);
        d[18] = 5;
        d[21] = 128;
        d[24..30].copy_from_slice(&[110, 110, 110, 0x11, 0, 110]);
        put(&mut d, 30, &[2800, 2080, 1280]);
        d[36..46].copy_from_slice(&[0, 168, 30, 40, 40, 0, 120, 0, 20, 60]);
        d[119] = 2;
        d[384..388].copy_from_slice(&[12, 74, 1, 32]);
        d[393] = 163;
        d[396] = 5;
        d[401..407].copy_from_slice(&[80, 90, 90, 16, 180, 14]);
        put(&mut d, 407, &[2400, 1600, 960]);
        d[413..417].copy_from_slice(&[0, 160, 30, 40]);
        d[425] = 3;
        seal(&mut d, 126);
        let p = serde_json::to_value(decode(&d, "").unwrap().profiles).unwrap();
        assert_eq!(
            p[0]["secondary"],
            serde_json::json!({
                "tRC":54,"tRFC1":480,"tRFC2":320,"tRFC4":192,"tFAW":32,"tRRD_S":6,"tRRD_L":9
            })
        );
        assert_eq!(
            p[1]["secondary"],
            serde_json::json!({
                "tRC":74,"tRFC1":560,"tRFC2":416,"tRFC4":256,"tFAW":34,"tRRD_S":7,"tRRD_L":8,
                "tCCD_L":8,"tWR":24,"tWTR_S":4,"tWTR_L":12
            })
        );
        d[17] = 1;
        seal(&mut d, 126);
        assert!(decode(&d, "").unwrap().profiles.is_empty());
    }

    fn ddr5_image() -> [u8; 1024] {
        let mut d = [0; 1024];
        d[1..4].copy_from_slice(&[0x12, 18, 2]);
        d[25] = 4;
        put(&mut d, 20, &[416]);
        put(
            &mut d,
            30,
            &[16000, 16000, 16000, 32000, 48000, 30000, 295, 160, 130, 90],
        );
        for (i, ps, floor) in [
            (70, 5000, 8),
            (82, 10666, 32),
            (91, 7500, 12),
            (94, 2500, 4),
        ] {
            put(&mut d, i, &[ps]);
            d[i + 2] = floor;
        }
        seal(&mut d, 510);
        d[640..644].copy_from_slice(&[12, 74, 0x30, 1]);
        seal(&mut d[640..], 62);
        d[705] = 0x27;
        put(&mut d, 709, &[333, 32]);
        put(
            &mut d,
            717,
            &[
                10000, 12000, 12000, 26000, 38000, 30000, 280, 160, 130, 5000,
            ],
        );
        d[737] = 8;
        put(&mut d, 756, &[10666]);
        d[758] = 36;
        d[764] = 2;
        seal(&mut d[704..], 62);
        d
    }

    #[test]
    fn health_ddr5_samsung_requires_chip_id_and_geometry() {
        let mut d = ddr5_image();
        d[6] = 32;
        d[235] = 0x22;
        d[512..514].copy_from_slice(&[128, 206]);
        let part = b"M323R2GA3BB0-CQKOD";
        d[521..521 + part.len()].copy_from_slice(part);
        for (density, chip, die) in [(4, 206, "B-die"), (5, 206, ""), (4, 173, "")] {
            d[4] = density;
            d[552..555].copy_from_slice(&[128, chip, 255]);
            seal(&mut d, 510);
            let module = serde_json::to_value(decode(&d, "1-0050").unwrap()).unwrap();
            assert_eq!(module["dram"]["die"], die);
        }
    }

    #[test]
    fn ddr5_units_nck_floors_and_versioned_fields() {
        let mut d = ddr5_image();
        let p = serde_json::to_value(decode(&d, "").unwrap().profiles).unwrap();
        assert_eq!(
            p[0],
            serde_json::json!({
                "kind":"xmp", "number":1, "rate":6000, "cycles":[30,36,36,78], "mv":1350,
                "secondary":{"tRC":114,"tWR":90,"tRFC1":840,"tRFC2":480,"tRFCsb":390,
                             "tRRD_L":15,"tFAW":36,"CR":2}
            })
        );
        assert_eq!(
            p[1]["secondary"],
            serde_json::json!({
                "tRC":116,"tWR":72,"tRFC1":708,"tRFC2":384,"tRFCsb":312,
                "tRRD_L":12,"tFAW":32,"tRTP":18,"tCCD_M":6
            })
        );
        d[1] = 0x11;
        d[4] = 0x44;
        seal(&mut d, 510);
        let p = serde_json::to_value(decode(&d, "").unwrap().profiles).unwrap();
        assert!(p[1]["secondary"].get("tCCD_M").is_none());
        assert_eq!(p[1]["secondary"]["tRFC1_dlr"], 216);
        for index in [645, 720, 643] {
            let mut bad = d;
            bad[index] ^= 1;
            if index == 643 {
                seal(&mut bad[640..], 62);
            }
            let p = decode(&bad, "").unwrap().profiles;
            assert_eq!((p.len(), p[0].kind), (1, "jedec"));
        }
        d[70] ^= 1;
        assert!(decode(&d, "").is_none());
    }

    #[test]
    fn expo_has_independent_period_and_crc_alongside_xmp() {
        let mut d = ddr5_image();
        d[832..838].copy_from_slice(b"EXPO\x10\x33");
        d[842] = 0x27;
        put(
            &mut d,
            846,
            &[
                333, 10000, 12000, 12000, 26000, 38000, 30000, 280, 160, 130, 5000, 5000, 10000,
                9000, 12000, 9000, 3000, 8000,
            ],
        );
        d.copy_within(842..882, 882);
        put(&mut d, 886, &[400]);
        seal(&mut d[832..], 126);
        let s = decode(&d, "5-0050").unwrap();
        let kinds = |s: &Spd| {
            s.profiles
                .iter()
                .map(|p| (p.kind, p.number))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            kinds(&s),
            [("xmp", 1), ("expo", 1), ("expo", 2), ("jedec", 0)]
        );
        let p = &s.profiles[1];
        assert_eq!(
            (integer_cycles(p), p.rate, p.mv),
            ([30, 36, 36, 78], 6000, 1350)
        );
        assert_eq!(
            p.secondary,
            BTreeMap::from([
                ("tRC", 114),
                ("tWR", 90),
                ("tRFC1", 840),
                ("tRFC2", 480),
                ("tRFCsb", 390),
                ("tRRD_L", 15),
                ("tCCD_L", 15),
                ("tCCD_L_WR", 30),
                ("tCCD_L_WR2", 27),
                ("tFAW", 36),
                ("tCCD_L_WTR", 27),
                ("tCCD_S_WTR", 9),
                ("tRTP", 24)
            ])
        );
        assert_eq!(s.profiles[2].secondary["tRFC1"], 700);
        let inv = Inventory {
            spd: vec![s],
            ..Default::default()
        };
        let lines = crate::display::modules(&inv, 40);
        assert!(lines.iter().any(|l| l.text.contains("EXPO #2")));
        d[919] ^= 1;
        assert_eq!(
            kinds(&decode(&d, "5-0050").unwrap()),
            [("xmp", 1), ("jedec", 0)]
        );
        d[836] = 0x20;
        seal(&mut d[832..], 126);
        assert_eq!(
            kinds(&decode(&d, "5-0050").unwrap()),
            [("xmp", 1), ("jedec", 0)]
        );
    }

    #[test]
    fn stored_profiles_wrap_beneath_their_own_header() {
        let inv = Inventory {
            spd: vec![decode(&ddr5_image(), "5-0050").unwrap()],
            ..Default::default()
        };
        let lines = crate::display::modules(&inv, 40);
        let text = lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let (_, stored) = text.split_once("Stored SPD").unwrap();
        let (xmp, jedec) = stored.split_once("JEDEC base").unwrap();
        assert!(xmp.contains("XMP 3.0 #1") && xmp.contains("tRFC1=840"));
        assert!(jedec.contains("tRFC1=708") && jedec.contains("tRTP=18"));
        assert!(stored.lines().all(|s| s.chars().count() <= 40));
    }

    #[test]
    fn legacy_spd_validates_checksum_crc_lengths_and_timebases() {
        let mut d = [0u8; 256];
        d[..3].copy_from_slice(&[128, 8, 8]);
        d[8..10].copy_from_slice(&[5, 0x30]);
        d[18] = 0x30;
        d[27..31].copy_from_slice(&[60, 0, 60, 45]);
        d[63] = d[..63].iter().copied().fold(0, u8::wrapping_add);
        d[64] = 0xce;
        d[73..77].copy_from_slice(b"EX-2");
        let spd = decode(&d, "2-0050").unwrap();
        assert_eq!(
            (spd.kind, spd.manufacturer.as_str(), spd.part.as_str()),
            ("DDR2", "Samsung", "EX-2")
        );
        let p = &spd.profiles[0];
        assert_eq!(
            (p.rate, integer_cycles(p), p.mv),
            (667, [5, 5, 5, 15], 1800)
        );
        d[30] ^= 1;
        assert!(decode(&d, "").is_none());
        d.fill(0);
        d[..3].copy_from_slice(&[0x92, 0x11, 11]);
        d[6] = 2;
        d[9..13].copy_from_slice(&[0x11, 1, 8, 12]);
        d[14..23].copy_from_slice(&[32, 0, 108, 0, 108, 0, 108, 1, 32]);
        d[117..119].copy_from_slice(&[128, 44]);
        d[128..132].copy_from_slice(b"EX-3");
        for (header, end) in [(0x92, 117), (0x12, 126)] {
            d[0] = header;
            let sum = crc(&d[..end]);
            d[126..128].copy_from_slice(&sum.to_le_bytes());
            let spd = decode(&d, "3-0050").unwrap();
            assert_eq!(
                (spd.kind, spd.manufacturer.as_str(), spd.part.as_str()),
                ("DDR3", "Micron", "EX-3")
            );
            let p = &spd.profiles[0];
            assert_eq!(
                (p.rate, integer_cycles(p), p.mv),
                (1333, [9, 9, 9, 24], 1350)
            );
            d[9] ^= 1;
            assert!(decode(&d, "").is_none());
            d[9] ^= 1;
        }
        d[11] = 0;
        seal(&mut d, 126);
        assert!(decode(&d, "").unwrap().profiles.is_empty());
    }

    #[test]
    fn ddr4_and_xmp_are_separate_and_bad_crc_is_rejected() {
        assert_eq!(crc(b"123456789"), 0x31c3);
        let mut d = [0; 512];
        d[1] = 17;
        d[2] = 12;
        d[18] = 5;
        d[21] = 128;
        d[24..29].copy_from_slice(&[110, 110, 110, 1, 0]);
        d[384..388].copy_from_slice(&[12, 74, 1, 32]);
        d[393] = 163;
        d[396] = 5;
        d[401..406].copy_from_slice(&[80, 90, 90, 0, 180]);
        seal(&mut d, 126);
        let p = decode(&d, "0-0051").unwrap().profiles;
        assert_eq!(
            (p[0].number, p[0].mv, integer_cycles(&p[0])),
            (1, 1350, [16, 18, 18, 36])
        );
        assert_eq!((p[1].rate, integer_cycles(&p[1])), (3200, [22, 22, 22, 52]));
        d[25] ^= 1;
        assert!(decode(&d, "0-0051").is_none());
        assert!(decode(&d[..511], "").is_none());
    }
    #[test]
    fn ddr5_uses_supported_cas_and_nominal_period() {
        let mut d = [0; 1024];
        d[1] = 16;
        d[2] = 18;
        d[25] = 4;
        for (i, n) in [
            (20, 416u16),
            (30, 16000),
            (32, 16000),
            (34, 16000),
            (36, 32000),
        ] {
            d[i..i + 2].copy_from_slice(&n.to_le_bytes());
        }
        seal(&mut d, 510);
        let p = decode(&d, "0-0050").unwrap().profiles;
        assert_eq!((p[0].rate, integer_cycles(&p[0])), (4800, [40, 39, 39, 77]));
    }
}
