//! Live, unprivileged activity counters. Retain exactly one prior snapshot so
//! a vanished input cannot produce a rate spanning its absence.
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Instant;

type Ticks = [u64; 8];
type Threads = BTreeMap<u32, (cpu::Core, Ticks)>;

#[derive(Default)]
pub(super) struct State {
    total: Option<Ticks>,
    threads: Threads,
    io: HashMap<String, Io>,
}

// Resolve class links separately under sysfs. Do not follow a fixture's proc
// directory or an attribute link into another tree.
fn read(path: &Path, limit: u64) -> String {
    if path.canonicalize().ok().as_deref() != Some(path) {
        return String::new();
    }
    bytes(path, limit)
        .map(|b| String::from_utf8_lossy(&b).trim().to_owned())
        .unwrap_or_default()
}

fn attr(path: &Path, key: &str) -> String {
    read(&path.join(key), 4096)
}

fn unsigned(raw: &str) -> Option<u64> {
    if raw.len() > 20 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

fn memory(proc: &Path) -> Group {
    let data = read(&proc.join("meminfo"), 65536);
    let kib = |key: &str| {
        let mut matches = data.lines().filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name == key).then_some(value)
        });
        let mut fields = matches.next()?.split_whitespace();
        let value = unsigned(fields.next()?)?;
        (fields.next()? == "kB" && fields.next().is_none() && matches.next().is_none())
            .then_some(value)
    };
    let mut group = Group::new("memory:usage", "memory", "System memory", "/proc/meminfo");
    for (prefix, total_key, free_key, free_label) in [
        ("Memory", "MemTotal", "MemAvailable", "available"),
        ("Swap", "SwapTotal", "SwapFree", "free"),
    ] {
        let (Some(total), Some(free)) = (kib(total_key), kib(free_key)) else {
            continue;
        };
        if !(1..=1_024_000_000_000).contains(&total) || free > total {
            continue;
        }
        // meminfo's kB are KiB. MemFree alone is not MemAvailable.
        let source = format!("/proc/meminfo · {total_key} / {free_key}");
        for (key, kind, value) in [
            (
                "load",
                Kind::Percent,
                100. * (total - free) as f64 / total as f64,
            ),
            ("used", Kind::Mib, (total - free) as f64 / 1024.),
            (free_label, Kind::Mib, free as f64 / 1024.),
        ] {
            group.sensors.push(Sensor::new(
                format!("{}:{key}", prefix.to_lowercase()),
                &format!("{prefix} {key}"),
                kind,
                Ok(value),
                "reading",
                &source,
            ));
        }
    }
    group
}

fn ticks(line: &str) -> Option<Ticks> {
    // guest and guest_nice are already in user and nice.
    let mut fields = line.split_whitespace().skip(1);
    let mut ticks = [0; 8];
    for value in &mut ticks {
        *value = unsigned(fields.next()?).filter(|v| *v < 1 << 63)?;
    }
    Some(ticks)
}

fn id(raw: &str) -> Option<u32> {
    (raw.len() <= 6).then_some(unsigned(raw)? as u32)
}

fn threads(root: &Path, data: &str) -> Option<Threads> {
    let base = root.join("devices/system/cpu");
    let mut threads = Threads::new();
    for line in data.lines().filter(|l| l.starts_with("cpu")) {
        let key = line.split_whitespace().next()?;
        if key == "cpu" {
            continue;
        }
        let n = id(&key[3..])?;
        if threads.len() >= 4096 || threads.contains_key(&n) {
            return None;
        }
        // An unidentified thread could be a sibling of any core.
        let dir = base.join(format!("cpu{n}/topology"));
        let core = (
            id(&attr(&dir, "physical_package_id"))?,
            id(&attr(&dir, "die_id"))?,
            id(&attr(&dir, "core_id"))?,
        );
        threads.insert(n, (core, ticks(line)?));
    }
    let online = attr(&base, "online");
    if !online.is_empty() {
        let mut ids = BTreeSet::new();
        for part in online.split_whitespace().flat_map(|s| s.split(',')) {
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            let (a, b) = (id(a)?, id(b)?);
            if a > b || ids.len() + (b - a + 1) as usize > 4096 {
                return None;
            }
            ids.extend(a..=b);
        }
        if !ids.iter().eq(threads.keys()) {
            return None;
        }
    }
    Some(threads)
}

