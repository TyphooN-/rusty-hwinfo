use super::*;
use std::time::{Duration, Instant};

fn group<'a>(snapshot: &'a Snapshot, id: &str) -> &'a Group {
    let mut matches = snapshot.groups.iter().filter(|g| g.id == id);
    let g = matches.next().unwrap_or_else(|| panic!("missing {id}"));
    assert!(matches.next().is_none(), "duplicate group {id}");
    g
}

fn row<'a>(g: &'a Group, id: &str) -> &'a Sensor {
    let mut matches = g.sensors.iter().filter(|s| s.id == id);
    let sensor = matches.next().unwrap_or_else(|| panic!("missing {id}"));
    assert!(matches.next().is_none(), "duplicate row {id}");
    sensor
}

#[test]
fn cpu_ticks_join_smt_and_sparse_packages() {
    let t = Tree::new();
    t.put(
        "devices/system/cpu",
        &[("present", "0,4,8"), ("online", "0,4,8")],
    );
    for (id, socket) in [(0, "2"), (4, "2"), (8, "5")] {
        t.put(
            &format!("devices/system/cpu/cpu{id}/topology"),
            &[
                ("physical_package_id", socket),
                ("die_id", "0"),
                ("core_id", "7"),
            ],
        );
    }
    t.put(
        "devices/system/cpu/cpufreq/policy8",
        &[("affected_cpus", "8"), ("scaling_cur_freq", "2700000")],
    );
    let before = "cpu 200 20 40 1000 20 3 2 1 50 5\n\
                  cpu0 100 10 20 500 10 1 1 1 25 3\n\
                  cpu4 80 10 20 200 10 2 1 0 25 2\n\
                  cpu8 20 0 0 300 0 0 0 0 0 0";
    let after = "cpu 260 25 55 1150 30 6 4 6 80 7\n\
                 cpu8 20 0 0 400 0 0 0 0 0 0\n\
                 cpu0 150 10 25 540 10 4 3 1 50 3\n\
                 cpu4 90 15 30 210 20 2 1 5 30 4";
    t.put("../proc", &[("stat", before)]);
    let mut c = Collector::at(t.0.path());
    let first = c.snapshot();
    assert_eq!(
        row(group(&first, "cpu:usage"), "usage:cpu").status,
        "warming"
    );
    t.put("../proc", &[("stat", after)]);
    let next = c.snapshot();
    assert!(!next.truncated);
    let total = group(&next, "cpu:usage");
    let cpu = row(total, "usage:cpu");
    assert_eq!(cpu.label, "Total CPU usage");
    assert_eq!(
        (cpu.kind, cpu.method, cpu.value),
        (Kind::Percent, "counter", Some(36.))
    );
    assert_eq!(row(total, "usage:iowait").value, Some(4.));
    assert_eq!(row(total, "usage:steal").value, Some(2.));
    let a = group(&next, "cpu:package:2");
    assert_eq!(row(a, "usage:package").value, Some(60.));
    assert_eq!(row(a, "usage:core:2:0:7").value, Some(60.));
    let b = group(&next, "cpu:package:5");
    assert_eq!(row(b, "usage:core:5:0:7").value, Some(0.));
    assert_eq!(row(b, "cpufreq:5:0:7").value, Some(2700.));
}

#[test]
fn incomplete_topology_and_regressions_rebaseline_without_zeroes() {
    let t = Tree::new();
    t.put(
        "devices/system/cpu/cpu0/topology",
        &[("physical_package_id", "9"), ("core_id", "0")],
    );
    let mut c = Collector::at(t.0.path());
    assert!(c.snapshot().groups.is_empty());
    for ticks in ["10 0 1 90 8", "15 0 1 94 7", "1 0 1 99 7", "1 0 1 99 7"] {
        let data = format!("cpu {ticks} 0 0 0\ncpu0 {ticks} 0 0 0");
        t.put("../proc", &[("stat", &data)]);
        let snapshot = c.snapshot();
        assert_eq!(snapshot.groups.len(), 1);
        let cpu = row(group(&snapshot, "cpu:usage"), "usage:cpu");
        assert_eq!((cpu.status, cpu.value), ("warming", None));
    }
    t.put("../proc", &[("stat", "cpu 10 0 1 100 7 0 0 0")]);
    assert_eq!(
        row(group(&c.snapshot(), "cpu:usage"), "usage:cpu").value,
        Some(90.)
    );
    t.put(
        "../proc",
        &[("stat", "cpu 18446744073709551616 0 0 0 0 0 0 0")],
    );
    assert!(c.snapshot().groups.is_empty());
    t.put("../proc", &[("stat", "cpu 11 0 1 110 7 0 0 0")]);
    assert_eq!(
        row(group(&c.snapshot(), "cpu:usage"), "usage:cpu").value,
        None
    );
}

