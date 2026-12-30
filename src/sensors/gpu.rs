//! Discover PCI display functions independently of hwmon and of any graphical session.
use super::*;
use Kind::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};

fn slot(s: &str) -> bool {
    re!(r"^[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]$").is_match(s)
}

pub(super) fn display(class: &str) -> bool {
    re!(r"^0x03[0-9a-f]{4}$").is_match(&class.to_ascii_lowercase())
}

pub(super) fn sleeping(device: &Path) -> bool {
    matches!(
        text(device.join("power/runtime_status")).as_str(),
        "suspended" | "suspending"
    )
}

fn brand(vendor: &str) -> &'static str {
    match vendor {
        "0x10de" => "NVIDIA",
        "0x1002" => "AMD",
        "0x8086" => "Intel",
        "0x1a03" => "ASPEED",
        "0x102b" => "Matrox",
        "0x15ad" => "VMware",
        "0x1af4" => "Virtio",
        "0x1234" => "QEMU",
        _ => "PCI",
    }
}

// Query order is fixed in query.rs. An NVML index is not a persistent device ID.
fn nvidia_cards<const N: usize>(csv: &str) -> BTreeMap<String, [&str; N]> {
    let mut cards = BTreeMap::new();
    let mut seen = HashSet::new();
    for line in csv.lines() {
        let Ok(fields): Result<[&str; N], _> = line
            .split(',')
            .map(str::trim)
            .collect::<Vec<_>>()
            .try_into()
        else {
            continue;
        };
        let mut id = fields[0].to_ascii_lowercase();
        if id.len() == 16 && id.starts_with("0000") {
            id.drain(..4);
        }
        if !slot(&id) || !matches!(u8::from_str_radix(&id[8..10], 16), Ok(0..=31)) {
            continue;
        }
        if seen.insert(id.clone()) {
            cards.insert(id, fields);
        } else {
            cards.remove(&id);
        }
    }
    cards
}

fn vram(g: &mut Group, used: f64, total: f64, source: &str) {
    if total > 0. && (0.0..=total).contains(&used) {
        g.sensors.push(Sensor::new(
            "gpu/vram",
            "VRAM used",
            Percent,
            Ok(100. * used / total),
            "reading",
            source,
        ));
    }
}

fn nvidia_value(raw: &str, lo: f64, hi: f64) -> Option<f64> {
    if !re!(r"^-?[0-9]{1,12}(?:\.[0-9]{1,9})?$").is_match(raw) {
        return None;
    }
    raw.parse::<f64>().ok().filter(|v| (lo..=hi).contains(v))
}

// Keep optional fields out of the primary query: older drivers reject the
// entire query if any field is unknown. Never create devices from this reply.
fn extra_nvidia_draw(c: &mut Collector, groups: &mut [Group], missing: &[(String, usize, usize)]) {
    use std::time::{Duration, Instant};
    let Some(query) = c.nvidia_power_query else {
        return;
    };
    if missing.is_empty() || Instant::now() < c.next_power_probe {
        return;
    }
    let csv = query().unwrap_or_default();
    let cards = nvidia_cards::<3>(&csv);
    let mut found = false;
    for (id, i, j) in missing {
        let Some(fields) = cards.get(id) else {
            continue;
        };
        for (raw, source, method) in [
            (fields[1], "nvidia-smi/power.draw.instant", "reading"),
            (fields[2], "nvidia-smi/power.draw.average", "driver_avg"),
        ] {
            if let Some(watts) = nvidia_value(raw, 0., 10000.) {
                let row = &mut groups[*i].sensors[*j];
                row.value = Some(watts);
                row.source = source.into();
                row.method = method;
                row.status = "";
                found = true;
                break;
            }
        }
    }
    if !found {
        c.next_power_probe = Instant::now() + Duration::from_secs(60);
    }
}