#[derive(Clone, Copy, Default)]
struct Delta {
    total: u128,
    busy: u128,
    wait: u128,
    steal: u128,
}

impl Delta {
    fn between(before: Ticks, after: Ticks) -> Option<Self> {
        let mut change = [0u128; 8];
        for i in 0..8 {
            // iowait can decrease; never turn a regression or wrap into a
            // zero or a spike just because other columns advanced.
            change[i] = u128::from(after[i].checked_sub(before[i])?);
        }
        let total = change.iter().sum();
        (total > 0).then_some(Self {
            total,
            busy: total - change[3] - change[4],
            wait: change[4],
            steal: change[7],
        })
    }

    fn add_to(self, prior: &mut Option<Self>) {
        if let Some(sum) = prior {
            sum.total += self.total;
            sum.busy += self.busy;
        }
    }
}

fn package(socket: u32) -> Group {
    Group::new(
        format!("cpu:package:{socket}"),
        "cpu",
        &format!("CPU package {socket}"),
        "/proc/stat",
    )
}

fn percent(key: &str, label: &str, delta: Option<Delta>, field: fn(Delta) -> u128) -> Sensor {
    let value = delta.map(|d| 100. * field(d) as f64 / d.total as f64);
    Sensor::new(
        key,
        label,
        Kind::Percent,
        value.ok_or("warming"),
        "counter",
        "/proc/stat",
    )
}

impl State {
    fn cpu(&mut self, root: &Path, proc: &Path, previous: &State, extra: &mut Vec<Group>) -> bool {
        let data = read(&proc.join("stat"), 1 << 20);
        let mut aggregate = data
            .lines()
            .filter(|l| l.split_whitespace().next() == Some("cpu"));
        let Some(next) = aggregate.next().and_then(ticks) else {
            return false;
        };
        if aggregate.next().is_some() {
            return false;
        }
        self.total = Some(next);
        self.threads = threads(root, &data).unwrap_or_default();
        let old = &previous.threads;
        let same = self.threads.len() == old.len()
            && self
                .threads
                .iter()
                .all(|(n, (core, _))| old.get(n).is_some_and(|o| o.0 == *core));
        let mut packages = BTreeMap::new();
        let mut cores = BTreeMap::new();
        let mut dies = BTreeMap::<_, BTreeSet<_>>::new();
        for (n, &(core, counters)) in &self.threads {
            let (socket, die, _) = core;
            dies.entry(socket).or_default().insert(die);
            let delta = if same {
                Delta::between(old[n].1, counters)
            } else {
                None
            };
            for prior in [
                packages.entry(socket).or_insert(Some(Delta::default())),
                cores.entry(core).or_insert(Some(Delta::default())),
            ] {
                if let Some(d) = delta {
                    d.add_to(prior);
                } else {
                    *prior = None;
                }
            }
        }
        let mut summary = if packages.len() == 1 {
            package(*packages.keys().next().unwrap())
        } else {
            Group::new("cpu:usage", "cpu", "CPU utilization", "/proc/stat")
        };
        let total = previous.total.and_then(|old| Delta::between(old, next));
        summary.sensors = vec![
            percent("usage:cpu", "Total CPU usage", total, |d| d.busy),
            percent("usage:iowait", "CPU I/O wait", total, |d| d.wait),
            percent("usage:steal", "CPU steal time", total, |d| d.steal),
        ];
        extra.insert(0, summary);
        let clipped = packages.len() > 16 || cores.len() > 128;
        if packages.len() > 1 {
            for (socket, delta) in packages.into_iter().take(16) {
                let mut group = package(socket);
                group
                    .sensors
                    .push(percent("usage:package", "Package CPU usage", delta, |d| {
                        d.busy
                    }));
                extra.push(group);
            }
        }
        for ((socket, die, core), delta) in cores.into_iter().take(128) {
            let label = if dies[&socket].len() == 1 {
                format!("Core {core} usage")
            } else {
                format!("Die {die} core {core} usage")
            };
            let key = format!("usage:core:{socket}:{die}:{core}");
            let mut group = package(socket);
            group.sensors.push(percent(&key, &label, delta, |d| d.busy));
            extra.push(group);
        }
        clipped
    }
}

struct Io {
    path: PathBuf,
    device: PathBuf,
    sequence: String,
    at: Instant,
    counts: [u64; 3],
}

