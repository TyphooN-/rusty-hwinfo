use super::*;
use std::os::unix::fs::symlink;
use tempfile::TempDir;

mod bmc;
mod clocks;
mod usage;
mod vendors;

struct Tree(TempDir);
impl Tree {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    fn dir(&self, p: &str) -> PathBuf {
        let dir = self.0.path().join("sys").join(p);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn put(&self, p: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = self.dir(p);
        for (k, v) in files {
            fs::write(dir.join(k), v).unwrap()
        }
        dir
    }
    fn link(&self, p: &str, target: &Path) {
        let dest = self.0.path().join("sys").join(p);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        symlink(target, dest).unwrap();
    }
    fn read(&self) -> Vec<Group> {
        Collector::at(self.0.path()).snapshot().groups
    }
}
fn find<'a>(g: &'a Group, label: &str) -> &'a Sensor {
    g.sensors
        .iter()
        .find(|r| r.label == label)
        .unwrap_or_else(|| panic!("missing {label} in {g:?}"))
}

#[test]
fn graphics_summary_is_first_and_folds_independently_of_cards() {
    use crate::model::{Model, Row, View};
    let t = Tree::new();
    for (i, power) in ["0", "12500000"].into_iter().enumerate() {
        let chip = t.put(
            &format!("devices/0000:0{i}:00.0/hwmon/hwmon{i}"),
            &[("name", "amdgpu"), ("power1_input", power)],
        );
        t.link(&format!("class/hwmon/hwmon{i}"), &chip);
    }
    let mut m = Model::default();
    let mut c = Collector::at(t.0.path());
    m.update(c.snapshot());
    m.view = View::Graphics;
    assert_eq!(m.snapshot.groups[0].kind, "gpu_summary");
    assert_eq!(m.view_counts(), (3, 3));
    let summary = &m.snapshot.groups[0];
    assert_eq!(summary.id, "graphics:power");
    assert_eq!(summary.label, "Graphics Summary");
    let total = find(summary, "Total GPU Power Draw");
    assert_eq!(total.value, Some(12.5));
    assert_eq!(total.source, "GPU × 2");
    for g in &m.snapshot.groups[1..] {
        assert_eq!(g.kind, "gpu");
        assert_eq!(g.sensors[0].id, "power1_input");
        m.collapsed.insert(g.id.clone());
    }
    t.put("class/hwmon/hwmon0", &[("power1_input", "2000000")]);
    m.update(c.snapshot());
    for view in [View::Graphics, View::Electrical, View::All] {
        m.view = view;
        let rows = m.rows();
        let [
            Row::Group(_, 1),
            Row::Sensor(g, s, _),
            Row::Group(_, 1),
            Row::Group(_, 1),
        ] = rows[..]
        else {
            panic!("expected summary, total and two folded cards");
        };
        assert_eq!(s.id, "total/gpu");
        let stats = m.stats(g, s).unwrap();
        assert_eq!((stats.min, stats.max, stats.avg), (12.5, 14.5, 13.5));
    }
    m.view = View::Temperature;
    assert!(m.rows().is_empty());
}

#[test]
fn pci_gpu_and_power_units() {
    let t = Tree::new();
    let dir = t.put(
        "devices/0000:03:00.0/hwmon/hwmon8",
        &[
            ("name", "amdgpu"),
            ("power1_input", "invalid"),
            ("power1_average", "28500000"),
            ("power1_cap", "250000000"),
            ("fan1_input", "0"),
            ("in0_input", "824"),
            ("freq1_input", "875000000"),
        ],
    );
    t.link("class/hwmon/hwmon8", &dir);
    t.link("class/hwmon/hwmon9", &dir);
    let groups = t.read();
    assert_eq!(groups.len(), 2);
    let g = &groups[1];
    assert_eq!(g.id, "gpu:0000:03:00.0");
    assert_eq!(find(&groups[0], "Total GPU Power Draw").value, Some(28.5));
    let p = find(g, "GPU power (PPT)");
    assert_eq!((p.value, p.method), (Some(28.5), "driver_avg"));
    assert_eq!(find(g, "GPU power (PPT) limit").value, Some(250.0));
    assert_eq!(find(g, "GPU core voltage (VDDGFX)").value, Some(0.824));
    assert_eq!(find(g, "GPU fan").value, Some(0.0));
    assert_eq!(find(g, "Graphics clock").value, Some(875.0));
    t.put(
        "devices/0000:03:00.0/power",
        &[("runtime_status", "suspended")],
    );
    assert!(
        t.read()
            .iter()
            .flat_map(|g| &g.sensors)
            .all(|r| r.value.is_none() && r.status == "sleeping")
    );
}