fn nvidia(g: &mut Group, fields: &[&str; 12], known: &HashSet<String>) {
    let name = clean(fields[1]);
    if !name.is_empty() && name != "N/A" {
        g.label = if name.to_ascii_lowercase().contains("nvidia") {
            name
        } else {
            clean(&format!("NVIDIA {name}"))
        };
    }
    let value = |i: usize, lo, hi| nvidia_value(fields[i], lo, hi);
    let measurements = [
        (
            "power.draw",
            "GPU power",
            Power,
            0.,
            10000.,
            &["power1_input", "power1_average", "energy1_input"][..],
        ),
        (
            "power.limit",
            "GPU power limit",
            Limit,
            0.,
            10000.,
            &["power1_cap"],
        ),
        (
            "temperature.gpu",
            "GPU temperature",
            Temperature,
            -100.,
            200.,
            &["temp1_input"],
        ),
        ("utilization.gpu", "GPU utilization", Percent, 0., 100., &[]),
        (
            "utilization.memory",
            "Memory controller load",
            Percent,
            0.,
            100.,
            &[],
        ),
        (
            "clocks.current.graphics",
            "Graphics clock",
            Clock,
            1.,
            100000.,
            &["freq1_input"],
        ),
        (
            "clocks.current.memory",
            "Memory clock",
            Clock,
            1.,
            100000.,
            &["freq2_input"],
        ),
        ("fan.speed", "GPU fan speed", Percent, 0., 100., &[]),
    ];
    for (index, (key, label, kind, lo, hi, aliases)) in measurements.into_iter().enumerate() {
        if aliases.iter().any(|k| known.contains(*k)) {
            continue;
        }
        let v = value(index + 2, lo, hi);
        // Retain a missing draw so that totals cannot silently lose a contributor.
        if v.is_some() || kind == Power {
            g.sensors.push(Sensor::new(
                format!("nvidia/{key}"),
                label,
                kind,
                v.ok_or("unavailable"),
                if kind == Limit { "limit" } else { "reading" },
                &format!("nvidia-smi/{key}"),
            ));
        }
    }
    if let (Some(used), Some(total)) = (value(10, 0., 1e9), value(11, 1., 1e9))
        && used <= total
    {
        vram(g, used, total, "nvidia-smi/memory.used / memory.total");
        g.sensors.push(Sensor::new(
            "gpu/vram_used",
            "VRAM allocated",
            Mib,
            Ok(used),
            "reading",
            "nvidia-smi/memory.used",
        ));
    }
}

fn amd(g: &mut Group, device: &Path) {
    for (key, label) in [
        ("gpu_busy_percent", "GPU utilization"),
        ("mem_busy_percent", "Memory controller load"),
    ] {
        if let Ok(v @ 0..=100) = number(device.join(key)) {
            g.sensors.push(Sensor::new(
                key,
                label,
                Percent,
                Ok(v as f64),
                "reading",
                &format!("amdgpu/{key}"),
            ));
        }
    }
    for (pool, label) in [
        ("vram", "VRAM allocated"),
        ("vis_vram", "CPU-visible VRAM allocated"),
        ("gtt", "GTT allocated"),
    ] {
        let key = format!("mem_info_{pool}_used");
        let (Ok(used), Ok(total)) = (
            number(device.join(&key)),
            number(device.join(format!("mem_info_{pool}_total"))),
        ) else {
            continue;
        };
        if total <= 0 || !(0..=total).contains(&used) {
            continue;
        }
        if pool == "vram" {
            vram(
                g,
                used as f64,
                total as f64,
                "amdgpu/mem_info_vram_used / mem_info_vram_total",
            );
        }
        g.sensors.push(Sensor::new(
            format!("gpu/{pool}_used"),
            label,
            Mib,
            Ok(used as f64 / 1_048_576.),
            "reading",
            &format!("amdgpu/{key}"),
        ));
    }
    // The asterisk selects a driver power state, not a measured oscillator frequency.
    for (suffix, label) in [
        ("socclk", "SoC"),
        ("fclk", "Fabric"),
        ("dcefclk", "Display"),
        ("vclk", "Video"),
        ("dclk", "Decoder"),
        ("vclk1", "Video 1"),
        ("dclk1", "Decoder 1"),
    ] {
        let key = format!("pp_dpm_{suffix}");
        let levels = text(device.join(&key));
        let mut marked = levels.lines().filter(|line| line.contains('*'));
        if let (Some(line), None) = (marked.next(), marked.next())
            && let Some(c) =
                re!(r"(?i-u)^\s*(?:[0-9]+|S):\s*([0-9]{1,5})\s*MHz\s*\*\s*$").captures(line)
            && let Ok(mhz) = c[1].parse::<u32>()
        {
            g.sensors.push(Sensor::new(
                key.clone(),
                &format!("{label} clock (DPM)"),
                Clock,
                Ok(f64::from(mhz)),
                "reading",
                &format!("amdgpu/{key}"),
            ));
        }
    }
}