#[test]
fn memory_uses_available_and_validates_each_pair() {
    let t = Tree::new();
    let data = "MemTotal: 8192 kB\nMemFree: 500 kB\nMemAvailable: 3072 kB\n\
                SwapTotal: 4096 kB\nSwapFree: 1024 kB";
    t.put("../proc", &[("meminfo", data)]);
    let mut c = Collector::at(t.0.path());
    let snapshot = c.snapshot();
    let memory = group(&snapshot, "memory:usage");
    assert_eq!(memory.kind, "memory");
    assert_eq!(memory.sensors.len(), 6);
    for (id, value, kind) in [
        ("memory:used", 5., "mib"),
        ("memory:available", 3., "mib"),
        ("memory:load", 62.5, "percent"),
        ("swap:used", 3., "mib"),
        ("swap:free", 1., "mib"),
        ("swap:load", 75., "percent"),
    ] {
        let sensor = row(memory, id);
        assert_eq!(serde_json::to_value(sensor.kind).unwrap(), kind);
        assert_eq!((sensor.value, sensor.method), (Some(value), "reading"));
    }
    for bad in [
        "MemFree: 20 kB",
        "MemAvailable: 2000 kB",
        "MemAvailable: 200 B",
        "MemAvailable: -1 kB",
        "MemAvailable: 40 kB\nMemAvailable: 41 kB",
    ] {
        let data = format!("MemTotal: 1000 kB\n{bad}\nSwapTotal: 0 kB\nSwapFree: 0 kB");
        t.put("../proc", &[("meminfo", &data)]);
        assert!(c.snapshot().groups.is_empty());
    }
}

#[test]
fn physical_io_uses_elapsed_seconds_and_512_byte_sectors() {
    let t = Tree::new();
    let initial = "2 0 100 0 3 0 500 0 0 0 0";
    t.put("class/block/sda", &[("dev", "8:0"), ("stat", initial)]);
    t.dir("class/block/sda/device");
    for name in ["loop0", "dm-0", "sdb"] {
        let base = format!("class/block/{name}");
        t.put(&base, &[("dev", "8:1"), ("stat", initial)]);
        t.dir(&format!("{base}/device"));
    }
    t.put("class/block/sdb", &[("partition", "1")]);
    t.dir("class/net/private-name/device");
    t.put("class/net/private-name", &[("ifindex", "7"), ("type", "1")]);
    let net = "class/net/private-name/statistics";
    t.put(net, &[("rx_bytes", "4096"), ("tx_bytes", "8192")]);
    for (device, index, ty) in [("lo", "1", "772"), ("bridge", "8", "1")] {
        let base = format!("class/net/{device}");
        t.put(&base, &[("ifindex", index), ("type", ty)]);
        t.put(
            &format!("{base}/statistics"),
            &[("rx_bytes", "4"), ("tx_bytes", "5")],
        );
    }
    let mut c = Collector::at(t.0.path());
    let start = Instant::now();
    let first = c.snapshot();
    let after_first = Instant::now();
    assert_eq!(first.groups.len(), 2);
    for s in first.groups.iter().flat_map(|g| &g.sensors) {
        assert_eq!((s.value, s.status), (None, "warming"));
    }
    t.put(
        "class/block/sda",
        &[("stat", "3 0 6244 0 4 0 1524 0 0 250 0")],
    );
    t.put(net, &[("rx_bytes", "528384"), ("tx_bytes", "3153920")]);
    std::thread::sleep(Duration::from_millis(250));
    // Bound the real collector's interval from both sides; don't assume a scheduler delay.
    let min = after_first.elapsed().as_secs_f64();
    let next = c.snapshot();
    let max = start.elapsed().as_secs_f64();
    assert!(
        !serde_json::to_string(&next)
            .unwrap()
            .contains("private-name")
    );
    let disk = group(&next, "storage:usage:8:0");
    let nic = group(&next, "network:usage:7");
    assert_eq!((disk.kind, nic.kind), ("storage", "other"));
    for (s, delta, kind) in [
        (find(disk, "Read rate"), 3., "mib_per_sec"),
        (find(disk, "Write rate"), 0.5, "mib_per_sec"),
        (find(disk, "Drive utilization"), 25., "percent"),
        (find(nic, "Receive rate"), 0.5, "mib_per_sec"),
        (find(nic, "Transmit rate"), 3., "mib_per_sec"),
    ] {
        assert_eq!(serde_json::to_value(s.kind).unwrap(), kind);
        assert_eq!(s.method, "counter");
        assert!((delta / max..=delta / min).contains(&s.value.unwrap()));
    }
    t.put("class/block/sda", &[("stat", initial)]);
    t.put(net, &[("rx_bytes", "0"), ("tx_bytes", "0")]);
    std::thread::sleep(Duration::from_millis(210));
    let reset = c.snapshot();
    assert_eq!(reset.groups.len(), 2);
    assert!(
        reset
            .groups
            .iter()
            .flat_map(|g| &g.sensors)
            .all(|s| s.value.is_none())
    );
    t.put("class/block/sda", &[("stat", "bad")]);
    t.put(net, &[("rx_bytes", "-1"), ("tx_bytes", "bad")]);
    assert!(c.snapshot().groups.is_empty());
}