fn board(t: &Tree) {
    t.put(
        "class/dmi/id",
        &[
            ("board_vendor", "MSI"),
            ("board_name", "X99A GODLIKE GAMING (MS-7883)"),
            ("board_version", "1.0"),
        ],
    );
    t.link(
        "devices/board/driver",
        &t.dir("bus/platform/drivers/nct6775"),
    );
    let dir = t.put(
        "devices/board/hwmon/hwmon0",
        &[
            ("name", "nct6792"),
            ("in0_input", "1200"),
            ("in1_input", "976"),
            ("in4_input", "984"),
            ("in12_input", "688"),
            ("in13_input", "bad"),
            ("in5_input", "960"),
            ("in5_label", "VTT"),
        ],
    );
    t.link("class/hwmon/hwmon0", &dir);
}
#[test]
fn board_profile_is_gated_and_memory_is_not_gpu_memory() {
    let t = Tree::new();
    board(&t);
    t.put(
        "class/hwmon/hwmon1",
        &[
            ("name", "amdgpu"),
            ("in4_label", "DRAM VDD"),
            ("in4_input", "923"),
        ],
    );
    t.put(
        "class/hwmon/hwmon2",
        &[("name", "jc42"), ("temp1_input", "48000")],
    );
    let groups = t.read();
    assert_eq!(groups.len(), 3);
    let (mem, gpu, board) = (&groups[0], &groups[1], &groups[2]);
    assert_eq!(mem.kind, "memory");
    assert_eq!(find(mem, "DRAM CH_C/D").value, Some(1.376));
    assert_eq!(find(mem, "DRAM CH_A/B").value, None);
    assert_eq!(find(mem, "DIMM temperature").value, Some(48.0));
    assert_eq!(find(gpu, "DRAM VDD").value, Some(0.923));
    assert_eq!(find(board, "VTT").method, "reading");
    for (label, expected) in [("VCCIN", 2.4), ("+5V", 4.88), ("+12V", 11.808)] {
        assert_eq!(find(board, label).value, Some(expected));
    }
    t.put("class/dmi/id", &[("board_version", "2.0")]);
    assert_eq!(find(&t.read()[2], "in0").method, "raw");
}
#[test]
fn pmbus_pairs_only_unique_matching_pages() {
    let t = Tree::new();
    t.put(
        "class/hwmon/hwmon0",
        &[
            ("name", "pmbus"),
            ("in1_input", "12000"),
            ("in1_label", "vout2"),
            ("curr1_label", "iout1"),
            ("curr1_input", "5000"),
            ("curr2_label", "iout2"),
            ("curr2_input", "2000"),
        ],
    );
    assert_eq!(find(&t.read()[0], "Output rail 2 power").value, Some(24.0));
    t.put("class/hwmon/hwmon0", &[("curr1_label", "iout2")]);
    assert!(t.read()[0].sensors.iter().all(|s| s.kind != Kind::Power));
}
#[test]
fn battery_rate_and_negotiated_usb_are_not_the_same() {
    let t = Tree::new();
    t.put(
        "class/power_supply/BAT0",
        &[
            ("type", "Battery"),
            ("voltage_now", "12000000"),
            ("current_now", "-1500000"),
            ("status", "Discharging"),
        ],
    );
    t.put(
        "class/power_supply/ucsi-source-psy-1",
        &[
            ("type", "USB"),
            ("voltage_now", "9000000"),
            ("current_now", "3000000"),
            ("power_now", "27000000"),
        ],
    );
    let groups = t.read();
    assert_eq!(groups.len(), 2);
    assert_eq!(find(&groups[0], "Battery power (rate)").value, Some(18.0));
    assert_eq!(groups[1].sensors.len(), 2);
    assert!(groups[1].sensors.iter().all(|s| s.method == "contract"));
}

