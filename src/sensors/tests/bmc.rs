use super::*;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

fn save(t: &Tree, body: &str) -> PathBuf {
    let dir = t.0.path().join("run/hwinfo-bmc");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let file = dir.join("sensors.json");
    fs::write(&file, body).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    file
}
fn frame() -> Value {
    json!({"version":1,"sampled_ms":service::now_ms(),"target":"x11","protocol":"ipmi","sensors":[
        {"id":"a","label":"PSU","kind":"power","value":146.2},
        {"id":"b","label":"FAN1","kind":"fan","value":0},
        {"id":"c","label":"Inlet","kind":"temperature","value":null}
    ]})
}

#[test]
fn bmc_rows_stay_separate_and_repeated_frames_count_once() {
    let t = Tree::new();
    let mut doc = frame();
    assert!(t.read().is_empty());
    let mut collector = Collector::at(t.0.path());
    let mut model = crate::model::Model::default();
    for (protocol, name) in [
        ("ipmi", "IPMI 2.0"),
        ("local", "Local IPMI"),
        ("redfish", "Redfish"),
    ] {
        doc["protocol"] = json!(protocol);
        save(&t, &doc.to_string());
        model.update(collector.snapshot());
        model.update(collector.snapshot());
        assert_eq!(model.snapshot.groups.len(), 1);
        let g = &model.snapshot.groups[0];
        assert_eq!(g.kind, "bmc");
        assert_eq!(g.label, format!("BMC · x11 · {name}"));
        assert_eq!(find(g, "PSU").method, "bmc");
        assert_eq!(model.stats(g, find(g, "PSU")).unwrap().count, 1);
        assert_eq!(find(g, "FAN1").value, Some(0.));
        assert_eq!(find(g, "Inlet").status, "unavailable");
        assert_eq!(find(g, "Inlet").sample_ms, doc["sampled_ms"].as_u64());
        assert!(!crate::model::View::Cpu.matches_group(g));
        assert!(crate::display::plain(&model).contains("BMC"));
    }
    doc["sensors"] = json!([]);
    save(&t, &doc.to_string());
    assert_eq!(t.read()[0].sensors[0].status, "unavailable");
}

#[test]
fn redfish_efficiency_is_electrical_but_fan_percent_is_not() {
    use crate::model::{Model, Row, View};
    let t = Tree::new();
    let mut doc = frame();
    doc["protocol"] = json!("redfish");
    doc["sensors"] = json!([
        {"id":"efficiency.A","label":"PS 1 efficiency (calc)","kind":"percent","value":87.5},
        {"id":"fan.B","label":"Fan","kind":"percent","value":40}
    ]);
    save(&t, &doc.to_string());
    let mut c = Collector::at(t.0.path());
    let mut m = Model::default();
    m.update(c.snapshot());
    m.update(c.snapshot());
    let sensors = &m.snapshot.groups[0].sensors;
    assert_eq!(
        crate::display::value(&sensors[0], sensors[0].value),
        "87.5 %"
    );
    assert_eq!(crate::display::value(&sensors[1], sensors[1].value), "40 %");
    assert_eq!(m.view_counts(), (1, 1));
    let rows = m.rows();
    let [Row::Group(_, 1), Row::Sensor(g, r, _)] = rows[..] else {
        panic!("expected just the efficiency row");
    };
    assert_eq!(r.id, "efficiency.A");
    assert_eq!(m.stats(g, r).unwrap().count, 1);
    m.view = View::All;
    assert_eq!(m.view_counts(), (2, 1));
}

#[test]
fn bmc_invalid_or_unsafe_frame_is_not_telemetry() {
    let t = Tree::new();
    let good = frame();
    let file = save(&t, &good.to_string());
    assert_eq!(t.read().len(), 1);
    let first = &good["sensors"][0];
    for (key, value) in [
        ("version", json!(2)),
        ("extra", json!(false)),
        ("sampled_ms", json!(u64::MAX)),
        ("target", json!("x/y")),
        ("protocol", json!("http")),
        ("sensors", json!([first, first])),
        ("sensors", json!([["id", "bad", "power", 0]])),
    ] {
        let mut doc = good.clone();
        doc[key] = value;
        save(&t, &doc.to_string());
        assert!(t.read().is_empty(), "{key}");
    }
    if let Some(then) = service::now_ms().checked_sub(120_001) {
        let mut old = frame();
        old["sampled_ms"] = json!(then);
        save(&t, &old.to_string());
        assert!(t.read().is_empty());
    }
    for (key, value) in [
        ("id", json!("")),
        ("kind", json!("cpu_clock")),
        ("label", json!("<img>")),
        ("value", json!(true)),
        ("value", json!(-1)),
        ("value", json!(1e10)),
    ] {
        let mut doc = good.clone();
        doc["sensors"][0][key] = value;
        save(&t, &doc.to_string());
        assert!(t.read().is_empty(), "{key}");
    }
    save(
        &t,
        &good.to_string().replace("\"id\":", "\"id\":\"x\",\"id\":"),
    );
    assert!(t.read().is_empty());
    save(&t, &good.to_string());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(t.read().is_empty());
    save(&t, &good.to_string());
    let real = file.with_file_name("real");
    fs::rename(&file, &real).unwrap();
    symlink(real, file).unwrap();
    assert!(t.read().is_empty());
}
