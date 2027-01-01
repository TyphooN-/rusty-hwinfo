use std::process::Command;

#[test]
fn snapshot_is_structured_and_safe_for_pipes() {
    let run = Command::new(env!("CARGO_BIN_EXE_rusty-hwinfo"))
        .arg("--json")
        .output()
        .unwrap();
    assert!(run.status.success() && run.stderr.is_empty());
    assert!(run.stdout.starts_with(b"{"), "expected a sensor snapshot");
    let data: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert!(data["groups"].is_array());
    assert!(data.get("controller").is_none());
    assert!(!run.stdout.contains(&27));
}

#[test]
fn dram_lookup_is_offline_and_exact() {
    for (code, die) in [
        ("04213X8810B", "B-die"),
        ("8810C", "C-die"),
        ("8821C", "CJR"),
        ("W942508BH-5", "BH-5"),
        ("d9gmh", "D9GMH"),
        ("H5CGD8MGBDX021", "M-die"),
        ("K4RAH086VB-BCQK", "B-die"),
        ("D8BNJ", "Rev. A"),
        ("H5CGD8MGBD", ""),
        ("xx8810C", ""),
        ("04213XD9GMH", ""),
    ] {
        let raw = cli(&["--dram-ic", code]);
        let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(doc["die"], die);
        assert!(!raw.contains("xx8810C"));
    }
    let out = Command::new(env!("CARGO_BIN_EXE_rusty-hwinfo"))
        .args(["--dram-ic", "8810B", "--memory"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty() && !out.stderr.is_empty());
}

#[test]
fn memory_is_a_separate_inventory() {
    let run = Command::new(env!("CARGO_BIN_EXE_rusty-hwinfo"))
        .args(["--json", "--modules"])
        .output()
        .unwrap();
    assert!(run.status.success());
    let doc: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert!(doc["modules"].is_array() && doc["spd"].is_array());
    assert!(!doc.to_string().contains("SERIAL_NUMBER"));
    let c = &doc["controller"];
    assert!(c["sets"].is_array());
    assert!(c["undecoded"].is_u64());
    assert!(c.get("grade").is_some() && c.get("scrambling").is_some());
    assert!(matches!(
        c["status"].as_str(),
        Some("" | "unsupported" | "undecoded" | "sampler_unavailable")
    ));
    assert!(!c.to_string().contains("registers"));
    assert!(!c.to_string().contains("seed"));
}
#[test]
fn modules_describe_active_and_stored_timings_separately() {
    let run = Command::new(env!("CARGO_BIN_EXE_rusty-hwinfo"))
        .args(["--modules", "--once"])
        .output()
        .unwrap();
    assert!(run.status.success() && run.stderr.is_empty());
    let text = String::from_utf8(run.stdout).unwrap();
    assert!(
        (text.contains("CL-tRCD-tRP-tRAS")
            || text.contains("CL-tRCD(R/W)-tRP-tRAS")
            || text.contains("timings unavailable"))
            && text.contains("Stored SPD")
    );
    assert!(!text.contains("not live timings"));
}
fn cli(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_rusty-hwinfo"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "args: {args:?}"
    );
    assert!(!out.stdout.contains(&27));
    String::from_utf8(out.stdout).unwrap()
}
#[test]
fn memory_alias_preserves_the_flat_inventory_document() {
    let data: serde_json::Value = serde_json::from_str(&cli(&["--memory", "--json"])).unwrap();
    assert!(data.get("groups").is_none());
    for field in ["modules", "firmware", "spd", "spdUnreadable", "controller"] {
        assert!(data.get(field).is_some());
    }
    let text = cli(&["--memory", "--once"]);
    assert!(
        (text.contains("CL-tRCD-tRP-tRAS")
            || text.contains("CL-tRCD(R/W)-tRP-tRAS")
            || text.contains("timings unavailable"))
            && text.contains("Stored SPD")
    );
}
#[test]
fn device_reports_and_help_use_six_views() {
    let help = cli(&["--help"]);
    assert!(help.contains("DDR1–DDR5") && help.contains("corefreq-cli -M"));
    for key in [
        "AMD K8",
        "Intel 845",
        "hwinfo-bmc --help",
        "4 Memory",
        "5 CPU",
        "6 Graphics",
        "--modules",
        "--memory",
        "--cpu",
        "--graphics",
        "./install.sh --sampler-only",
        "rusty-hwinfo checkout",
    ] {
        assert!(help.contains(key), "missing {key}");
    }
    for (arg, title, kinds) in [
        ("--cpu", "CPU", &["cpu", "cpu_power"][..]),
        ("--graphics", "Graphics", &["gpu_summary", "gpu"][..]),
    ] {
        let text = cli(&[arg]);
        assert!(text.starts_with(&format!("Rusty HWInfo · {title}")));
        let data: serde_json::Value = serde_json::from_str(&cli(&[arg, "--json"])).unwrap();
        assert!(data["truncated"].is_boolean());
        assert!(
            data["groups"]
                .as_array()
                .unwrap()
                .iter()
                .all(|g| kinds.contains(&g["kind"].as_str().unwrap()))
        );
    }
    let conflict = Command::new(env!("CARGO_BIN_EXE_rusty-hwinfo"))
        .args(["--cpu", "--graphics"])
        .output()
        .unwrap();
    assert_eq!(conflict.status.code(), Some(2));
}
#[test]
fn bad_option_is_an_error_not_a_snapshot() {
    let run = Command::new(env!("CARGO_BIN_EXE_rusty-hwinfo"))
        .arg("--bad")
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(2));
    assert!(run.stdout.is_empty());
    assert!(!run.stderr.is_empty());
}
#[test]
fn pipe_defaults_to_plain_text() {
    let run = Command::new(env!("CARGO_BIN_EXE_rusty-hwinfo"))
        .output()
        .unwrap();
    assert!(run.status.success());
    assert!(!run.stdout.contains(&27));
    assert!(
        String::from_utf8(run.stdout)
            .unwrap()
            .contains("Rusty HWInfo")
    );
}

#[test]
fn hardware_is_a_separate_report_and_device_inventory_is_scoped() {
    assert!(cli(&["--help"]).contains("--hardware"));
    let inv: serde_json::Value = serde_json::from_str(&cli(&["--hardware", "--json"])).unwrap();
    assert_eq!(inv["groups"], serde_json::json!([]));
    let text = cli(&["--hardware", "--once"]);
    assert!(text.starts_with("Rusty HWInfo · Hardware"));
    for section in inv["hardware"].as_array().into_iter().flatten() {
        assert!(text.contains(section["title"].as_str().unwrap()));
    }
    for (arg, kinds) in [
        ("--cpu", &["cpu"][..]),
        ("--graphics", &["gpu", "display"][..]),
    ] {
        let doc: serde_json::Value = serde_json::from_str(&cli(&[arg, "--json"])).unwrap();
        assert!(
            doc["hardware"]
                .as_array()
                .into_iter()
                .flatten()
                .all(|s| kinds.contains(&s["kind"].as_str().unwrap()))
        );
    }
}