#[test]
fn power_totals_exclude_aliases_limits_subdomains_and_extra_rails() {
    let t = Tree::new();
    t.put("devices/system/cpu", &[("present", "0")]);
    t.put(
        "devices/system/cpu/cpu0/topology",
        &[("physical_package_id", "0")],
    );
    t.put(
        "class/powercap/intel-rapl:0",
        &[
            ("name", "package-0"),
            ("power_uw", "50400000"),
            ("constraint_0_power_limit_uw", "150000000"),
        ],
    );
    t.put(
        "class/powercap/intel-rapl:0:0",
        &[("name", "core"), ("power_uw", "39000000")],
    );
    t.put(
        "class/hwmon/hwmon0",
        &[("name", "pmbus"), ("power1_input", "90000000")],
    );
    for (index, slot, avg) in [
        (1, "03", "99000000"),
        (2, "07", "8750000"),
        (3, "03", "5000000"),
    ] {
        let device = format!("devices/0000:{slot}:00.0/hwmon/hwmon{index}");
        let chip = t.put(&device, &[("name", "amdgpu"), ("power1_average", avg)]);
        if index == 1 {
            t.put(
                &device,
                &[
                    ("power1_input", "5250000"),
                    ("power2_input", "2000000"),
                    ("power1_cap", "200000000"),
                ],
            );
        }
        t.link(&format!("class/hwmon/hwmon{index}"), &chip);
    }
    let check = |gpu, system, method| {
        let groups = t.read();
        for g in &groups {
            for r in &g.sensors {
                if r.label == "Total System Power Draw" {
                    assert_eq!(g.kind, "system");
                }
            }
        }
        let mut totals: Vec<_> = groups
            .into_iter()
            .flat_map(|g| g.sensors)
            .filter(|r| r.label.starts_with("Total "))
            .collect();
        totals.sort_by(|a, b| a.label.cmp(&b.label));
        assert_eq!(totals.len(), 2);
        assert_eq!(
            (totals[0].label.as_str(), totals[0].value, totals[0].method),
            ("Total GPU Power Draw", gpu, "sum")
        );
        assert_eq!(
            (totals[1].label.as_str(), totals[1].value, totals[1].method),
            ("Total System Power Draw", system, method)
        );
    };
    check(Some(14.0), Some(64.4), "package_gpu");
    t.put(
        "class/powercap/intel-rapl-mmio:0",
        &[("name", "package-0"), ("power_uw", "49000000")],
    );
    t.put(
        "class/powercap/intel-rapl:1",
        &[("name", "package-1"), ("power_uw", "20000000")],
    );
    check(Some(14.0), Some(84.4), "package_gpu");
    t.put(
        "devices/0000:07:00.0/power",
        &[("runtime_status", "suspended")],
    );
    check(None, None, "package_gpu");
    t.put(
        "class/powercap/intel-rapl:2",
        &[("name", "psys"), ("power_uw", "111500000")],
    );
    check(None, Some(111.5), "reading");
}