#[test]
fn batteries_need_consistent_units_and_valid_capacities() {
    let t = Tree::new();
    t.put(
        "class/power_supply/BAT0",
        &[
            ("type", "Battery"),
            ("capacity", "35"),
            ("energy_full", "68000"),
            ("energy_full_design", "80000"),
            ("energy_now", "65000"),
        ],
    );
    t.put(
        "class/power_supply/BAT1",
        &[
            ("type", "Battery"),
            ("charge_now", "1530"),
            ("charge_full", "1800"),
            ("energy_full_design", "2000"),
        ],
    );
    t.put(
        "class/power_supply/BAT2",
        &[
            ("type", "Battery"),
            ("capacity", "120"),
            ("energy_full", "600"),
            ("energy_full_design", "500"),
        ],
    );
    t.put(
        "class/power_supply/BAT3",
        &[
            ("type", "Battery"),
            ("present", "0"),
            ("energy_full", "400"),
            ("energy_full_design", "500"),
        ],
    );
    t.put(
        "class/power_supply/BAT4",
        &[
            ("type", "Battery"),
            ("charge_full", "800"),
            ("charge_full_design", "1000"),
        ],
    );
    let snapshot = Collector::at(t.0.path()).snapshot();
    assert_eq!(snapshot.groups.len(), 3);
    let g = group(&snapshot, "supply:BAT0");
    assert_eq!(row(g, "capacity").value, Some(35.));
    assert_eq!(row(g, "wear").value, Some(15.));
    let second = group(&snapshot, "supply:BAT1");
    assert_eq!(second.sensors.len(), 1);
    assert_eq!(row(second, "capacity").value, Some(85.));
    assert_eq!(
        row(group(&snapshot, "supply:BAT4"), "wear").value,
        Some(20.)
    );
}

#[test]
fn existing_groups_have_priority_at_the_limit() {
    let t = Tree::new();
    t.put(
        "../proc",
        &[("meminfo", "MemTotal: 8192 kB\nMemAvailable: 3072 kB")],
    );
    for i in 0..79 {
        t.put(
            &format!("class/power_supply/AC{i}"),
            &[("type", "Mains"), ("voltage_now", "12000000")],
        );
    }
    let mut c = Collector::at(t.0.path());
    let before = c.snapshot();
    assert_eq!(before.groups.len(), 80);
    assert!(!before.truncated);
    t.put(
        "class/power_supply/AC79",
        &[("type", "Mains"), ("voltage_now", "12000000")],
    );
    let after = c.snapshot();
    assert!(after.truncated);
    assert_eq!(after.groups.len(), 80);
    for i in 0..80 {
        assert_eq!(group(&after, &format!("supply:AC{i}")).kind, "supply");
    }
}

#[test]
fn one_package_joins_usage_and_rejects_an_escaping_proc_link() {
    let t = Tree::new();
    let other = Tree::new();
    t.put("devices/system/cpu", &[("present", "1")]);
    t.put(
        "devices/system/cpu/cpu1/topology",
        &[
            ("physical_package_id", "3"),
            ("die_id", "1"),
            ("core_id", "4"),
        ],
    );
    t.put(
        "class/hwmon/hwmon1",
        &[("name", "coretemp"), ("temp1_input", "42000")],
    );
    let proc = other.put(
        "../proc",
        &[("meminfo", "MemTotal: 4096 kB\nMemAvailable: 1024 kB")],
    );
    t.link("../proc/meminfo", &proc.join("meminfo"));
    let mut c = Collector::at(t.0.path());
    for times in ["10 0 0 90 0 0 0 0", "20 0 0 100 0 0 0 0"] {
        let stat = format!("cpu {times}\ncpu1 {times}");
        t.put("../proc", &[("stat", &stat)]);
        let snapshot = c.snapshot();
        assert_eq!(snapshot.groups.len(), 1);
        let rows = group(&snapshot, "cpu:package:3");
        assert!(rows.sensors.iter().any(|r| r.kind == Kind::Temperature));
        if times.starts_with("20") {
            assert_eq!(row(rows, "usage:cpu").value, Some(50.));
            assert_eq!(row(rows, "usage:core:3:1:4").value, Some(50.));
        }
    }
}

#[test]
fn existing_rows_have_priority_over_new_groups() {
    let t = Tree::new();
    t.put(
        "../proc",
        &[("meminfo", "MemTotal: 8192 kB\nMemAvailable: 3072 kB")],
    );
    let chip = t.put("class/hwmon/hwmon0", &[("name", "sample")]);
    for n in 1..=511 {
        fs::write(chip.join(format!("fan{n}_input")), "1200").unwrap();
    }
    let snapshot = Collector::at(t.0.path()).snapshot();
    assert!(snapshot.truncated);
    let fans = snapshot
        .groups
        .iter()
        .flat_map(|g| &g.sensors)
        .filter(|r| r.kind == Kind::Fan);
    assert_eq!(fans.count(), 511);
}
