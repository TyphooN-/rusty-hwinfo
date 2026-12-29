//! Static CPU data: one record per socket, not a new stream of sensors.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize)]
pub struct Package {
    pub socket: u32,
    pub name: String,
    pub vendor: String,
    pub family: Option<u32>,
    pub model: Option<u32>,
    pub stepping: Option<u32>,
    pub microcode: String,
    pub features: Vec<&'static str>,
    pub threads: usize,
    pub cores: Option<usize>,
    pub dies: Option<usize>,
    pub caches: Vec<Cache>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cache {
    pub level: u32,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "sizeKiB")]
    pub size_kib: u32,
    pub ways: Option<u32>,
    pub line_bytes: Option<u32>,
    pub shared_threads: usize,
    pub count: usize,
}

const FEATURES: &[(&str, &str)] = &[
    ("mmx", "MMX"),
    ("sse", "SSE"),
    ("sse2", "SSE2"),
    ("pni", "SSE3"),
    ("ssse3", "SSSE3"),
    ("sse4_1", "SSE4.1"),
    ("sse4_2", "SSE4.2"),
    ("sse4a", "SSE4A"),
    ("aes", "AES"),
    ("pclmulqdq", "PCLMULQDQ"),
    ("avx", "AVX"),
    ("avx2", "AVX2"),
    ("avx512f", "AVX-512F"),
    ("avx512bw", "AVX-512BW"),
    ("avx512vl", "AVX-512VL"),
    ("avx512_vnni", "AVX-512VNNI"),
    ("avx_vnni", "AVX-VNNI"),
    ("fma", "FMA"),
    ("fma4", "FMA4"),
    ("f16c", "F16C"),
    ("bmi1", "BMI1"),
    ("bmi2", "BMI2"),
    ("sha_ni", "SHA"),
    ("amx_tile", "AMX-TILE"),
    ("vmx", "VT-x"),
    ("svm", "AMD-V"),
    ("lm", "x86-64"),
];

fn decimal(raw: &str, max: u32) -> Option<u32> {
    if raw.len() > 6 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok().filter(|&n| n <= max)
}

fn records(info: &str) -> BTreeMap<u32, HashMap<&str, &str>> {
    let mut out = BTreeMap::new();
    let mut current = None;
    for line in info.lines() {
        if line.trim().is_empty() {
            current = None;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        if k == "processor" {
            if out.len() == 4096 {
                break;
            }
            current = decimal(v, 999999);
        }
        if let Some(id) = current {
            out.entry(id)
                .or_insert_with(HashMap::new)
                .entry(k)
                .or_insert(v);
        }
    }
    out
}

fn size_kib(size: &str) -> Option<u32> {
    let (n, unit) = size.split_at_checked(size.len().checked_sub(1)?)?;
    let factor = match unit {
        "K" => 1,
        "M" => 1024,
        "G" => 1 << 20,
        _ => return None,
    };
    if n.len() > 9 || !n.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    n.parse::<u32>()
        .ok()?
        .checked_mul(factor)
        .filter(|v| (1..=1 << 30).contains(v))
}

fn caches(base: &Path, online: &BTreeSet<u32>, members: &BTreeSet<u32>) -> Vec<Cache> {
    // An index is repeated under every sharing CPU. Count each instance once,
    // then group only identical geometries (including hybrid and multi-die CPUs).
    let mut instances = BTreeSet::new();
    let mut shapes = BTreeMap::new();
    for n in members {
        for entry in entries(base.join(format!("cpu{n}/cache")))
            .into_iter()
            .take(32)
        {
            if !re!(r"^index[0-9]{1,3}$").is_match(name(&entry)) || resolve(&entry, base).is_none()
            {
                continue;
            }
            let field = |k: &str| text(entry.join(k));
            let Some(level) = decimal(&field("level"), 8).filter(|&v| v > 0) else {
                continue;
            };
            let kind = field("type");
            if !matches!(kind.as_str(), "Data" | "Instruction" | "Unified") {
                continue;
            }
            let Some(mut sharing) = cpus(&field("shared_cpu_list")) else {
                continue;
            };
            sharing.retain(|c| online.contains(c));
            if !sharing.contains(n) || !sharing.is_subset(members) {
                continue;
            }
            let Some(size_kib) = size_kib(&field("size")) else {
                continue;
            };
            let shared_threads = sharing.len();
            if !instances.insert((level, kind.clone(), sharing)) {
                continue;
            }
            let dimension = |k| decimal(&field(k), 65536).filter(|&v| v > 0);
            let cache = Cache {
                level,
                kind,
                size_kib,
                ways: dimension("ways_of_associativity"),
                line_bytes: dimension("coherency_line_size"),
                shared_threads,
                count: 0,
            };
            *shapes.entry(cache).or_insert(0) += 1;
        }
    }
    shapes
        .into_iter()
        .take(32)
        .map(|(shape, count)| Cache { count, ..shape })
        .collect()
}

pub(crate) fn packages(system: &Path) -> Vec<Package> {
    let base = system.join("sys/devices/system/cpu");
    let data = bytes(&system.join("proc/cpuinfo"), 16 << 20).unwrap_or_default();
    let info = String::from_utf8_lossy(&data);
    let records = records(&info);
    let online = cpus(&text(base.join("online")))
        .or_else(|| cpus(&text(base.join("present"))))
        .unwrap_or_else(|| records.keys().copied().collect());
    let mut packages = BTreeMap::new();
    for &n in &online {
        let path = base.join(format!("cpu{n}/topology"));
        let id = |sys: &str, key: &str| {
            let raw = text(path.join(sys));
            if raw.is_empty() {
                decimal(records.get(&n)?.get(key)?, 999999)
            } else {
                decimal(&raw, 999999)
            }
        };
        let Some(socket) = id("physical_package_id", "physical id") else {
            continue;
        };
        let die = decimal(&text(path.join("die_id")), 999999);
        let core = id("core_id", "core id");
        packages
            .entry(socket)
            .or_insert_with(BTreeMap::new)
            .insert(n, (die, core));
    }
    let mut result = vec![];
    for (socket, topology) in packages.into_iter().take(64) {
        let fields = topology.keys().find_map(|n| records.get(n));
        let get = |k: &str| fields.and_then(|f| f.get(k)).copied().unwrap_or_default();
        let dies: BTreeSet<_> = topology.values().map(|&(die, _)| die).collect();
        let cores: BTreeSet<_> = topology.values().collect();
        let flags: BTreeSet<_> = get("flags").split_ascii_whitespace().collect();
        let microcode = get("microcode");
        result.push(Package {
            socket,
            name: clean(get("model name")),
            vendor: clean(get("vendor_id")).chars().take(32).collect(),
            family: decimal(get("cpu family"), 270),
            model: decimal(get("model"), 255),
            stepping: decimal(get("stepping"), 15),
            microcode: if re!(r"^0x[0-9a-fA-F]{1,16}$").is_match(microcode) {
                microcode.to_owned()
            } else {
                String::new()
            },
            features: FEATURES
                .iter()
                .filter_map(|&(flag, label)| flags.contains(flag).then_some(label))
                .collect(),
            threads: topology.len(),
            dies: (!dies.contains(&None)).then_some(dies.len()),
            cores: cores
                .iter()
                .all(|(_, id)| id.is_some())
                .then_some(cores.len()),
            caches: caches(&base, &online, &topology.keys().copied().collect()),
        });
    }
    result
}
