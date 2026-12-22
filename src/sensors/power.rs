//! Powercap domains can overlap: keep each domain and its limits independent.
use super::*;
use rustix::fs::{Mode, OFlags, open, openat};
use rustix::time::{ClockId, clock_gettime};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    sampled_ms: u64,
    zones: Vec<Zone>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Zone {
    zone: String,
    name: String,
    watts: f64,
}
fn package() -> &'static regex::Regex {
    re!(r"^package-([0-9]{1,6})(?:-die-([0-9]{1,6}))?$")
}
fn rapl() -> &'static regex::Regex {
    re!(r"^(intel-rapl(?:-mmio|-tpmi)?|amd-rapl):[0-9a-f]{1,8}$")
}

fn parse(data: &[u8], now: u64) -> Option<Record> {
    if data.len() > 16384 || !data.is_ascii() {
        return None;
    }
    // Derived struct deserializers also accept positional arrays. Require named
    // objects, then deserialize the original bytes to reject duplicate keys.
    let shape: serde_json::Value = serde_json::from_slice(data).ok()?;
    if !shape
        .get("zones")?
        .as_array()?
        .iter()
        .all(serde_json::Value::is_object)
    {
        return None;
    }
    let record: Record = serde_json::from_slice(data).ok()?;
    if record.version != 1 || now.checked_sub(record.sampled_ms)? > 8000 || record.zones.len() > 32
    {
        return None;
    }
    let mut seen = HashSet::new();
    for z in &record.zones {
        if !seen.insert(&z.zone)
            || !rapl().is_match(&z.zone)
            || !package().is_match(&z.name)
            || !(0.0..=10000.0).contains(&z.watts)
            || (z.watts * 10.0).fract() != 0.0
        {
            return None;
        }
    }
    Some(record)
}
fn cache() -> Option<Record> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let dir = File::from(
        open(
            "/run/omarchy-hwinfo",
            flags | OFlags::DIRECTORY,
            Mode::empty(),
        )
        .ok()?,
    );
    let d = dir.metadata().ok()?;
    if d.mode() & 0o022 != 0 {
        return None;
    }
    let file = File::from(openat(&dir, "power.json", flags, Mode::empty()).ok()?);
    let f = file.metadata().ok()?;
    if !f.is_file() || f.uid() != d.uid() || f.mode() & 0o022 != 0 || f.len() > 16384 {
        return None;
    }
    let mut data = Vec::new();
    file.take(16385).read_to_end(&mut data).ok()?;
    let now = clock_gettime(ClockId::Boottime);
    parse(
        &data,
        now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000,
    )
}

pub(super) struct Counter {
    at: Instant,
    energy: i64,
    range: Option<i64>,
}
impl Counter {
    fn watts(&self, old: &Self) -> Reading {
        let seconds = self.at.duration_since(old.at).as_secs_f64();
        if !(0.2..=8.).contains(&seconds) || self.range != old.range {
            return Err("warming");
        }
        let mut change = self.energy - old.energy;
        if change < 0 {
            // A drop away from either edge is much more likely a reset than a wrap.
            let top = self.range.ok_or("warming")?;
            if old.energy < top - top / 5 || self.energy > top / 5 {
                return Err("warming");
            }
            change += top;
        }
        let watts = change as f64 / (seconds * 1e6);
        if watts <= 10000. {
            Ok(watts)
        } else {
            Err("warming")
        }
    }
}
fn zones(root: &Path) -> Vec<PathBuf> {
    let pattern = re!(r"^[A-Za-z0-9_-]+(?::[0-9a-f]{1,8}){1,6}$");
    let mut queue = entries(root.join("class/powercap"));
    let mut seen = HashSet::new();
    let mut found = vec![];
    while let Some(entry) = queue.pop() {
        if seen.len() >= 256 {
            break;
        }
        let Some(p) = resolve(&entry, root) else {
            continue;
        };
        if !p.is_dir() || !seen.insert(p.clone()) {
            continue;
        }
        queue.extend(
            entries(&p)
                .into_iter()
                .filter(|child| pattern.is_match(name(child))),
        );
        if pattern.is_match(name(&p)) {
            found.push(p)
        }
    }
    found.sort_by_cached_key(|p| natural(name(p)));
    found
}

