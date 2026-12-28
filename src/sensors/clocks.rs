//! CPU package clocks are independent of CPUFreq and core temperature pairing.
use super::*;
use rustix::fs::{Mode, OFlags, open};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::FileExt;

type Die = (u32, u32);

fn valid_ratio(khz: i64) -> bool {
    (100_000..=12_700_000).contains(&khz) && khz % 100_000 == 0
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    sampled_ms: u64,
    // Null is a valid missing sample (e.g. suspend). Omission is not.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    tsc_khz: Option<u32>,
    uncore: Vec<Uncore>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Uncore {
    package: u32,
    die: u32,
    khz: u32,
}

fn snapshot(system: &Path) -> Option<Record> {
    let data = service::read(system, "clocks.json")?;
    let record: Record = service::parse(&data, &["uncore"])?;
    if !service::fresh(
        record.version,
        record.sampled_ms,
        service::now_ms(),
        service::SENSOR_AGE,
    ) || record
        .tsc_khz
        .is_some_and(|n| !(100_000..=10_000_000).contains(&n))
        || record.uncore.len() > 32
    {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    for item in &record.uncore {
        if item.package > 9999
            || item.die > 9999
            || !seen.insert((item.package, item.die))
            || !valid_ratio(i64::from(item.khz))
        {
            return None;
        }
    }
    Some(record)
}

pub(super) struct Platform {
    ratio: Option<u32>,
    stepped: bool,
    ring_msr: bool,
}

impl Platform {
    pub(super) fn detect(system: &Path) -> (String, Self) {
        let mut fields = HashMap::new();
        if let Ok(file) = File::open(system.join("proc/cpuinfo")) {
            for line in BufReader::new(file.take(65_536))
                .lines()
                .take(128)
                .map_while(Result::ok)
            {
                if let Some((k, v)) = line.split_once(':') {
                    fields
                        .entry(k.trim().to_owned())
                        .or_insert_with(|| clean(v));
                }
            }
        }
        let name = fields
            .remove("model name")
            .or_else(|| fields.remove("Processor"))
            .or_else(|| fields.remove("Hardware"))
            .unwrap_or_default();
        let field = |k| fields.get(k).map(String::as_str).unwrap_or("");
        let model = (field("vendor_id") == "GenuineIntel"
            && field("cpu family") == "6"
            && field("model").bytes().all(|b| b.is_ascii_digit()))
        .then(|| field("model").parse::<u32>().ok())
        .flatten();
        // Only Sandy Bridge through Broadwell have this relationship. On later
        // models the TSC has a separate crystal, not the base clock as its source.
        let ratio = match model {
            Some(42 | 45 | 58 | 60 | 61 | 62 | 63 | 69 | 70 | 71 | 79 | 86) => {
                re!(r"@ ([0-9])\.([0-9])0GHz$")
                    .captures(&name)
                    .and_then(|m| format!("{}{}", &m[1], &m[2]).parse().ok())
                    .filter(|n| *n != 0)
            }
            _ => None,
        };
        let dmi = system.join("sys/class/dmi/id");
        let stepped = ratio.is_some()
            && hwmon::ms7883(
                &dmi,
                &text(dmi.join("board_vendor")),
                &text(dmi.join("board_name")),
            );
        let ring_msr = ratio.is_some() && matches!(model, Some(63 | 79 | 86));
        (
            name,
            Self {
                ratio,
                stepped,
                ring_msr,
            },
        )
    }

    pub(super) fn read(&self, root: &Path, topology: &HashMap<u32, cpu::Core>) -> Vec<Sensor> {
        let Some(system) = root.parent() else {
            return vec![];
        };
        let driver = root.join("devices/system/cpu/intel_uncore_frequency");
        let mut dies = BTreeMap::new();
        for path in entries(&driver) {
            let Some(m) = re!(r"^package_([0-9]{2,4})_die_([0-9]{2,4})$").captures(name(&path))
            else {
                continue;
            };
            let (Ok(package), Ok(die)) = (m[1].parse(), m[2].parse()) else {
                continue;
            };
            let khz = number(path.join("current_freq_khz"));
            dies.insert(
                (package, die),
                (format!("intel_uncore_frequency/{}", &m[0]), khz),
            );
        }
        if self.ring_msr && matches!(driver.try_exists(), Ok(false)) {
            for (die, cpu) in representatives(topology) {
                if let Some(khz) = msr_khz(system, cpu) {
                    dies.insert(die, (format!("cpu{cpu} MSR 0x621"), Ok(khz)));
                }
            }
        }
        let denied = dies.values().any(|(_, khz)| *khz == Err("denied"));
        let record = (self.ratio.is_some() || denied)
            .then(|| snapshot(system))
            .flatten();
        let missing = if record.is_some() {
            "unavailable"
        } else {
            "sampler_unavailable"
        };
        let stamp = record.as_ref().map(|r| r.sampled_ms);
        let mut rows = Vec::new();
        let mut base = Err(missing);
        if let Some(ratio) = self.ratio {
            let mut source = format!("TSC ÷ {ratio}");
            let tsc = match &record {
                Some(sample) => sample.tsc_khz,
                None if system == Path::new("/") => {
                    // A boot calibration is fixed. Look it up at most once, and
                    // only on supported CPUs without a fresh service sample.
                    static BOOT_KHZ: std::sync::LazyLock<Option<u32>> =
                        std::sync::LazyLock::new(|| calibration(&query::Query::Tsc.output()?));
                    if BOOT_KHZ.is_some() {
                        source.push_str(", kernel calibration");
                    }
                    *BOOT_KHZ
                }
                None => None,
            };
            base = tsc
                .map(|khz| f64::from(khz) / 1000. / f64::from(ratio))
                .ok_or(missing);
            if self.stepped {
                source.push_str(", in steps of 1/32 MHz");
                base = base.map(|mhz| (mhz * 32.).round_ties_even() / 32.);
            }
            let mut row = Sensor::new(
                "clock:base",
                "Base clock",
                Kind::CpuClock,
                base,
                "bus_clock",
                &source,
            );
            row.sample_ms = stamp.filter(|_| row.value.is_some());
            rows.push(row);
        }
        let single = dies.len() == 1;
        for ((package, die), (source, direct)) in dies {
            let cached = direct == Err("denied");
            let khz = if cached {
                record
                    .as_ref()
                    .and_then(|r| {
                        r.uncore
                            .iter()
                            .find(|u| (u.package, u.die) == (package, die))
                    })
                    .map(|u| i64::from(u.khz))
                    .ok_or(missing)
            } else {
                direct
            };
            // The driver reports the ratio times 100 MHz even on systems where
            // the ring follows a different base. Never assume a missing BCLK.
            let mhz = match khz {
                Ok(n) if valid_ratio(n) => {
                    if self.ratio.is_some() {
                        base.map(|b| n as f64 / 100_000. * b)
                    } else {
                        Ok(n as f64 / 1000.)
                    }
                }
                Ok(_) => Err("unavailable"),
                Err(reason) => Err(reason),
            };
            let (name, scale) = if self.ratio.is_some() {
                ("ring", "base clock")
            } else {
                ("uncore", "100 MHz")
            };
            let label = if single {
                if self.ratio.is_some() {
                    "Ring clock"
                } else {
                    "Uncore clock"
                }
                .to_owned()
            } else {
                format!("CPU {package} die {die} {name} clock")
            };
            let mut row = Sensor::new(
                format!("clock:ring:{package}:{die}"),
                &label,
                Kind::CpuClock,
                mhz,
                "ring_clock",
                &format!("{source} × {scale}"),
            );
            row.sample_ms = stamp.filter(|_| cached && row.value.is_some());
            rows.push(row);
        }
        rows
    }
}

fn representatives(topology: &HashMap<u32, cpu::Core>) -> BTreeMap<Die, u32> {
    let mut cpus = BTreeMap::new();
    for (&cpu, &(socket, die, _)) in topology {
        let entry = cpus.entry((socket, die)).or_insert(cpu);
        *entry = cpu.min(*entry);
    }
    cpus
}

fn msr_khz(system: &Path, cpu: u32) -> Option<i64> {
    let path = system.join(format!("dev/cpu/{cpu}/msr"));
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = File::from(open(path, flags, Mode::empty()).ok()?);
    let mut bytes = [0; 8];
    // MSR_UNCORE_PERF_STATUS: read one register only. Never retry a short
    // pread at an incremented offset: MSR offsets are indices, not bytes.
    if file.read_at(&mut bytes, 0x621).ok()? != bytes.len() || bytes == [0xff; 8] {
        return None;
    }
    let ratio = bytes[0] & 0x7f;
    (ratio > 0).then_some(i64::from(ratio) * 100_000)
}

fn calibration(log: &str) -> Option<u32> {
    let mut detected = None;
    let mut refined = None;
    for line in log.lines() {
        let line = line.trim();
        if line.starts_with("tsc: Marking TSC unstable") {
            return None;
        }
        let (value, target) = if let Some(rate) = line
            .strip_prefix("tsc: Refined TSC clocksource calibration: ")
            .and_then(|s| s.strip_suffix(" MHz"))
        {
            (rate, &mut refined)
        } else if let Some(rate) = line
            .strip_prefix("tsc: Detected ")
            .and_then(|s| s.strip_suffix(" MHz TSC"))
        {
            (rate, &mut detected)
        } else {
            continue;
        };
        // A "MHz processor" line by itself is not a TSC calibration.
        let m = re!(r"^([0-9]{3,5})\.([0-9]{3})$").captures(value)?;
        let khz = m[1].parse::<u32>().ok()? * 1000 + m[2].parse::<u32>().ok()?;
        if !(100_000..=10_000_000).contains(&khz) {
            return None;
        }
        *target = Some(khz);
    }
    refined.or(detected)
}

#[test]
fn kernel_calibration_prefers_refined_tsc_and_ignores_nominal_cpu_mhz() {
    let detected = "tsc: Detected 2290.000 MHz TSC";
    let refined = "tsc: Refined TSC clocksource calibration: 2290.118 MHz";
    assert_eq!(
        calibration(&format!("{detected}\n{refined}\n")),
        Some(2_290_118)
    );
    assert_eq!(calibration(detected), Some(2_290_000));
    for invalid in [
        "tsc: Detected 2200.000 MHz processor",
        "tsc: Detected 2290.00 MHz TSC",
        "tsc: Detected 99.999 MHz TSC",
        "tsc: Detected 10000.001 MHz TSC",
        "other: tsc: Detected 2290.000 MHz TSC",
    ] {
        assert_eq!(calibration(invalid), None);
    }
    assert_eq!(
        calibration(&format!(
            "{refined}\ntsc: Marking TSC unstable due to hardware"
        )),
        None
    );
}
