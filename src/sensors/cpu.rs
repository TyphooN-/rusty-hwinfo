//! CPUFreq policies describe logical CPUs; combine siblings only with complete identities.
use super::*;
pub(super) mod inventory;
use std::collections::{BTreeSet, HashMap};
pub(super) type Core = (u32, u32, u32); // socket, die, core

// Keep the original brand for clock calibration. Use only one processor
// record here so a missing field cannot come from another CPU.
pub(super) fn identity(system: &Path, brand: String) -> String {
    let mut data = Vec::new();
    let Ok(file) = File::open(system.join("proc/cpuinfo")) else {
        return brand;
    };
    if file.take(65_536).read_to_end(&mut data).is_err() {
        return brand;
    }
    let info = String::from_utf8_lossy(&data);
    let mut fields = HashMap::new();
    for line in info.lines().take(128) {
        let Some((key, value)) = line.split_once(':') else {
            if line.trim().is_empty() && !fields.is_empty() {
                break;
            }
            continue;
        };
        if fields.contains_key("vendor_id") && key.trim() == "processor" {
            break;
        }
        fields.entry(key.trim()).or_insert(value.trim());
    }
    let vendor = fields.get("vendor_id").copied().unwrap_or_default();
    let fallback = match vendor {
        "GenuineIntel" => "Intel CPU",
        "AuthenticAMD" => "AMD CPU",
        _ => return brand,
    };
    let number = |key: &str, max: u16| {
        let raw = fields.get(key)?;
        if raw.len() > 3 || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        raw.parse::<u16>().ok().filter(|&v| v <= max)
    };
    let first = clean(fields.get("model name").copied().unwrap_or_default());
    let (Some(family), Some(model)) = (number("cpu family", 270), number("model", 255)) else {
        return first;
    };
    let mut suffix = format!(" · {vendor} family {family} model {model}");
    if let Some(step) = number("stepping", 15) {
        suffix.push_str(&format!(" stepping {step}"));
    }
    // Reserve the longest physical package prefix within the 120-char limit.
    let brand = if first.is_empty() { fallback } else { &first };
    let short: String = brand.chars().take(99 - suffix.chars().count()).collect();
    format!("{}{suffix}", short.trim_end())
}