pub(super) fn collect(root: &Path, previous: &mut HashMap<PathBuf, Counter>) -> Vec<Group> {
    let mut groups: HashMap<String, Group> = HashMap::new();
    let mut next = HashMap::new();
    let cached = std::cell::LazyCell::new(cache);
    for path in zones(root) {
        let zone = name(&path);
        let raw = clean(&text(path.join("name")));
        if raw.is_empty() {
            continue;
        }
        let key = zone.split(':').take(2).collect::<Vec<_>>().join(":");
        let pkg = package().captures(&raw);
        let domain = match raw.as_str() {
            _ if pkg.is_some() => "Package",
            "core" => "CPU core domain",
            "uncore" => "Uncore domain",
            "dram" => "DRAM domain",
            "psys" => "Platform (PSys)",
            "gpu" => "Integrated GPU domain",
            other => other,
        };
        let group = groups.entry(key.clone()).or_insert_with(|| {
            let title = if let Some(m) = &pkg {
                let die = m
                    .get(2)
                    .map(|d| format!(" · die {}", d.as_str()))
                    .unwrap_or_default();
                format!("CPU package {}{die}", &m[1])
            } else {
                format!("Power domains · {raw}")
            };
            Group::new(
                format!("powercap:{key}"),
                "cpu_power",
                &title,
                &format!("powercap · {key}"),
            )
        });
        let title = format!("{domain} power");
        let direct = path.join("power_uw");
        let energy = path.join("energy_uj");
        let watts = number(&direct).map(|v| v as f64 / 1e6);
        if watts.is_ok() || (direct.exists() && !energy.exists()) {
            group.sensors.push(Sensor::new(
                format!("{zone}/power_uw"),
                &title,
                Kind::Power,
                watts,
                "reading",
                "powercap/power_uw",
            ));
        } else if energy.exists() {
            let mut stamp = None;
            let (mut method, mut source) = ("counter", "powercap/energy_uj");
            let range = number(path.join("max_energy_range_uj")).ok();
            let reading = match number(energy) {
                Ok(v) if v >= 0 && range.is_none_or(|top| v < top) => {
                    let counter = Counter {
                        at: Instant::now(),
                        energy: v,
                        range,
                    };
                    let result = previous
                        .get(&path)
                        .ok_or("warming")
                        .and_then(|old| counter.watts(old));
                    next.insert(path.clone(), counter);
                    result
                }
                Err("denied")
                    if root == Path::new("/sys")
                        && pkg.is_some()
                        && rapl().captures(zone).is_some_and(|m| {
                            path == root.join("devices/virtual/powercap").join(&m[1]).join(zone)
                        }) =>
                {
                    method = "rapl_service";
                    source = "omarchy-hwinfo-rapl";
                    cached
                        .as_ref()
                        .and_then(|r| {
                            let z = r.zones.iter().find(|z| z.zone == zone && z.name == raw)?;
                            stamp = Some(r.sampled_ms);
                            Some(z.watts)
                        })
                        .ok_or("sampler_unavailable")
                }
                Err(reason) => Err(reason),
                _ => Err("unavailable"),
            };
            let mut row = Sensor::new(
                format!("{zone}/energy_uj"),
                &title,
                Kind::Power,
                reading,
                method,
                source,
            );
            row.sample_ms = stamp;
            group.sensors.push(row);
        }
        for f in entries(&path) {
            let file = name(&f);
            let Some(m) = re!(r"^(constraint_[0-9]{1,2})_power_limit_uw$").captures(file) else {
                continue;
            };
            let label = text(path.join(format!("{}_name", &m[1])));
            let label = if label.is_empty() { &m[1] } else { &label };
            let limit = number(&f).and_then(|v| {
                if v >= 0 {
                    Ok(v as f64 / 1e6)
                } else {
                    Err("unavailable")
                }
            });
            group.sensors.push(Sensor::new(
                format!("{zone}/{file}"),
                &format!("{domain} {label} limit"),
                Kind::Limit,
                limit,
                "limit",
                &format!("powercap/{file}"),
            ));
        }
    }
    *previous = next;
    groups
        .into_values()
        .filter(|g| !g.sensors.is_empty())
        .collect()
}

