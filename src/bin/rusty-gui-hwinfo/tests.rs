use super::*;
use rusty_hwinfo::sensors::{Group, Kind, Sensor};

fn snapshot(watts: f64, stamp: u64) -> Snapshot {
    let mut cpu = Group::new("pkg0", "cpu", "Socket 0", "Example processor");
    let mut s = Sensor::new(
        "package",
        "CPU Package",
        Kind::Power,
        Ok(watts),
        "rapl_service",
        "service",
    );
    s.sample_ms = Some(stamp);
    cpu.sensors.push(s);
    cpu.sensors.push(Sensor::new(
        "cap",
        "Power limit",
        Kind::Limit,
        Ok(140.),
        "limit",
        "powercap",
    ));
    let mut gpu = Group::new("gpu1", "gpu", "Test GPU", "PCI 0000:07:00.0");
    gpu.sensors.push(Sensor::new(
        "fan",
        "Fan speed",
        Kind::Fan,
        Ok(0.),
        "reading",
        "fan1_input",
    ));
    Snapshot {
        groups: vec![cpu, gpu],
        ..Default::default()
    }
}
fn paint(d: &mut Desktop, width: f32) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => out.push(t.galley.text().into()),
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    let mut out = vec![];
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 610.),
            )),
            ..Default::default()
        };
        let f = ctx.run_ui(input, |ui| d.show(ui));
        out.clear();
        for s in &f.shapes {
            walk(&s.shape, &mut out)
        }
        f.drop_without_applying_deltas();
    }
    out
}
#[test]
fn sensor_table_uses_new_samples_not_frame_count() {
    let mut d = Desktop::default();
    d.receive(snapshot(50., 1));
    d.receive(snapshot(52.4, 2));
    d.receive(snapshot(52.4, 2));
    for width in [720., 1150.] {
        let rows = paint(&mut d, width);
        for expected in [
            "Sensor",
            "Current",
            "Minimum",
            "Maximum",
            "Average",
            "CPU Package",
            "52.4 W",
            "50.0 W",
            "51.2 W",
            "Fan speed",
            "0 RPM",
        ] {
            assert!(
                rows.iter().any(|s| s == expected),
                "missing {expected}: {rows:?}"
            );
        }
    }
    let g = &d.model.snapshot.groups[0];
    assert_eq!(d.model.stats(g, &g.sensors[0]).unwrap().count, 2);
}

#[test]
fn graphics_summary_stays_above_folded_cards() {
    let mut d = Desktop::default();
    let mut data = snapshot(50., 1);
    let mut summary = Group::new(
        "graphics:power",
        "gpu_summary",
        "Graphics Summary",
        "GPU × 1",
    );
    summary.sensors.push(Sensor::new(
        "total/gpu",
        "Total GPU Power Draw",
        Kind::Power,
        Ok(12.5),
        "sum",
        "GPU × 1",
    ));
    data.groups.insert(1, summary);
    d.receive(data);
    d.page = Page::Graphics;
    d.model.collapsed.insert("gpu1".into());
    for width in [720., 1150.] {
        let rows = paint(&mut d, width);
        // The graph caption contains both names. Match the actual table cells.
        let pos = |label: &str| rows.iter().position(|s| s == label).unwrap();
        let total = pos("Total GPU Power Draw");
        let card = pos("+  Test GPU");
        assert!(pos("−  Graphics Summary") < total && total < card);
        let cells = &rows[total + 1..card];
        assert_eq!(cells.iter().filter(|s| *s == "12.5 W").count(), 4);
        assert!(!rows.iter().any(|s| s == "Fan speed" || s == "CPU Package"));
    }
}