fn cpus(s: &str) -> Option<BTreeSet<u32>> {
    let mut ids = BTreeSet::new();
    for part in s.split_ascii_whitespace().flat_map(|p| p.split(',')) {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        let a = a.parse::<u32>().ok()?;
        let b = b.parse::<u32>().ok()?;
        if a > b || b > 999999 || b - a >= 4096 || ids.len() + (b - a + 1) as usize > 4096 {
            return None;
        }
        ids.extend(a..=b);
    }
    (!ids.is_empty()).then_some(ids)
}
fn freq(policy: &Path, field: &str) -> Reading {
    number(policy.join(field)).and_then(|n| {
        if (1..=1_000_000_000).contains(&n) {
            Ok(n as f64 / 1000.)
        } else {
            Err("unavailable")
        }
    })
}
fn quality(s: &Sensor) -> (bool, bool, bool) {
    (s.value.is_some(), s.method == "reading", !s.shared_policy)
}
// VMs without CPUFreq may expose reported MHz for logical CPUs, not physical cores.
fn reported(root: &Path) -> Vec<Sensor> {
    let Some(system) = root.parent() else {
        return vec![];
    };
    let Ok(data) = bytes(&system.join("proc/cpuinfo"), 4 << 20) else {
        return vec![];
    };
    let mut seen = BTreeSet::new();
    let mut cpu = None;
    let mut rows = vec![];
    for line in String::from_utf8_lossy(&data).lines() {
        let (key, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.trim();
        if key.trim() == "processor" || line.trim().is_empty() {
            cpu = re!(r"^[0-9]{1,6}$").is_match(value).then_some(value);
        } else if key.trim() == "cpu MHz"
            && let Some(id) = cpu
            && re!(r"^[0-9]{1,6}(?:\.[0-9]{1,9})?$").is_match(value)
            && let Ok(mhz) = value.parse::<f64>()
            && mhz > 0.
            && mhz <= 100000.
            && seen.insert(id)
        {
            rows.push(Sensor::new(
                format!("cpuinfo:{id}"),
                &format!("CPU {id} reported frequency"),
                Kind::CpuClock,
                Ok(mhz),
                "reading",
                "/proc/cpuinfo · cpu MHz",
            ));
        }
    }
    rows
}

fn clocks(
    root: &Path,
    topology: &HashMap<u32, Core>,
    one_die: bool,
    thermal: &HashMap<u32, Option<String>>,
) -> Vec<Sensor> {
    let mut rows = HashMap::new();
    let mut policies = entries(root.join("devices/system/cpu/cpufreq"));
    policies.retain(|p| re!(r"^policy[0-9]{1,6}$").is_match(name(p)));
    if policies.is_empty() {
        return reported(root);
    }
    policies.sort_by_cached_key(|p| natural(name(p)));
    for p in policies {
        let id = name(&p);
        if resolve(&p, root).as_ref() != Some(&p) {
            continue;
        }
        let Some(affected) = cpus(&text(p.join("affected_cpus"))) else {
            continue;
        };
        let hw = freq(&p, "cpuinfo_cur_freq");
        let (field, method, reading) = if hw.is_ok() {
            ("cpuinfo_cur_freq", "reading", hw)
        } else {
            let value = freq(&p, "scaling_cur_freq");
            (
                "scaling_cur_freq",
                "scaling_clock",
                if value.is_err() && hw == Err("denied") {
                    hw
                } else {
                    value
                },
            )
        };
        let source = format!("cpufreq/{id}/{field}");
        let Some(cores) = affected
            .iter()
            .map(|n| topology.get(n).copied())
            .collect::<Option<BTreeSet<_>>>()
        else {
            let key = format!("cpufreq:{id}");
            rows.insert(
                key.clone(),
                Sensor::new(
                    key,
                    &format!("CPU frequency ({id})"),
                    Kind::CpuClock,
                    reading,
                    method,
                    &source,
                ),
            );
            continue;
        };
        let shared = cores.len() > 1;
        for (socket, die, core) in cores {
            let key = format!("cpufreq:{socket}:{die}:{core}");
            let label = if one_die {
                format!("Core {core} frequency")
            } else {
                format!("CPU {socket} die {die} core {core} frequency")
            };
            let mut row = Sensor::new(&key, &label, Kind::CpuClock, reading, method, &source);
            row.shared_policy = shared;
            row.core_temp_id = thermal.get(&core).cloned().flatten();
            if rows
                .get(&key)
                .is_none_or(|old| quality(old) < quality(&row))
            {
                rows.insert(key, row);
            }
        }
    }
    rows.into_values().collect()
}

// coretemp uses logical die numbers on some kernels. Only pair a full,
// one-to-one mapping with agreeing socket, die and Package id values.
fn socket_temperatures(groups: &[Group], domains: &BTreeSet<(u32, u32)>) -> HashMap<u32, usize> {
    let mut devices = HashMap::new();
    for (i, g) in groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.id.starts_with("hwmon:coretemp:"))
    {
        let ids: Vec<_> = g
            .sensors
            .iter()
            .filter(|r| r.kind == Kind::Temperature)
            .filter_map(|r| {
                re!(r"^Package id ([0-9]{1,6})$").captures(&r.label)?[1]
                    .parse::<u32>()
                    .ok()
            })
            .collect();
        let [socket] = ids.as_slice() else {
            return HashMap::new();
        };
        if !domains.contains(&(*socket, *socket)) || devices.insert(*socket, i).is_some() {
            return HashMap::new();
        }
    }
    if devices.len() != domains.len() {
        devices.clear();
    }
    devices
}

