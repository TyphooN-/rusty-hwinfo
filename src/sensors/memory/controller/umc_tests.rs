use super::*;

const RECORD: &str = r#"{"version":1,"type":"DDR5","channels":[{"id":11,"pstate":2,"modes":{"GDM":"ON"},"timings":{"CL":36,"tRCD_RD":34,"tRCD_WR":32,"tRP":34,"tRAS":64,"tWRRD":0,"tPHYWRD":0,"tREFI":65535,"tPOWERDOWN":3,"tFAW_DLR":15,"tRDPOST":0,"tPRE_PD":2,"tWRMPR":23},"refresh":[{"cs":0,"tRFC1":818,"tRFC2":439,"tRFCsb":379,"tREFSBRD":60},{"cs":3,"tRFC1":800}]}]}"#;

#[test]
fn umc_preserves_per_cs_refresh_and_zero_timings() {
    let c = umc::parse(RECORD, &[]).unwrap();
    assert_eq!(c.source, Some("amd_umc"));
    assert_eq!(c.kind, Some("DDR5"));
    assert_eq!(c.sets.len(), 2);
    assert_eq!(c.sets[0].channels, ["UMC11:P2:CS0"]);
    assert_eq!(c.sets[1].channels, ["UMC11:P2:CS3"]);
    assert_eq!(c.sets[1].timings["tRFC1"], 800);
    assert!(!c.sets[1].timings.contains_key("tRFC2"));
    let inv = Inventory {
        controller: c,
        ..Inventory::default()
    };
    let lines = crate::display::modules(&inv, 80);
    let text = lines
        .iter()
        .map(|l| l.text.trim())
        .collect::<Vec<_>>()
        .join(" ");
    for key in [
        "AMD UMC",
        "36-34/32-34-64",
        "GDM=ON",
        "tWRRD=0",
        "tPHYWRD=0",
        "tREFSBRD=60",
        "tPRE_PD=2",
        "tRFCsb=379",
    ] {
        assert!(text.contains(key), "{key}: {text}");
    }
    let mut raw: serde_json::Value = serde_json::from_str(RECORD).unwrap();
    raw["channels"][0]["refresh"] = serde_json::json!([]);
    let c = umc::parse(&raw.to_string(), &[]).unwrap();
    assert_eq!(c.sets[0].channels, ["UMC11:P2"]);
    assert!(!c.sets[0].timings.contains_key("tRFC1"));
}

#[test]
fn umc_refuses_cross_generation_and_duplicate_fields() {
    for (k, v) in [
        (r#""id":11"#, r#""id":12"#),
        (r#""cs":3"#, r#""cs":0"#),
        (r#""pstate":2"#, r#""pstate":4"#),
        ("tRFCsb", "tRFC4"),
        ("DDR5", "DDR3"),
        ("ON", "?"),
        (r#""CL":36"#, r#""CL":36,"CL":35"#),
        (r#""CL":36"#, r#""CL":0"#),
        ("tWRRD", "unknown"),
    ] {
        let raw = RECORD.replace(k, v);
        assert_ne!(raw, RECORD);
        assert!(umc::parse(&raw, &[]).is_none(), "{raw}");
    }
}