#[test]
fn device_filter_search_and_inspector_share_the_live_session() {
    let mut d = Desktop::default();
    d.receive(snapshot(50., 1));
    d.receive(snapshot(52.4, 2));
    d.page = Page::Graphics;
    let graphics = paint(&mut d, 1150.);
    assert!(graphics.iter().any(|t| t == "Fan speed"));
    assert!(!graphics.iter().any(|t| t == "CPU Package"));
    d.page = Page::Sensors;
    d.query = "pACkAge".into();
    let rows = paint(&mut d, 720.);
    assert!(!rows.iter().any(|s| s == "Fan speed"));
    assert!(rows.iter().any(|s| s == "51.2 W"));
    assert!(rows.iter().any(|s| s.contains("RAPL service average")));
    assert!(rows.iter().any(|s| s.contains("2 samples")));
    d.query = "nothing matches".into();
    assert!(
        paint(&mut d, 1150.)
            .iter()
            .any(|t| t.contains("No matching"))
    );
    d.query.clear();
    d.page = Page::Management;
    assert!(
        paint(&mut d, 1150.)
            .iter()
            .any(|t| t.contains("hwinfo-bmc"))
    );
    d.page = Page::Memory;
    d.memory = Some(Default::default());
    d.details = true;
    let mem = paint(&mut d, 720.);
    assert!(mem.iter().any(|t| t.contains("Stored SPD")));
    assert!(mem.iter().any(|t| t.contains("timings unavailable")));
    d.details = false;
    d.page = Page::Sensors;
    d.last = Some(Instant::now() - Duration::from_secs(20));
    let stale = paint(&mut d, 1150.);
    assert!(stale.iter().any(|t| t.contains("Stale")));
    // The chart's upper bound is also 52.4 W. Check the table itself.
    assert!(
        stale
            .windows(5)
            .any(|row| row == ["CPU Package", "—", "50.0 W", "52.4 W", "51.2 W"]),
        "{stale:?}"
    );
}

#[test]
fn recording_controls_and_interval_are_visible_in_a_small_tile() {
    let mut desktop = Desktop::default();
    desktop.receive(snapshot(50., 1));
    let rows = paint(&mut desktop, 720.);
    assert!(rows.iter().any(|s| s == "Log CSV"));
    assert!(rows.iter().any(|s| s == "1.5 s"));
}

#[test]
fn csv_cannot_clobber_a_log_or_treat_names_as_formulas() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("sensors.csv");
    let mut frame = snapshot(52.4, 33);
    frame.groups[0].label = "=1+1".into();
    frame.groups[0].sensors[0].label = "CPU, \"Pkg\"".into();
    frame.groups[1].sensors.push(Sensor::new(
        "missing",
        "missing",
        Kind::Power,
        Err("denied"),
        "reading",
        "power1_input",
    ));
    let mut log = recording::Log::new(&path).unwrap();
    assert!(recording::Log::new(&path).is_err());
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    log.write(&frame, 12345).unwrap();
    let rows = fs::read_to_string(path).unwrap();
    assert_eq!(rows.lines().count(), 5);
    assert!(rows.contains("\"'=1+1\""));
    assert!(rows.contains("\"CPU, \"\"Pkg\"\"\""));
    assert!(rows.contains("12345,33,"));
    assert!(rows.contains(",52.4,"));
    assert!(rows.contains(",0,"));
    assert!(rows.contains(",,\"denied\""));
}

#[test]
fn chart_names_the_sensor_before_the_potentially_long_device_name() {
    let mut d = Desktop::default();
    d.receive(snapshot(37., 12));
    assert!(
        paint(&mut d, 720.)
            .iter()
            .any(|t| t.starts_with("CPU Package  /  Socket 0"))
    );
}
#[test]
fn hardware_shows_only_relevant_inventory_in_details() {
    let mut d = Desktop::default();
    let mut data = snapshot(50., 1);
    for (kind, title, value) in [
        ("system", "Chassis", "Tower"),
        ("display", "DP-2", "Example display"),
        ("network", "Network adapter", "2500 Mb/s"),
    ] {
        data.hardware.push(rusty_hwinfo::sensors::Section {
            kind,
            title: title.into(),
            fields: vec![["Description".into(), value.into()]],
        });
    }
    d.receive(data);
    d.memory = Some(Default::default());
    d.details = true;
    for width in [720., 1150.] {
        for (page, expected) in [
            (Page::Board, [true, false, false]),
            (Page::Graphics, [false, true, false]),
            (Page::Devices, [false, false, true]),
            (Page::Summary, [true, true, true]),
        ] {
            d.page = page;
            let text = paint(&mut d, width).join(" ");
            for (value, present) in ["Tower", "Example display", "2500 Mb/s"]
                .into_iter()
                .zip(expected)
            {
                assert_eq!(text.contains(value), present, "{text}");
            }
        }
    }
}