fn split_sockets(
    c: &Collector,
    groups: &mut Vec<Group>,
    topology: &HashMap<u32, Core>,
    frequencies: &mut Vec<Sensor>,
) {
    let domains = topology
        .values()
        .map(|&(s, d, _)| (s, d))
        .collect::<BTreeSet<_>>();
    let sockets = domains.iter().map(|&(s, _)| s).collect::<BTreeSet<_>>();
    if sockets.len() < 2 || sockets.len() != domains.len() {
        return;
    }
    let devices = socket_temperatures(groups, &domains);
    let mut pending = std::mem::take(frequencies)
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect::<HashMap<_, _>>();
    for (socket, die) in domains {
        let title = format!("CPU package {socket}");
        let mut matching = groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.kind == "cpu_power" && g.label == title)
            .map(|(i, _)| i);
        let first = matching.next();
        if matching.next().is_some() {
            continue;
        }
        let i = first.unwrap_or_else(|| {
            groups.push(Group::new("", "cpu", &title, ""));
            groups.len() - 1
        });
        let cores = topology
            .values()
            .filter(|&&(s, _, _)| s == socket)
            .map(|&(_, _, n)| n)
            .collect::<BTreeSet<_>>();
        let mut thermal = HashMap::new();
        if let Some(&index) = devices.get(&socket) {
            for r in &groups[index].sensors {
                if r.kind == Kind::Temperature
                    && let Some(m) = re!(r"^Core ([0-9]{1,6})$").captures(&r.label)
                {
                    let id = m[1].parse::<u32>().expect("bounded core id");
                    if !cores.contains(&id)
                        || thermal.insert(id, format!("coretemp/{}", r.id)).is_some()
                    {
                        thermal.clear();
                        break;
                    }
                }
            }
            if !thermal.is_empty() {
                let rows = std::mem::take(&mut groups[index].sensors);
                groups[i].sensors.extend(rows.into_iter().map(|mut r| {
                    r.id = format!("coretemp/{}", r.id);
                    r
                }));
            }
        }
        let pkg = &mut groups[i];
        pkg.id = format!("cpu:package:{socket}");
        pkg.kind = "cpu";
        if !c.cpu.is_empty() {
            pkg.label = clean(&format!("{title} · {}", c.cpu));
        }
        let mut details = vec![pkg.detail.as_str()];
        if !thermal.is_empty() {
            details.push("coretemp");
        }
        for core in cores {
            if let Some(mut row) = pending.remove(&format!("cpufreq:{socket}:{die}:{core}")) {
                if !details.contains(&"CPUFreq") {
                    details.push("CPUFreq");
                }
                row.label = format!("Core {core} frequency");
                row.core_temp_id = thermal.remove(&core);
                pkg.sensors.push(row);
            }
        }
        if let Some(row) = pending.remove(&format!("clock:ring:{socket}:{die}")) {
            pkg.sensors.push(row);
        }
        details.retain(|d| !d.is_empty());
        pkg.detail = clean(&details.join(" · "));
    }
    frequencies.extend(pending.into_values());
}