fn disk(path: &Path) -> Option<(Group, [u64; 3])> {
    if !re!(r"^(?:[sh]d[a-z]+|nvme[0-9]+n[0-9]+|mmcblk[0-9]+|pmem[0-9]+)$").is_match(name(path))
        || path.join("partition").exists()
        || attr(path, "queue/iostats") == "0"
    {
        return None;
    }
    let dev = attr(path, "dev");
    let parts = re!(r"^([1-9][0-9]{0,3}):([0-9]{1,7})$").captures(&dev)?;
    if unsigned(&parts[1])? > 4095 || unsigned(&parts[2])? > 1048575 {
        return None;
    }
    let stat = attr(path, "stat");
    let fields = stat.split_whitespace().collect::<Vec<_>>();
    if !matches!(fields.len(), 11 | 15 | 17) {
        return None;
    }
    let counts = [
        unsigned(fields[2])?,
        unsigned(fields[6])?,
        unsigned(fields[9])?,
    ];
    let group = Group::new(
        format!("storage:usage:{dev}"),
        "storage",
        &format!("Drive {dev}"),
        "Block I/O",
    );
    Some((group, counts))
}

fn network(path: &Path) -> Option<(Group, [u64; 3])> {
    let index = unsigned(&attr(path, "ifindex"))?;
    if !(1..=2147483647).contains(&index) || attr(path, "type") != "1" {
        return None;
    }
    let counts = [
        unsigned(&attr(path, "statistics/rx_bytes"))?,
        unsigned(&attr(path, "statistics/tx_bytes"))?,
        0,
    ];
    let group = Group::new(
        format!("network:usage:{index}"),
        "other",
        &format!("Network adapter {index}"),
        "Network I/O",
    );
    Some((group, counts))
}

// The block ABI always counts 512-byte sectors, even on 4K drives.
const DISK: [(&str, &str, f64, &str); 3] = [
    ("read", "Read rate", 2048., "block/stat · sectors read"),
    ("write", "Write rate", 2048., "block/stat · sectors written"),
    (
        "busy",
        "Drive utilization",
        10.,
        "block/stat · I/O milliseconds",
    ),
];
const NET: [(&str, &str, f64, &str); 2] = [
    ("rx", "Receive rate", 1048576., "net/statistics/rx_bytes"),
    ("tx", "Transmit rate", 1048576., "net/statistics/tx_bytes"),
];

impl State {
    fn io(&mut self, root: &Path, previous: &State, extra: &mut Vec<Group>) -> bool {
        let mut clipped = false;
        let now = Instant::now();
        let virtual_dir = root.join("devices/virtual");
        let mut block = root.join("class/block");
        if !block.is_dir() {
            block = root.join("block");
        }
        for (base, storage) in [(block, true), (root.join("class/net"), false)] {
            let Some(dir) = resolve(&base, root) else {
                continue;
            };
            let mut count = 0;
            for entry in entries(dir) {
                let Some(path) = resolve(&entry, root) else {
                    continue;
                };
                let Some(device) = resolve(&path.join("device"), root) else {
                    continue;
                };
                if !device.is_dir()
                    || path.starts_with(&virtual_dir)
                    || device.starts_with(&virtual_dir)
                    || device.strip_prefix(root).is_ok_and(|p| {
                        p.iter()
                            .any(|x| re!(r"^virtio[0-9]+$").is_match(&x.to_string_lossy()))
                    })
                {
                    continue;
                }
                let Some((mut group, counts)) =
                    (if storage { disk(&path) } else { network(&path) })
                else {
                    continue;
                };
                if self.io.contains_key(&group.id) {
                    continue;
                }
                if count == 8 {
                    clipped = true;
                    break;
                }
                count += 1;
                // Only numeric public IDs leave the collector. Paths and diskseq
                // are private continuity checks, never labels or sources.
                let sequence = if storage {
                    attr(&path, "diskseq")
                } else {
                    String::new()
                };
                let prior = previous
                    .io
                    .get(&group.id)
                    .filter(|old| {
                        old.path == path
                            && old.device == device
                            && old.sequence == sequence
                            && old.counts.iter().zip(counts).all(|(&a, b)| b >= a)
                    })
                    .and_then(|old| {
                        let seconds = now.duration_since(old.at).as_secs_f64();
                        (0.2..=8.).contains(&seconds).then_some((old, seconds))
                    });
                let specs = if storage { &DISK[..] } else { &NET[..] };
                for (i, &(key, label, divisor, source)) in specs.iter().enumerate() {
                    let value = prior.map(|(old, seconds)| {
                        (counts[i] - old.counts[i]) as f64 / (seconds * divisor)
                    });
                    let (kind, limit) = if key == "busy" {
                        (Kind::Percent, 100.)
                    } else {
                        (Kind::MibPerSec, 1e9)
                    };
                    if value.is_none_or(|v| v <= limit) {
                        group.sensors.push(Sensor::new(
                            key,
                            label,
                            kind,
                            value.ok_or("warming"),
                            "counter",
                            source,
                        ));
                    }
                }
                self.io.insert(
                    group.id.clone(),
                    Io {
                        path,
                        device,
                        sequence,
                        at: now,
                        counts,
                    },
                );
                extra.push(group);
            }
        }
        clipped
    }
}