// Select one primary channel per device before CPU topology merges or display limits.
// Keep aliases for inspection, but never sum them or nested RAPL domains.
pub(super) fn add_totals(groups: &mut [Group]) {
    use std::collections::BTreeMap;
    #[derive(Clone, Copy)]
    struct Input<'a> {
        group: usize,
        row: usize,
        value: Reading,
        rank: (bool, bool, bool, &'a str),
    }
    let mut gpus = BTreeMap::new();
    let mut packages = BTreeMap::new();
    let mut platform = BTreeMap::new();
    for (i, g) in groups.iter().enumerate() {
        for (j, row) in g
            .sensors
            .iter()
            .enumerate()
            .filter(|(_, r)| r.kind == Kind::Power)
        {
            let (devices, key) = match g.kind {
                "gpu" if matches!(row.id.as_str(), "power1_input" | "power1_average") => {
                    (&mut gpus, g.id.split(":hwmon").next().unwrap_or_default())
                }
                "cpu_power" => {
                    let Some(zone) = g.id.strip_prefix("powercap:") else {
                        continue;
                    };
                    if !rapl().is_match(zone) || row.id.split('/').next() != Some(zone) {
                        continue;
                    }
                    if re!(r"^CPU package [0-9]+$").is_match(&g.label) {
                        (&mut packages, g.label.as_str())
                    } else if g.label == "Power domains · psys" {
                        (&mut platform, "psys")
                    } else {
                        continue;
                    }
                }
                _ => continue,
            };
            // Prefer a valid reading, then direct input, then MSR over MMIO.
            let value = row
                .value
                .filter(|v| *v >= 0.0)
                .ok_or(if row.status.is_empty() {
                    "unavailable"
                } else {
                    row.status
                });
            let rank = (
                value.is_err(),
                row.method != "reading",
                g.id.starts_with("powercap:intel-rapl-"),
                g.id.as_str(),
            );
            let candidate = Input {
                group: i,
                row: j,
                value,
                rank,
            };
            let best = devices.entry(key).or_insert(candidate);
            if rank < best.rank {
                *best = candidate;
            }
        }
    }
    let gpu: Reading = gpus.values().map(|v| v.value).sum();
    let gpu_row = gpus.values().next().map(|v| {
        (
            v.group,
            Sensor::new(
                "total/gpu",
                "Total GPU Power Draw",
                Kind::Power,
                gpu,
                "sum",
                &format!("GPU × {}", gpus.len()),
            ),
        )
    });
    let title = "Total System Power Draw";
    if let Some(input) = platform.get("psys").filter(|v| v.value.is_ok()) {
        let (i, j) = (input.group, input.row);
        let row = &mut groups[i].sensors[j];
        row.label = title.to_owned();
        row.source = format!("Platform (PSys) · {}", row.source);
    } else if let Some(first) = packages.values().next()
        && gpu_row.is_some()
    {
        let cpu: Reading = packages.values().map(|v| v.value).sum();
        let source = format!("CPU × {} + GPU × {}", packages.len(), gpus.len());
        let estimate = cpu.and_then(|c| gpu.map(|v| c + v));
        let i = first.group;
        groups[i].sensors.push(Sensor::new(
            "total/system",
            title,
            Kind::Power,
            estimate,
            "package_gpu",
            &source,
        ));
    }
    if let Some((i, row)) = gpu_row {
        groups[i].sensors.push(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wrap_reset_and_interval() {
        let mut a = Counter {
            at: Instant::now(),
            energy: 95_000_000,
            range: Some(100_000_000),
        };
        let mut b = Counter {
            at: a.at + std::time::Duration::from_secs(2),
            energy: 5_000_000,
            range: a.range,
        };
        assert_eq!(b.watts(&a), Ok(5.));
        a.energy = 34_000_000;
        assert!(b.watts(&a).is_err());
        b.energy = 94_800_000;
        assert_eq!(b.watts(&a), Ok(30.4));
        b.at = a.at;
        assert!(b.watts(&a).is_err());
    }
    #[test]
    fn snapshots_are_bounded_unique_and_fresh() {
        let entry = r#"{"zone":"intel-rapl:a","name":"package-1","watts":52}"#;
        let doc = |s: &str| format!(r#"{{"version":1,"sampled_ms":5000,"zones":[{s}]}}"#);
        let data = doc(entry);
        for (reading, expected) in [
            ("52", 52.0),
            ("52.4", 52.4),
            ("0.0", 0.0),
            ("10000.0", 10000.0),
        ] {
            let sample = data.replace("52", reading);
            let record = parse(sample.as_bytes(), 13000).expect("valid package watts");
            assert_eq!(record.zones[0].watts, expected);
        }
        for now in [4999, 13001] {
            assert!(parse(data.as_bytes(), now).is_none());
        }
        for bad in [
            doc(&format!("{entry},{entry}")),
            format!("[1,5000,[{entry}]]"),
            doc(r#"["intel-rapl:a","package-1",52]"#),
            data.replace("52", "10000.1"),
            data.replace("52", "-0.1"),
            data.replace("52", "52.44"),
            data.replace("52", r#""52.4""#),
            data.replace("52", "true"),
            data.replace("package-1", "dram"),
            data.replace("52", r#"5,"watts":5"#),
            format!("{data}{}", " ".repeat(16384)),
        ] {
            assert!(parse(bad.as_bytes(), 6000).is_none());
        }
    }
}
