use super::*;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

fn processor(t: &Tree, vendor: &str, family: &str, model: &str, suffix: &str) {
    let path = t.0.path().join("proc");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("cpuinfo"), format!("vendor_id : {vendor}\ncpu family : {family}\nmodel : {model}\nmodel name : Test CPU {suffix}\n")).unwrap();
    t.put("devices/system/cpu", &[("present", "0")]);
    t.put(
        "devices/system/cpu/cpu0/topology",
        &[
            ("physical_package_id", "0"),
            ("die_id", "0"),
            ("core_id", "0"),
        ],
    );
}
fn uncore(t: &Tree, domain: &str, khz: &str) -> PathBuf {
    t.put(
        &format!("devices/system/cpu/intel_uncore_frequency/{domain}"),
        &[("current_freq_khz", khz)],
    )
    .join("current_freq_khz")
}
fn record() -> Value {
    use rustix::time::{ClockId, clock_gettime};
    let now = clock_gettime(ClockId::Boottime);
    let stamp = now.tv_sec * 1000 + now.tv_nsec / 1_000_000;
    json!({"version":1, "sampled_ms":stamp, "tsc_khz":2_290_118, "uncore":[{"package":0,"die":0,"khz":2_700_000}]})
}
fn save(t: &Tree, record: &Value) -> PathBuf {
    let dir = t.0.path().join("run/omarchy-hwinfo");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("clocks.json");
    fs::write(&path, record.to_string()).unwrap();
    path
}
fn rows(t: &Tree) -> Vec<Sensor> {
    t.read()
        .into_iter()
        .flat_map(|g| g.sensors)
        .filter(|s| s.kind == Kind::CpuClock)
        .collect()
}

#[test]
fn multi_socket_base_clock_is_not_a_third_processor() {
    let t = Tree::new();
    processor(&t, "GenuineIntel", "6", "62", "@ 2.70GHz");
    t.put("devices/system/cpu", &[("present", "0-1")]);
    t.put(
        "devices/system/cpu/cpu1/topology",
        &[
            ("physical_package_id", "1"),
            ("die_id", "1"),
            ("core_id", "0"),
        ],
    );
    for i in 0..2 {
        t.put(
            &format!("class/powercap/intel-rapl:{i}"),
            &[("name", &format!("package-{i}")), ("power_uw", "46000000")],
        );
    }
    let groups = t.read();
    let clock = groups
        .iter()
        .find(|g| g.sensors.iter().any(|r| r.id == "clock:base"))
        .unwrap();
    assert_eq!(clock.label, "CPU reference clock");
    assert_eq!(
        groups
            .iter()
            .filter(|g| g.label.contains("Test CPU"))
            .count(),
        2
    );
}

#[test]
fn measured_base_and_ring_share_the_package_and_not_the_core_policy() {
    let t = Tree::new();
    processor(&t, "GenuineIntel", "6", "79", "@ 2.20GHz");
    t.put(
        "devices/system/cpu/cpufreq/policy0",
        &[("affected_cpus", "0"), ("scaling_cur_freq", "2900000")],
    );
    let p = uncore(&t, "package_00_die_00", "1200000");
    let rec = record();
    save(&t, &rec);
    let groups = t.read();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].id, "cpu:package:0");
    let r = &groups[0].sensors;
    assert_eq!(
        r.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(),
        ["Base clock", "Ring clock", "Core 0 frequency"]
    );
    assert_eq!(
        (r[0].method, r[0].source.as_str(), r[0].sample_ms),
        ("bus_clock", "TSC ÷ 22", rec["sampled_ms"].as_u64())
    );
    assert!((r[0].value.unwrap() - 104.09627).abs() < 0.00001);
    assert_eq!(
        (r[1].method, r[1].sample_ms, r[1].value),
        ("ring_clock", None, Some(12.0 * r[0].value.unwrap()))
    );
    assert!(r[1].source.ends_with("× base clock"));
    board(&t);
    let r = rows(&t);
    assert_eq!(r[0].value, Some(104.09375));
    assert!(r[0].source.contains("1/32 MHz"));
    assert_eq!(r[1].value, Some(12.0 * 104.09375));
    fs::set_permissions(&p, fs::Permissions::from_mode(0o000)).unwrap();
    if File::open(p).is_err() {
        let r = rows(&t);
        assert_eq!(
            (r[1].value, r[1].sample_ms),
            (Some(27.0 * 104.09375), rec["sampled_ms"].as_u64())
        );
    }
}

#[test]
fn direct_uncore_is_a_whole_multiplier_not_an_arbitrary_frequency() {
    let t = Tree::new();
    save(&t, &record());
    for (model, suffix) in [("79", "@ 2.20GHz"), ("94", "@ 4.00GHz")] {
        processor(&t, "GenuineIntel", "6", model, suffix);
        for khz in ["2750000", "12700001", "12800000", "99999", "0", "-100000"] {
            uncore(&t, "package_00_die_00", khz);
            let r = rows(&t);
            let clock = r.last().unwrap();
            assert_eq!(clock.method, "ring_clock");
            assert_eq!(clock.status, "unavailable", "model {model}, {khz} kHz");
            assert!(clock.sample_ms.is_none() && clock.value.is_none());
        }
        for khz in ["100000", "12700000"] {
            uncore(&t, "package_00_die_00", khz);
            assert!(rows(&t).last().unwrap().value.is_some());
        }
    }
}