fn batteries(root: &Path, groups: &mut [Group], extra: &mut Vec<Group>) -> bool {
    let mut seen = HashSet::new();
    let mut count = 0;
    for entry in entries(root.join("class/power_supply")) {
        let Some(path) = resolve(&entry, root) else {
            continue;
        };
        let key = name(&entry);
        if !seen.insert(path.clone())
            || attr(&path, "type") != "Battery"
            || !matches!(attr(&path, "present").as_str(), "" | "1")
            || attr(&path, "scope") == "Device"
            || !re!(r"^[A-Za-z][A-Za-z0-9_-]{0,23}$").is_match(key)
        {
            continue;
        }
        let mut group = Group::new(
            format!("supply:{key}"),
            "supply",
            &format!("Battery · {key}"),
            "power_supply",
        );
        let mut capacity = false;
        if let Some(original) = groups.iter_mut().find(|g| g.id == group.id) {
            original.sensors.retain(|s| {
                s.id != "capacity" || s.value.is_some_and(|v| (0.0..=100.).contains(&v))
            });
            capacity = original.sensors.iter().any(|s| s.id == "capacity");
        }
        let mut wear = false;
        for prefix in ["energy", "charge"] {
            let get = |key: &str| unsigned(&attr(&path, &format!("{prefix}_{key}")));
            let Some(full) = get("full").filter(|v| *v > 0) else {
                continue;
            };
            if !capacity && let Some(now) = get("now").filter(|v| *v <= full) {
                let source = format!("power_supply/{prefix}_now / {prefix}_full");
                group.sensors.push(Sensor::new(
                    "capacity",
                    "Charge level",
                    Kind::Percent,
                    Ok(100. * now as f64 / full as f64),
                    "reading",
                    &source,
                ));
                capacity = true;
            }
            if !wear && let Some(design) = get("full_design").filter(|v| *v >= full) {
                let source = format!("power_supply/{prefix}_full / {prefix}_full_design");
                group.sensors.push(Sensor::new(
                    "wear",
                    "Battery wear",
                    Kind::Percent,
                    Ok(100. * (design - full) as f64 / design as f64),
                    "reading",
                    &source,
                ));
                wear = true;
            }
        }
        if !group.sensors.is_empty() {
            if count == 8 {
                return true;
            }
            count += 1;
            extra.push(group);
        }
    }
    false
}

impl State {
    pub(super) fn collect(&mut self, root: &Path, groups: &mut Vec<Group>) -> bool {
        let Some(system) = root.parent() else {
            return false;
        };
        let proc = system.join("proc");
        let previous = std::mem::take(self);
        let mut extra = vec![memory(&proc)];
        let mut clipped = self.io(root, &previous, &mut extra);
        clipped |= batteries(root, groups, &mut extra);
        clipped |= self.cpu(root, &proc, &previous, &mut extra);
        // Reserve existing sensors and groups before the global sort.
        groups
            .retain(|g| !g.sensors.is_empty() && !(g.id == "cpu:identity" && self.total.is_some()));
        let mut room = MAX_SENSORS.saturating_sub(groups.iter().map(|g| g.sensors.len()).sum());
        for mut group in extra {
            if group.sensors.is_empty() {
                continue;
            }
            let target = groups.iter().position(|g| g.id == group.id);
            if room == 0 || (target.is_none() && groups.len() >= MAX_GROUPS) {
                clipped = true;
                continue;
            }
            clipped |= group.sensors.len() > room;
            group.sensors.truncate(room);
            room -= group.sensors.len();
            if let Some(i) = target {
                groups[i].sensors.extend(group.sensors);
            } else {
                groups.push(group);
            }
        }
        clipped
    }
}