// Use measured MHz, never the requested cur_freq / rps_cur_freq_mhz.
fn intel(g: &mut Group, device: &Path, card: Option<&PathBuf>) {
    let mut clocks = vec![];
    for tile in entries(device)
        .iter()
        .filter(|p| re!(r"^tile[0-9]+$").is_match(name(p)))
    {
        for gt in entries(tile)
            .iter()
            .filter(|p| re!(r"^gt[0-9]+$").is_match(name(p)))
        {
            let key = format!("{}/{}", name(tile), name(gt));
            let file = format!("{key}/freq0/act_freq");
            clocks.push((key, device.join(&file), file));
        }
    }
    if let Some(card) = card {
        for gt in entries(card.join("gt"))
            .iter()
            .filter(|p| re!(r"^gt[0-9]+$").is_match(name(p)))
        {
            let file = format!("gt/{}/rps_act_freq_mhz", name(gt));
            clocks.push((name(gt).to_owned(), card.join(&file), file));
        }
    }
    let mut found = false;
    for (key, path, source) in &clocks {
        if let Ok(mhz @ 1..=100000) = number(path) {
            let label = if clocks.len() > 1 {
                format!("Graphics clock ({key})")
            } else {
                "Graphics clock".into()
            };
            g.sensors.push(Sensor::new(
                format!("drm/{key}"),
                &label,
                Clock,
                Ok(mhz as f64),
                "reading",
                &format!("drm/{source}"),
            ));
            found = true;
        }
    }
    if !found
        && let Some(card) = card
        && let Ok(mhz @ 1..=100000) = number(card.join("gt_act_freq_mhz"))
    {
        g.sensors.push(Sensor::new(
            "drm/gt",
            "Graphics clock",
            Clock,
            Ok(mhz as f64),
            "reading",
            "drm/gt_act_freq_mhz",
        ));
    }
}

