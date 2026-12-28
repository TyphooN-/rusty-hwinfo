//! CPUFreq policies describe logical CPUs; combine siblings only with complete identities.
use super::*;
use std::collections::{BTreeSet, HashMap};
pub(super) type Core = (u32, u32, u32); // socket, die, core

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
                if frequencies.iter().any(|r| r.id.starts_with("cpuinfo:")) {
                    "/proc/cpuinfo"
                } else {
                    "CPUFreq"
                },
            );
            g.sensors = frequencies;
            groups.push(g);
        }
    }
}
