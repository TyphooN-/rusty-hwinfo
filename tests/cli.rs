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
    assert!(!run.stdout.contains(&27));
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