// Non-PCI ARM SoCs often expose devfreq instead of a DRM or hwmon clock.
fn platform(root: &Path, groups: &mut Vec<Group>) {
    let mut seen = HashSet::new();
    for path in entries(root.join("class/devfreq")) {
        if resolve(&path, root).is_none() {
            continue;
        }
        let Some(dev) = resolve(&path.join("device"), root) else {
            continue;
        };
        if dev.ancestors().any(|p| slot(name(p))) || seen.contains(&dev) {
            continue;
        }
        let driver = resolve(&dev.join("driver"), root);
        let chip = driver.as_deref().map(name).unwrap_or(name(&dev));
        if ![chip,name(&dev),name(&path)].iter().any(|s|re!(r"(?:^|[._-])(?:gpu|mali|panfrost|panthor|adreno|v3d|lima|asahi|kgsl(?:_3d0)?)(?:[0-9]*$)").is_match(&s.to_ascii_lowercase())){continue;}
        seen.insert(dev.clone());
        let suffix = format!(":{}", dev.strip_prefix(root).unwrap_or(&dev).display());
        let key = format!("gpu:platform{suffix}");
        let index = groups
            .iter()
            .position(|g| {
                g.id == key
                    || (g.kind == "gpu" && g.id.starts_with("hwmon:") && g.id.ends_with(&suffix))
            })
            .unwrap_or_else(|| {
                groups.push(Group::new(
                    key,
                    "gpu",
                    &format!("GPU · {chip}"),
                    name(&path),
                ));
                groups.len() - 1
            });
        let g = &mut groups[index];
        if g.sensors
            .iter()
            .any(|r| r.kind == Clock && r.value.is_some())
        {
            continue;
        }
        let clock = if sleeping(&dev) {
            Err("sleeping")
        } else {
            number(path.join("cur_freq")).and_then(|hz| {
                (1..=100_000_000_000)
                    .contains(&hz)
                    .then_some(hz as f64 / 1e6)
                    .ok_or("unavailable")
            })
        };
        g.sensors.push(Sensor::new(
            "devfreq/cur_freq",
            "Reported GPU clock",
            Clock,
            clock,
            "reading",
            &format!("devfreq/{}/cur_freq", name(&path)),
        ));
    }
}

#[derive(Default)]
struct Adapter {
    device: PathBuf,
    vendor: String,
    asleep: bool,
    card: Option<PathBuf>,
}

#[derive(Default)]
pub(super) struct Product {
    pub name: String,
    pub vram_mib: Option<f64>,
}
pub(super) type Products = BTreeMap<String, Product>;