#[test]
fn later_processors_use_direct_uncore_domains_without_a_base_clock() {
    let t = Tree::new();
    processor(&t, "GenuineIntel", "6", "94", "@ 4.00GHz");
    save(&t, &record());
    uncore(&t, "package_00_die_01", "0");
    uncore(&t, "package_00_die_00", "1200000");
    uncore(&t, "uncore00", "3000000");
    let r = rows(&t);
    assert_eq!(r.len(), 2);
    assert_eq!(
        (&*r[0].label, r[0].value, r[0].sample_ms),
        ("CPU 0 die 0 uncore clock", Some(1200.), None)
    );
    assert_eq!(
        (&*r[1].label, r[1].value, r[1].status),
        ("CPU 0 die 1 uncore clock", None, "unavailable")
    );
    assert!(r.iter().all(|s| s.source.ends_with("× 100 MHz")));
}

#[test]
fn base_ratio_requires_a_supported_intel_signature_and_exact_nominal_multiplier() {
    let t = Tree::new();
    let mut doc = record();
    doc["tsc_khz"] = json!(3_400_000);
    save(&t, &doc);
    processor(&t, "GenuineIntel", "6", "42", "@ 3.40GHz");
    assert_eq!(rows(&t).first().and_then(|s| s.value), Some(100.));
    for (vendor, family, model, brand) in [
        ("GenuineIntel", "6", "79", "@ 2.25GHz"),
        ("GenuineIntel", "6", "79", "@ 0.00GHz"),
        ("GenuineIntel", "6", "79", "@ 2.20GHz more"),
        ("GenuineIntel", "6", "79", ""),
        ("GenuineIntel", "6", "26", "@ 2.70GHz"),
        ("GenuineIntel", "6", "94", "@ 4.00GHz"),
        ("AuthenticAMD", "6", "79", "@ 2.20GHz"),
        ("GenuineIntel", "5", "79", "@ 2.20GHz"),
    ] {
        processor(&t, vendor, family, model, brand);
        assert!(rows(&t).is_empty());
    }
}

#[test]
fn clocks_reject_partial_stale_duplicate_future_and_invalid_records() {
    let t = Tree::new();
    processor(&t, "GenuineIntel", "6", "79", "@ 2.20GHz");
    uncore(&t, "package_00_die_00", "2700000");
    let missing = || {
        let r = rows(&t);
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|s| s.value.is_none()
            && s.sample_ms.is_none()
            && s.status == "sampler_unavailable"));
    };
    missing();
    let good = record();
    let stamp = good["sampled_ms"].as_i64().unwrap();
    let die = &good["uncore"][0];
    for (field, bad) in [
        ("version", json!(2)),
        ("sampled_ms", json!(stamp - 8_001)),
        ("sampled_ms", json!(stamp + 100_000)),
        ("sampled_ms", json!(true)),
        ("tsc_khz", json!(true)),
        ("tsc_khz", json!(2_290_118.5)),
        ("tsc_khz", json!(99_999)),
        ("tsc_khz", json!(10_000_001)),
        ("uncore", json!({})),
        ("uncore", json!([die, die])),
        ("uncore", json!([[0, 0, 2_700_000]])),
        ("extra", json!(0)),
    ] {
        let mut doc = good.clone();
        doc[field] = bad;
        save(&t, &doc);
        missing();
    }
    for (field, bad) in [
        ("khz", 2_750_000),
        ("khz", 12_800_000),
        ("khz", 0),
        ("die", -1),
        ("package", 10_000),
        ("extra", 1),
    ] {
        let mut doc = good.clone();
        doc["uncore"][0][field] = json!(bad);
        save(&t, &doc);
        missing();
    }
    let mut doc = good.clone();
    doc.as_object_mut().unwrap().remove("tsc_khz");
    save(&t, &doc);
    missing();
    doc["tsc_khz"] = Value::Null;
    let path = save(&t, &doc);
    assert!(
        rows(&t)
            .iter()
            .all(|s| s.status == "unavailable" && s.sample_ms.is_none())
    );
    fs::write(
        &path,
        good.to_string().replace("\"die\":0", "\"die\":0,\"die\":0"),
    )
    .unwrap();
    missing();
    save(&t, &good);
    assert!(rows(&t).iter().all(|s| s.value.is_some()));
}

#[test]
fn known_server_msr_only_if_driver_missing_and_exactly_eight_bytes() {
    let t = Tree::new();
    processor(&t, "GenuineIntel", "6", "79", "@ 2.20GHz");
    board(&t);
    save(&t, &record());
    let dir = t.0.path().join("dev/cpu/0");
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join("msr");
    let mut fixture = vec![0; 0x621];
    fixture.extend_from_slice(&0x81bu64.to_le_bytes());
    fs::write(&p, &fixture).unwrap();
    let r = rows(&t);
    assert_eq!(r.len(), 2);
    assert_eq!(
        (r[1].label.as_str(), r[1].value, r[1].sample_ms),
        ("Ring clock", Some(27.0 * 104.09375), None)
    );
    assert!(r[1].source.contains("0x621"));
    assert_eq!(fs::read(&p).unwrap(), fixture);
    fs::write(&p, &fixture[..fixture.len() - 1]).unwrap();
    assert_eq!(rows(&t).len(), 1);
    fs::write(&p, &fixture).unwrap();
    processor(&t, "GenuineIntel", "6", "42", "@ 3.40GHz");
    assert_eq!(rows(&t).len(), 1);
    processor(&t, "GenuineIntel", "6", "79", "@ 2.20GHz");
    uncore(&t, "package_00_die_00", "1200000");
    assert_eq!(rows(&t)[1].value, Some(12.0 * 104.09375));
}