pub(super) fn combine(c: &Collector, groups: &mut Vec<Group>) {
    let base = c.root.join("devices/system/cpu");
    let present = cpus(&text(base.join("present"))).unwrap_or_default();
    let mut topology = HashMap::new();
    let mut sockets = BTreeSet::new();
    for n in &present {
        let path = base.join(format!("cpu{n}/topology"));
        let read = |k: &str| {
            number(path.join(k))
                .ok()
                .filter(|v| (0..=999999).contains(v))
                .map(|v| v as u32)
        };
        let socket = read("physical_package_id");
        sockets.insert(socket);
        if let (Some(s), Some(d), Some(i)) = (socket, read("die_id"), read("core_id")) {
            topology.insert(*n, (s, d, i));
        }
    }
    let one_die = topology.len() == present.len()
        && topology
            .values()
            .map(|&(s, d, _)| (s, d))
            .collect::<BTreeSet<_>>()
            .len()
            == 1;
    let packages: Vec<_> = groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.kind == "cpu_power" && g.label.starts_with("CPU package "))
        .map(|(i, _)| i)
        .collect();
    let mut thermal = HashMap::new();
    let mut combined = None;
    if let Some(&Some(socket)) = sockets.first()
        && sockets.len() == 1
        && packages.len() <= 1
    {
        let title = format!("CPU package {socket}");
        if packages.first().is_none_or(|&i| groups[i].label == title) {
            let mut pkg = packages
                .first()
                .map(|&i| groups.remove(i))
                .unwrap_or_else(|| Group::new("", "cpu", &title, ""));
            pkg.id = format!("cpu:package:{socket}");
            pkg.kind = "cpu";
            let mut details = vec![];
            if !c.cpu.is_empty() {
                details.push(title);
                pkg.label = c.cpu.clone();
            }
            if !pkg.detail.is_empty() {
                details.push(pkg.detail.clone());
            }
            let mut coretemp_devices = 0;
            for group in groups.iter_mut().filter(|g| g.kind == "cpu") {
                details.push(group.detail.clone());
                let mut coretemp = false;
                for mut row in group.sensors.drain(..) {
                    row.id = format!("{}/{}", group.id, row.id);
                    if row.kind == Kind::Temperature && row.source.starts_with("coretemp/") {
                        coretemp = true;
                        if let Some(id) = row
                            .label
                            .strip_prefix("Core ")
                            .and_then(|n| n.parse::<u32>().ok())
                        {
                            thermal
                                .entry(id)
                                .and_modify(|old| *old = None)
                                .or_insert_with(|| Some(row.id.clone()));
                        }
                    }
                    pkg.sensors.push(row);
                }
                coretemp_devices += usize::from(coretemp);
            }
            if !one_die || coretemp_devices != 1 {
                thermal.clear();
            }
            pkg.detail = clean(&details.join(" · "));
            combined = Some(groups.len());
            groups.push(pkg);
        }
    }
    let profile = combined.or_else(|| match packages.as_slice() {
        [i] if present.is_empty()
            && groups[*i].id.starts_with("powercap:intel-rapl:")
            && !groups[*i].label.contains("die") =>
        {
            Some(*i)
        }
        _ => None,
    });
    if let Some(i) = profile {
        let mut rails = vec![];
        for board in groups.iter_mut().filter(|g| g.kind == "board") {
            board.sensors.retain_mut(|r| {
                if r.method == "hwinfo_profile"
                    && matches!(
                        r.id.as_str(),
                        "in0_input" | "in5_input" | "in6_input" | "in10_input" | "in11_input"
                    )
                {
                    r.id = r.source.clone();
                    rails.push(r.clone());
                    false
                } else {
                    true
                }
            });
        }
        groups[i].sensors.extend(rails);
    }
    let mut frequencies = c.clocks.read(&c.root, &topology);
    frequencies.extend(clocks(&c.root, &topology, one_die, &thermal));
    if combined.is_none() && topology.len() == present.len() {
        split_sockets(c, groups, &topology, &mut frequencies);
    }
    if !frequencies.is_empty() {
        if let Some(i) = combined {
            groups[i].sensors.extend(frequencies);
        } else {
            let mut g = Group::new(
                "cpu:frequency",
                "cpu",
                if c.cpu.is_empty() {
                    "CPU frequencies"
                } else {
                    &c.cpu
                },
                if frequencies.iter().all(|r| r.id.starts_with("clock:")) {
                    "Package clocks"
                } else if frequencies.iter().any(|r| r.id.starts_with("cpuinfo:")) {
                    "/proc/cpuinfo"
                } else {
                    "CPUFreq"
                },
            );
            if sockets.len() > 1
                && !sockets.contains(&None)
                && frequencies.len() == 1
                && frequencies[0].id == "clock:base"
            {
                g.label = "CPU reference clock".into();
                g.detail = "TSC-derived".into();
            }
            g.sensors = frequencies;
            groups.push(g);
        }
    }
}