#[test]
fn powercap_deduplicates_domains_and_prefers_direct_draw() {
    let t = Tree::new();
    let z = t.put(
        "class/powercap/intel-rapl:0",
        &[
            ("name", "package-0"),
            ("power_uw", "45000000"),
            ("energy_uj", "60000"),
            ("constraint_0_power_limit_uw", "150000000"),
            ("constraint_0_name", "long_term"),
        ],
    );
    let d = t.put(
        "class/powercap/intel-rapl:0/intel-rapl:0:a",
        &[("name", "dram"), ("energy_uj", "5555")],
    );
    t.link("class/powercap/intel-rapl:0:a", &d);
    t.link("class/powercap/alias", &z);
    t.put(
        "class/powercap/intel-rapl:0:b",
        &[
            ("name", "gpu"),
            ("power_uw", "4000000"),
            ("constraint_0_power_limit_uw", "6000000"),
        ],
    );
    let g = t.read();
    assert_eq!(g.len(), 3);
    assert_eq!(g[0].kind, "cpu_power");
    assert_eq!(g[0].sensors.len(), 2);
    assert_eq!(find(&g[0], "Package power").value, Some(45.0));
    assert_eq!(find(&g[0], "Package long_term limit").kind, Kind::Limit);
    assert_eq!(g[1].kind, "memory");
    assert_eq!(g[1].sensors.len(), 1);
    assert_eq!(find(&g[1], "DRAM domain power").status, "warming");
    assert_eq!(g[2].kind, "gpu");
    assert_eq!(g[2].sensors.len(), 2); // An integrated domain is not another board power input.
    assert_eq!(find(&g[2], "Integrated GPU domain power").value, Some(4.0));
    assert_eq!(g[2].sensors[1].kind, Kind::Limit);
}

#[test]
fn physical_cores_not_threads_and_no_pairing_across_packages() {
    let t = Tree::new();
    board(&t);
    t.put(
        "class/hwmon/hwmon1",
        &[
            ("name", "coretemp"),
            ("temp1_label", "Core 8"),
            ("temp1_input", "47000"),
        ],
    );
    let cpu = "devices/system/cpu";
    t.put(cpu, &[("present", "0-2")]);
    for (i, c) in [(0, "8"), (1, "8"), (2, "9")] {
        t.put(
            &format!("{cpu}/cpu{i}/topology"),
            &[
                ("physical_package_id", "0"),
                ("die_id", "0"),
                ("core_id", c),
            ],
        );
    }
    t.put(
        &format!("{cpu}/cpufreq/policy0"),
        &[
            ("affected_cpus", "0 1"),
            ("cpuinfo_cur_freq", "3123000"),
            ("scaling_cur_freq", "2000000"),
        ],
    );
    t.put(
        &format!("{cpu}/cpufreq/policy1"),
        &[("affected_cpus", "1-2"), ("scaling_cur_freq", "2555000")],
    );
    t.put(
        &format!("{cpu}/cpufreq/policy2"),
        &[("affected_cpus", ""), ("related_cpus", "4")],
    );
    let g = t.read();
    let pkg = &g[0];
    assert_eq!(pkg.id, "cpu:package:0");
    assert_eq!(find(pkg, "VCCIN").value, Some(2.4));
    assert_eq!(
        pkg.sensors
            .iter()
            .filter(|r| r.kind == Kind::CpuClock)
            .count(),
        2
    );
    let r = find(pkg, "Core 8 frequency");
    assert_eq!(r.core_temp_id.as_ref(), Some(&find(pkg, "Core 8").id));
    assert!(!r.shared_policy);
    assert_eq!(r.value, Some(3123.0));
    assert!(find(pkg, "Core 9 frequency").shared_policy);
    t.put(
        &format!("{cpu}/cpu2/topology"),
        &[("physical_package_id", "1")],
    );
    assert!(
        t.read()
            .iter()
            .flat_map(|g| &g.sensors)
            .all(|r| r.core_temp_id.is_none())
    );
}
#[test]
fn missing_topology_uses_policy_and_never_max_frequency() {
    let t = Tree::new();
    t.put(
        "devices/system/cpu/cpufreq/policy9",
        &[
            ("affected_cpus", "9"),
            ("scaling_max_freq", "4900000"),
            ("scaling_cur_freq", "0"),
        ],
    );
    assert_eq!(find(&t.read()[0], "CPU frequency (policy9)").value, None);
}
