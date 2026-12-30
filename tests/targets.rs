use std::process::Command;

#[test]
fn headless_default_and_standalone_gui_share_a_library() {
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let package = &doc["packages"][0];
    let targets = package["targets"].as_array().unwrap();
    assert_eq!(package["default_run"], "rusty-hwinfo");
    assert!(
        targets
            .iter()
            .any(|t| t["kind"][0] == "lib" && t["name"] == "rusty_hwinfo")
    );
    let gui = targets
        .iter()
        .find(|t| t["name"] == "rusty-gui-hwinfo")
        .expect("standalone desktop target");
    assert_eq!(gui["required-features"], serde_json::json!(["gui"]));
    for name in ["eframe", "egui_extras"] {
        assert!(
            package["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["name"] == name && d["optional"] == true)
        );
    }
    assert!(
        package["features"]["default"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
}

#[cfg(feature = "gui")]
#[test]
fn desktop_help_and_version_do_not_open_a_window() {
    let run = |flag| {
        Command::new(env!("CARGO_BIN_EXE_rusty-gui-hwinfo"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .arg(flag)
            .output()
            .unwrap()
    };
    for flag in ["--version", "--help"] {
        let out = run(flag);
        assert!(out.status.success());
        assert!(
            String::from_utf8(out.stdout)
                .unwrap()
                .contains("rusty-gui-hwinfo")
        );
    }
    assert_eq!(run("--not-supported").status.code(), Some(2));
}