pub(super) fn collect(c: &mut Collector, groups: &mut Vec<Group>) -> Products {
    let mut products = Products::new();
    let root = &c.root;
    platform(root, groups);
    let mut devices = BTreeMap::<String, Adapter>::new();
    let mut blocked = BTreeSet::new();
    for card in entries(root.join("class/drm")) {
        if re!(r"^card[0-9]+$").is_match(name(&card))
            && resolve(&card, root).is_some()
            && let Some(device) = resolve(&card.join("device"), root)
            && slot(name(&device))
        {
            devices.insert(
                name(&device).to_owned(),
                Adapter {
                    device,
                    card: Some(card),
                    ..Default::default()
                },
            );
        }
    }
    for path in entries(root.join("bus/pci/devices")) {
        let id = name(&path);
        if !slot(id) {
            continue;
        }
        let Some(device) = resolve(&path, root) else {
            continue;
        };
        let class = text(device.join("class"));
        if display(&class) {
            devices.entry(id.into()).or_default().device = device;
        } else if !devices.contains_key(id) && !class.is_empty() {
            blocked.insert(id.to_owned());
        }
    }
    for d in devices.values_mut() {
        d.vendor = text(d.device.join("vendor")).to_ascii_lowercase();
        d.asleep = sleeping(&d.device);
    }
    // An all-device query can wake a suspended laptop GPU.
    let csv = c
        .nvidia_query
        .filter(|_| {
            root != Path::new("/sys")
                || devices.values().any(|d| d.vendor == "0x10de")
                || Path::new("/dev/nvidiactl").exists()
                || Path::new("/proc/driver/nvidia/gpus").exists()
        })
        .filter(|_| !devices.values().any(|d| d.asleep && d.vendor == "0x10de"))
        .and_then(|query| query())
        .unwrap_or_default();
    let smi = nvidia_cards::<12>(&csv);
    let mut missing = Vec::new();
    for id in smi.keys().filter(|k| !blocked.contains(*k)) {
        let d = devices.entry(id.clone()).or_default();
        if d.vendor.is_empty() {
            d.vendor = "0x10de".into();
        }
    }
    for (id, d) in devices {
        let key = format!("gpu:{id}");
        let known: HashSet<_> = groups
            .iter()
            .filter(|g| g.id.split(":hwmon").next() == Some(key.as_str()))
            .flat_map(|g| &g.sensors)
            .filter(|r| r.value.is_some_and(|v| r.kind != Power || v >= 0.))
            .map(|r| r.id.clone())
            .collect();
        let card = smi.get(&id).filter(|_| d.vendor == "0x10de");
        let mut model = format!("{} GPU", brand(&d.vendor));
        if !d.device.as_os_str().is_empty() {
            let code = text(d.device.join("device")).to_ascii_lowercase();
            if c.hardware.is_none() && d.vendor == "0x1002" {
                let rev = text(d.device.join("revision")).to_ascii_lowercase();
                if let Some(name) = c.amd.get(&format!("{code}:{rev}")) {
                    products.entry(id.clone()).or_default().name = name.clone();
                }
            }
            match (d.vendor.as_str(), code.as_str()) {
                ("0x102b", "0x0530") => model = "Matrox G200EV".into(),
                ("0x102b", "0x0532") => model = "Matrox G200eW".into(),
                ("0x102b", "0x0533") => model = "Matrox G200EH".into(),
                ("0x102b", "0x0534") => model = "Matrox G200eR2".into(),
                ("0x102b", "0x0536") => model = "Matrox G200eW3".into(),
                ("0x102b", "0x0538") => model = "Matrox G200eH3".into(),
                (_, code) if re!(r"^0x[0-9a-f]{4}$").is_match(code) => {
                    model.push_str(&format!(" {code}"))
                }
                _ => (),
            }
        }
        let index = groups.iter().position(|g| g.id == key).unwrap_or_else(|| {
            let driver = (!d.device.as_os_str().is_empty())
                .then(|| resolve(&d.device.join("driver"), root))
                .flatten();
            let tag = driver.as_deref().map(name).unwrap_or(if card.is_some() {
                "nvidia-smi"
            } else {
                "PCI"
            });
            groups.push(Group::new(key, "gpu", &model, &format!("{tag} · {id}")));
            groups.len() - 1
        });
        let g = &mut groups[index];
        if brand(&d.vendor) != "PCI" && g.detail.split(" · ").next() == Some(&g.label) {
            g.label = model;
        }
        if !d.asleep {
            match d.vendor.as_str() {
                "0x10de" => {
                    if let Some(fields) = card {
                        nvidia(g, fields, &known);
                        if c.hardware.is_none() {
                            let product = products.entry(id.clone()).or_default();
                            if !matches!(fields[1], "" | "N/A" | "[Not Supported]") {
                                product.name = g.label.clone();
                            }
                            product.vram_mib = nvidia_value(fields[11], 1., 1e9).filter(|total| {
                                nvidia_value(fields[10], 0., 1e9).is_none_or(|v| v <= *total)
                            });
                        }
                        if let Some(j) = g
                            .sensors
                            .iter()
                            .position(|r| r.id == "nvidia/power.draw" && r.value.is_none())
                        {
                            missing.push((id.clone(), index, j));
                        }
                    } else if !smi.is_empty()
                        && !["power1_input", "power1_average", "energy1_input"]
                            .iter()
                            .any(|k| known.contains(*k))
                    {
                        g.sensors.push(Sensor::new(
                            "nvidia/power.draw",
                            "GPU power",
                            Power,
                            Err("unavailable"),
                            "reading",
                            "nvidia-smi/power.draw",
                        ));
                    }
                }
                "0x1002" => amd(g, &d.device),
                "0x8086" if !known.contains("freq1_input") => intel(g, &d.device, d.card.as_ref()),
                _ => {}
            }
        }
        if g.sensors.is_empty() {
            let status = if d.asleep { "sleeping" } else { "unavailable" };
            g.sensors.push(Sensor::new(
                "gpu/telemetry",
                "GPU telemetry",
                Availability,
                Err(status),
                "reading",
                &format!("PCI {id}"),
            ));
        }
    }
    extra_nvidia_draw(c, groups, &missing);
    products
}
