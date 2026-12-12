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
fn timings(
    number: u32,
    period: u32,
    times: [u32; 4],
    mv: u32,
    cas: Option<Vec<u32>>,
) -> Option<Profile> {
    if !(125..=2500).contains(&period)
        || !(500..=3600).contains(&mv)
        || times.iter().any(|v| !(1..=200000).contains(v))
    {
        return None;
    }
    // DDR transfer rates use two edges. Allow a 1 ps quantization error, not an arbitrary bin.
    let close = |r: &u32| (period * r).abs_diff(2_000_000) <= *r;
    let nominal = if number > 0 {
        DDR4.into_iter()
            .chain((1600..=7200).step_by(100))
            .filter(close)
            .min()
    } else if mv == 1100 {
        (3200..=12800).step_by(400).find(close)
    } else {
        DDR4.into_iter().find(close)
    };
    let rate = nominal.unwrap_or((2_000_000 + period / 2) / period);
    let mut cycles = times.map(|t| match nominal {
        Some(r) => ((t - 1) * r).div_ceil(2_000_000).max(1),
        None => t.div_ceil(period),
    });
    if let Some(allowed) = cas {
        cycles[0] = allowed.into_iter().find(|&cl| cl >= cycles[0])?;
    }
    if cycles.iter().any(|&v| v > 2048) {
        return None;
    }
    Some(Profile {
        kind: if number == 0 { "jedec" } else { "xmp" },
        number,
        rate,
        cycles,
        mv,
    })
}
fn ddr4(d: &[u8]) -> Vec<Profile> {
    let mut result = vec![];
    if d[17] != 0 {
        return result;
    }
    let ps = |i: usize, j: usize| (i32::from(d[i]) * 125 + i32::from(d[j] as i8)).max(0) as u32;
    let tras = |i: usize| (u32::from(d[i] & 15) * 256 + u32::from(d[i + 1])) * 125;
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
                tras(p + 11),
            ];
            result.extend(timings(i as u32 + 1, ps(p + 3, p + 38), values, mv, None));
        }
    }
    let start = if d[23] & 128 != 0 { 23 } else { 7 };
    let allowed = (0..30)
        .filter(|i| d[20 + i / 8] & (1 << (i % 8)) != 0)
        .map(|i| start + i as u32)
        .collect();
    result.extend(timings(
        0,
        ps(18, 125),
        [ps(24, 123), ps(25, 122), ps(26, 121), tras(27)],
        1200,
        Some(allowed),
    ));
    result
}
fn word(d: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([d[i], d[i + 1]])
}
fn ddr5(d: &[u8]) -> Vec<Profile> {
    let allowed = (0..40)
        .filter(|i| d[24 + i / 8] & (1 << (i % 8)) != 0)
        .map(|i| 20 + 2 * i as u32)
        .collect();
    timings(
        0,
        word(d, 20).into(),
        [30, 32, 34, 36].map(|i| word(d, i).into()),
        1100,
        Some(allowed),
    )
    .into_iter()
    .collect()
}
fn decode(d: &[u8], addr: &str) -> Option<Spd> {
    let (kind, signature, end, maker, start, len) = match d.len() {
        512 => ("DDR4", 12, 126, 320, 329, 20),
        1024 => ("DDR5", 18, 510, 512, 521, 30),
        _ => return None,
    };
    if d[2] != signature || d[1] >> 4 != 1 || crc(&d[..end]) != word(d, end) {
        return None;
    }
    let mut part = &d[start..start + len];
    while matches!(part.last(), Some(0 | 32 | 255)) {
        part = &part[..part.len() - 1];
    }
    let part = if part.is_ascii() {
        label(&String::from_utf8_lossy(part))
    } else {
        String::new()
    };
    let profiles = if signature == 12 { ddr4(d) } else { ddr5(d) };
    Some(Spd {
        address: addr.into(),
        kind,
        manufacturer: vendor(d[maker], d[maker + 1]).into(),
        part,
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
            (p[0].number, p[0].mv, p[0].cycles),
            (1, 1350, [16, 18, 18, 36])
        );
        assert_eq!((p[1].rate, p[1].cycles), (3200, [22, 22, 22, 52]));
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
        assert_eq!((p[0].rate, p[0].cycles), (4800, [40, 39, 39, 77]));
    }
}
