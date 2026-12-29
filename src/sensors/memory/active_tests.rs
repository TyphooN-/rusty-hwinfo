//! Synthetic DDR4 vectors from the collector's test contract, not hardware dumps.
use super::*;
use serde_json::{Value, json};
use std::os::unix::fs::{PermissionsExt, symlink};
use tempfile::TempDir;
use unicode_width::UnicodeWidthStr;

const WORDS: [u32; 11] = [
    0x8933_a012,
    0x1490_47a4,
    0x0014_08d1,
    0xcf,
    0x00da_a60e,
    0xc200_0300,
    0x8000,
    0xa34,
    8,
    0x31cd,
    0x0403_0b07,
];
const OFFSETS: [usize; 11] = [
    0x200, 0x204, 0x208, 0x20c, 0x214, 0x218, 0x220, 0x22c, 0x23c, 0x298, 0x2a0,
];
fn expected() -> Value {
    json!({
        "CL":16, "tRCD":18, "tRP":17, "tRAS":38, "CR":1, "tCWL":14, "tRFC":437,
        "tREFI":9742, "tWR":20, "tRTP":10, "tWTR":4, "tWTR_L":11, "tRRD":4,
        "tRRD_L":7, "tFAW":16, "tCCD_L":7, "tCCD_WR_L":8, "tRDRDDR":1,
        "tRDRDDD":2, "tWRWRDR":3, "tWRWRDD":4, "tWRRDDR":5, "tRDWRSR":12,
        "tRDWRDR":13, "tRDWRDD":14, "tCKE":7, "tXP":6, "tXPDLL":15, "tPRPDEN":2,
        "tMOD":24, "tMRD":8, "tZQoper":512, "tZQCS":128, "tXSDLL":768
    })
}
fn channel(device: &str) -> Value {
    json!({"bus":255,"device":device,"registers":WORDS})
}
fn slots(device: &str, words: [u32; 3]) -> Value {
    json!({"bus":255,"device":device,"registers":words})
}
fn properties(rate: u32) -> String {
    format!(
        "MEMORY_DEVICE_0_SIZE=17179869184\nMEMORY_DEVICE_0_TYPE=DDR4\nMEMORY_DEVICE_0_CONFIGURED_SPEED_MTS={rate}\n"
    )
}
fn record() -> Value {
    json!({"version":1,"sampled_ms":service::now_ms(),"channels":[channel("6fb0")],
        "modules":[slots("6faa", [0x4100,0,0])],"scrambling":[7,7]})
}
fn device(root: &Path, addr: &str, vendor: &str, id: &str) -> PathBuf {
    let path = root.join("sys/bus/pci/devices").join(addr);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("vendor"), vendor).unwrap();
    fs::write(path.join("device"), format!("0x{id}")).unwrap();
    path.join("config")
}
fn config(id: u16, offsets: &[usize], values: &[u32]) -> Vec<u8> {
    let mut data = vec![0; offsets.last().unwrap() + 4];
    data[..2].copy_from_slice(&0x8086u16.to_le_bytes());
    data[2..4].copy_from_slice(&id.to_le_bytes());
    for (&offset, v) in offsets.iter().zip(values) {
        data[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
    }
    data
}
struct Fixture(TempDir);
impl Fixture {
    fn new() -> Self {
        let t = Self(tempfile::tempdir().unwrap());
        for (addr, id) in [
            ("ff:14.0", "6fb0"),
            ("ff:14.1", "6fb1"),
            ("ff:15.0", "6fb4"),
            ("ff:17.0", "6fd0"),
            ("ff:17.1", "6fd1"),
            ("ff:18.1", "6fd5"),
            ("7f:17.1", "6fd1"),
            ("ff:13.2", "6faa"),
            ("ff:13.3", "6fab"),
            ("ff:16.2", "6f6a"),
            ("ff:16.3", "6f6b"),
        ] {
            device(t.0.path(), &format!("0000:{addr}"), "0x8086", id);
        }
        fs::create_dir_all(t.cache().parent().unwrap()).unwrap();
        t
    }
    fn cache(&self) -> PathBuf {
        self.0.path().join("run/omarchy-hwinfo/memory.json")
    }
    fn inventory(&self, data: &str) -> Inventory {
        inventory_at(self.0.path(), data)
    }
    fn read(&self, doc: &Value, rate: u32) -> Value {
        fs::write(self.cache(), doc.to_string()).unwrap();
        self.controller(&properties(rate))
    }
    fn controller(&self, data: &str) -> Value {
        serde_json::to_value(self.inventory(data)).unwrap()["controller"].take()
    }
}

#[test]
fn ddr4_rejects_foreign_snapshot() {
    let t = Fixture(tempfile::tempdir().unwrap());
    fs::create_dir_all(t.cache().parent().unwrap()).unwrap();
    device(t.0.path(), "0000:ff:14.0", "0x8086", "6fb0");
    device(t.0.path(), "0000:ff:13.2", "0x8086", "6faa");
    assert_eq!(t.read(&record(), 2400)["status"], "");
    for (field, value) in [
        ("/channels/0/bus", json!(127)),
        ("/channels/0/device", json!("6fd0")),
        ("/modules/0/device", json!("6fab")),
    ] {
        let mut doc = record();
        *doc.pointer_mut(field).unwrap() = value;
        assert_eq!(t.read(&doc, 2400)["status"], "sampler_unavailable");
    }
}

#[test]
fn all_cycles_grouped_by_channel_and_mr0_with_grade_and_minima() {
    let t = Fixture::new();
    let mut doc = record();
    doc["channels"] = json!([
        channel("6fd1"),
        channel("6fb0"),
        channel("6fd0"),
        channel("6fb1")
    ]);
    doc["modules"] = json!(["6faa", "6fab", "6f6a", "6f6b"].map(|id| slots(id, [0x4100, 0, 0])));
    let mut c = t.read(&doc, 2497);
    assert_eq!(
        c,
        json!({"status":"","grade":2400,"scrambling":true,"undecoded":0,
        "sets":[{"channels":["A","B","C","D"],"timings":expected(),
        "chips":{"tWR":20,"tRTP":10},"below":{"tRRD":5,"tFAW":27}}]})
    );
    let mixed = format!(
        "{}MEMORY_DEVICE_1_SIZE=8589934592\nMEMORY_DEVICE_1_TYPE=DDR3\n",
        properties(2497)
    );
    c = t.controller(&mixed);
    assert!(c["grade"].is_null());
    assert_eq!(c["sets"][0]["below"], json!({}));
    assert_eq!(t.controller("")["sets"][0]["below"], json!({}));
}

#[test]
fn channel_labels_follow_per_bus_layout_and_split_chip_writes() {
    let t = Fixture::new();
    let mut doc = record();
    doc["channels"] = json!([
        channel("6fb0"),
        channel("6fb4"),
        channel("6fd0"),
        channel("6fd5"),
        channel("6fd1")
    ]);
    doc["channels"][4]["bus"] = json!(127);
    doc["channels"][1]["registers"][9] = json!(0x31ed);
    doc["channels"][3]["registers"][7] = json!(0xe34);
    doc["scrambling"] = json!([7, 0]);
    let c = t.read(&doc, 0);
    assert_eq!(c["sets"][0]["channels"], json!(["7f D", "ff A", "ff E"]));
    assert_eq!(c["sets"][1]["channels"], json!(["ff C"]));
    assert_eq!(c["sets"][1]["timings"]["tRDWRDD"], 15);
    assert_eq!(c["sets"][2]["channels"], json!(["ff H"]));
    assert_eq!(c["sets"][2]["chips"], json!({"tWR":22,"tRTP":11}));
    assert!(c["scrambling"].is_null());
    doc["scrambling"] = json!([0]);
    assert_eq!(t.read(&doc, 0)["scrambling"], false);
}

#[test]
fn widest_populated_chip_controls_activation_timing_without_guessing() {
    let t = Fixture::new();
    let mut doc = record();
    let x16 = json!({"tRRD":7,"tRRD_L":8,"tFAW":36});
    for (words, expected) in [
        ([0x4000, 0x4000, 0], json!({})),
        ([0, 0x4100, 0], json!({"tFAW":26})),
        ([0x4100, 0, 0x4200], x16),
        ([0, 0, 0], json!({})),
        ([0x4100, 0x4300, 0], json!({})),
    ] {
        doc["modules"] = json!([slots("6faa", words)]);
        assert_eq!(t.read(&doc, 2400)["sets"][0]["below"], expected);
    }
    doc["channels"] = json!([channel("6fb0"), channel("6fb1"), channel("6fd0")]);
    doc["modules"] = json!([slots("6fab", [0x4100, 0, 0])]);
    let c = t.read(&doc, 2400);
    assert_eq!(c["sets"][0]["channels"], json!(["A", "C"]));
    assert_eq!(c["sets"][1]["channels"], json!(["B"]));
}

#[test]
fn grade_tolerance_rounding_and_even_write_recovery() {
    let t = Fixture::new();
    let mut doc = record();
    doc["channels"][0]["registers"][1] = json!(0x0a94_47a4);
    doc["channels"][0]["registers"][10] = json!(0x0b04);
    for (rate, grade, ccd, wr) in [
        (1600, 1600, 5, 12),
        (1866, 1866, 5, 14),
        (2133, 2133, 6, 16),
        (2399, 2400, 6, 18),
        (2497, 2400, 7, 20),
        (2666, 2666, 7, 20),
        (2933, 2933, 8, 22),
        (3200, 3200, 8, 24),
    ] {
        let c = t.read(&doc, rate);
        assert_eq!(c["grade"], grade);
        let below = &c["sets"][0]["below"];
        assert_eq!(below["tCCD_L"], ccd);
        assert_eq!(below["tCCD_WR_L"], ccd);
        assert_eq!(below["tWR"], wr);
    }
    assert_eq!(
        t.read(&doc, 3200)["sets"][0]["below"],
        json!({"tRRD_L":8,"tCCD_L":8,
        "tCCD_WR_L":8,"tWR":24,"tFAW":34,"tWTR_L":12,"tRTP":12,"tCKE":8})
    );
}

#[test]
fn contradictory_channels_are_counted_not_presented_as_timings() {
    let t = Fixture::new();
    let mut doc = record();
    doc["channels"] = json!([
        channel("6fb0"),
        channel("6fb1"),
        channel("6fd0"),
        channel("6fd1")
    ]);
    doc["channels"][0]["registers"][7] = json!(0);
    doc["channels"][1]["registers"][4] = json!((437 << 15) | 999);
    doc["channels"][2]["registers"][4] = json!((99 << 15) | 9742);
    doc["channels"][3]["registers"] = json!(vec![u32::MAX; 11]);
    let c = t.read(&doc, 2400);
    assert_eq!(c["status"], "undecoded");
    assert_eq!(c["sets"], json!([]));
    assert_eq!(c["undecoded"], 4);
    doc["channels"]
        .as_array_mut()
        .unwrap()
        .push(channel("6fb4"));
    doc["channels"][4]["registers"][7] = json!(0xa64);
    doc["channels"][4]["registers"][0] = json!(WORDS[0] + (1 << 9));
    let c = t.read(&doc, 2400);
    assert_eq!(c["status"], "");
    assert_eq!(c["undecoded"], 4);
    assert_eq!(c["sets"][0]["timings"]["CL"], 17);
}

#[test]
fn malformed_or_untrusted_memory_snapshots_are_not_partially_accepted() {
    let t = Fixture::new();
    let good = record();
    let stamp = good["sampled_ms"].as_i64().unwrap();
    let missing = json!({"status":"sampler_unavailable","undecoded":0,"grade":null,"scrambling":null,"sets":[]});
    assert_eq!(t.controller(""), missing);
    for (path, bad) in [
        ("/version", json!(2)),
        ("/sampled_ms", json!(stamp - 150_001)),
        ("/sampled_ms", json!(stamp + 100_000)),
        ("/channels/0/registers/4", json!(true)),
        ("/channels/0/registers/4", json!(1u64 << 32)),
        ("/channels/0/registers", json!(&WORDS[1..])),
        ("/channels/0/bus", json!(256)),
        ("/channels/0/device", json!("6fb2")),
        ("/channels/0", json!([255, "6fb0", WORDS])),
        ("/channels", json!([channel("6fb0"), channel("6fb0")])),
        ("/modules", json!({})),
        ("/modules/0/device", json!("6fb0")),
        ("/modules/0/registers", json!([1])),
        ("/modules", json!([good["modules"][0], good["modules"][0]])),
        ("/scrambling", json!([8])),
        ("/scrambling", json!(7)),
        ("/scrambling", json!(vec![7; 65])),
    ] {
        let mut doc = good.clone();
        *doc.pointer_mut(path).unwrap() = bad;
        assert_eq!(t.read(&doc, 2400), missing, "{path}");
    }
    let mut doc = good.clone();
    doc["channels"][0]["seed"] = json!(0);
    assert_eq!(t.read(&doc, 0), missing);
    let path = t.cache();
    for bad in [
        good.to_string()
            .replace("\"bus\":255", "\"bus\":255,\"bus\":255"),
        format!("{good}{}", " ".repeat(16_384)),
    ] {
        fs::write(&path, bad).unwrap();
        assert_eq!(t.controller(""), missing);
    }
    assert_eq!(t.read(&good, 0)["status"], "");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
    assert_eq!(t.controller(""), missing);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let dir = path.parent().unwrap();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o757)).unwrap();
    assert_eq!(t.controller(""), missing);
    fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    let real = dir.join("original");
    fs::rename(&path, &real).unwrap();
    symlink(&real, &path).unwrap();
    assert_eq!(t.controller(""), missing);
}

#[test]
fn pci_identity_short_config_and_direct_precedence() {
    let t = Fixture(tempfile::tempdir().unwrap());
    fs::create_dir_all(t.cache().parent().unwrap()).unwrap();
    let root = t.0.path();
    let timing = device(root, "0000:ff:14.0", "0x1022", "6fb0");
    let data = config(0x6fb0, &OFFSETS, &WORDS);
    fs::write(&timing, &data).unwrap();
    let mut doc = record();
    doc["scrambling"] = json!([0]);
    assert_eq!(t.read(&doc, 2400)["status"], "unsupported");
    device(root, "0000:ff:14.0", "0x8086", "2fb0");
    assert_eq!(t.controller("")["status"], "unsupported");
    device(root, "0000:ff:14.0", "0x8086", "6fb0");
    let slot = device(root, "0000:ff:13.0", "0x8086", "6faa");
    fs::write(slot, config(0x6faa, &[0x80, 0x84, 0x88], &[0, 0x4200, 0])).unwrap();
    let flags = device(root, "0000:ff:14.2", "0x8086", "6fb2");
    // The file ends at the flags. Reading even one extra word would fail.
    fs::write(flags, config(0x6fb2, &[0x1e0], &[0x9f])).unwrap();
    let c = t.controller(&properties(2400));
    assert_eq!(c["sets"][0]["timings"], expected());
    assert_eq!(c["sets"][0]["below"]["tFAW"], 36);
    assert_eq!(c["scrambling"], true);
    assert_eq!(fs::read(&timing).unwrap(), data);
    fs::write(&timing, &data[..data.len() - 1]).unwrap();
    assert_eq!(t.controller("")["scrambling"], false);
    fs::remove_file(t.cache()).unwrap();
    assert_eq!(t.controller("")["status"], "sampler_unavailable");
    fs::write(&timing, config(0x6fb1, &OFFSETS, &WORDS)).unwrap();
    assert_eq!(t.controller("")["status"], "sampler_unavailable");
    fs::remove_file(&timing).unwrap();
    let outside = root.join("outside");
    fs::write(&outside, &data).unwrap();
    symlink(&outside, &timing).unwrap();
    assert_eq!(t.controller("")["status"], "sampler_unavailable");
}

#[test]
fn compact_modules_keep_active_cycles_chip_settings_and_minima_visible() {
    let t = Fixture::new();
    let mut doc = record();
    doc["channels"]
        .as_array_mut()
        .unwrap()
        .push(channel("6fb1"));
    doc["channels"][1]["registers"][4] = json!(0);
    t.read(&doc, 2497);
    let inv = t.inventory(&properties(2497));
    let serialized = serde_json::to_string(&inv).unwrap();
    assert!(!serialized.contains("registers") && !serialized.contains("seed"));
    for width in [39, 79, 119, 256] {
        let lines = crate::display::modules(&inv, width);
        let text = lines
            .iter()
            .map(|l| l.text.trim())
            .collect::<Vec<_>>()
            .join(" ");
        for fragment in [
            "Active DDR4",
            "CL-tRCD-tRP-tRAS",
            "16-18-17-38",
            "CR=1T",
            "MR0",
            "tWR=20",
            "tRTP=10",
            "DDR4-2400",
            "tRRD=4/5",
            "tFAW=16/27",
            "Scrambling on",
            "Undecoded: 1",
            "Stored SPD",
        ] {
            assert!(text.contains(fragment), "{width}: {fragment} missing");
        }
        for (key, value) in expected().as_object().unwrap() {
            if !matches!(key.as_str(), "CL" | "tRCD" | "tRP" | "tRAS") {
                assert!(text.contains(&format!("{key}={value}")));
            }
        }
        assert!(lines.iter().all(|l| l.text.width() <= width));
    }
}

#[test]
fn xeon_ddr3_direct_and_service_keep_buses_and_skip_empty_channels() {
    let root = tempfile::tempdir().unwrap();
    let system = root.path();
    let props = properties(1333).replace("DDR4", "DDR3");
    let words = [0xc1d329u32, 0x8a945355, 0x568a28];
    let mut doc = json!({"version":1,"sampled_ms":service::now_ms(),"channels":[],"modules":[],"scrambling":[]});
    let cache = system.join("run/omarchy-hwinfo/memory.json");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    for (bus, dev, id, tad, slot) in [
        (127, "10.0", "0eb0", "0f.2", "0eaa"),
        (255, "10.0", "0eb0", "0f.2", "0eaa"),
        (255, "1e.0", "0ef0", "1d.2", "0e6a"),
    ] {
        device(system, &format!("0000:{bus:02x}:{dev}"), "0x8086", id);
        device(system, &format!("0000:{bus:02x}:{tad}"), "0x8086", slot);
        doc["channels"]
            .as_array_mut()
            .unwrap()
            .push(json!({"bus":bus,"device":id,"registers":words}));
        doc["modules"]
            .as_array_mut()
            .unwrap()
            .push(json!({"bus":bus,"device":slot,"registers":[0x4000,0,0]}));
    }
    let save = |v: &Value| {
        fs::write(&cache, v.to_string()).unwrap();
        inventory_at(system, &props)
    };
    let inv = save(&doc);
    assert_eq!(inv.controller.status, "");
    let out = serde_json::to_value(&inv).unwrap();
    assert_eq!(out["controller"]["source"], "xeon_ddr3");
    let set = &out["controller"]["sets"][0];
    assert_eq!(set["channels"], json!(["7f A", "ff A", "ff C"]));
    assert_eq!(
        set["timings"],
        json!({"CL":9,"tRCD":9,"tRP":9,"tRAS":24,"tCWL":7,"CR":2,"tWR":10,"tRTP":5,"tWTR":5,"tRRD":5,"tFAW":20,"tCKE":3,"tRFC":173,"tREFI":5200,"tPRPDEN":2,"tWRRDSR":16})
    );
    assert_eq!(set["chips"], json!({}));
    let text = crate::display::modules(&inv, 79)
        .into_iter()
        .map(|l| l.text)
        .collect::<String>();
    assert!(
        text.contains("Active DDR3")
            && text.contains("9-9-9-24")
            && !text.contains("MR0")
            && !text.contains("DDR4")
    );
    // Empty upper channel functions on two-HA parts don't add DIMMs.
    device(system, "0000:ff:10.4", "0x8086", "0eb4");
    device(system, "0000:ff:0f.4", "0x8086", "0eac");
    doc["channels"]
        .as_array_mut()
        .unwrap()
        .push(slots("0eb4", words));
    doc["modules"]
        .as_array_mut()
        .unwrap()
        .push(slots("0eac", [0; 3]));
    assert_eq!(
        save(&doc).controller.sets[0].channels,
        ["7f A", "ff A", "ff C"]
    );
    doc["modules"][2]["registers"][0] = json!(0);
    assert_eq!(save(&doc).controller.sets[0].channels, ["7f A", "ff A"]);
    doc["channels"][0]["registers"] = json!([0, 0, 0]);
    assert_eq!(save(&doc).controller.undecoded, 1);
    doc["channels"][0]["registers"] = json!(WORDS);
    assert_eq!(save(&doc).controller.status, "sampler_unavailable");
    doc["channels"][0] = channel("6fb0");
    assert_eq!(save(&doc).controller.status, "sampler_unavailable");
}

#[test]
fn xeon_ddr3_extended_dclks_by_generation_and_function() {
    let offsets = [
        0x200, 0x204, 0x208, 0x20c, 0x210, 0x214, 0x218, 0x220, 0x23c, 0x240, 0x244,
    ];
    let mut words = [
        0xc1d329u32,
        0x8a945355,
        0x578ff8d1,
        0x6532126a,
        0x983f,
        0x5a568a28,
        0x61007200,
        0x4080,
        0xfa70008,
        0x25,
        4,
    ];
    let mut expected = json!({
        "CL":9,"tRCD":9,"tRP":9,"tRAS":24,"CR":2,"tCWL":9,"tRFC":173,"tREFI":5200,
        "tWR":10,"tRTP":5,"tWTR":5,"tRRD":5,"tFAW":20,"tCKE":3,"tPRPDEN":2,
        "tCCD":6,"tRDRDDR":6,"tRDRDDD":7,"tWRWRDR":8,"tWRWRDD":9,"tWRRDSR":16,
        "tWRRDDR":15,"tWRRDDD":8,"tXP":3,"tXPDLL":10,"tCS_OE":6,"tODT_OE":5,
        "OREFNI":63,"tREFIx9":46080,"tMOD":12,"tZQoper":256,"tXS":180,"tXSDLL":512
    });
    for (addr, id, tad, slot, count, label) in [
        ("1e.0", 0x0ef0, "1d.2", 0x0e6a, 7, "C"),
        ("10.0", 0x0eb0, "0f.2", 0x0eaa, 11, "A"),
        ("10.4", 0x3cb4, "0f.2", 0x3caa, 11, "A"),
    ] {
        if id == 0x0eb0 {
            for (name, n) in [
                ("tZQCS", 64),
                ("tZQCSperiod", 85196800),
                ("tSTAB", 4007),
                ("tMRD_RDIMM", 8),
                ("tCKOFF", 5),
                ("tMRD", 4),
            ] {
                expected[name] = json!(n);
            }
        } else if id == 0x3cb4 {
            words[3] = 0x6532176a;
            words[5] = 0x5a569450;
            expected.as_object_mut().unwrap().remove("tPRPDEN");
            expected["tCWL"] = json!(6);
            expected["tWRRDDR"] = json!(7);
            expected["tRDWRSR"] = json!(11);
            expected["tRDWRDR"] = json!(9);
            expected["tRDWRDD"] = json!(10);
        }
        let root = tempfile::tempdir().unwrap();
        let t = Fixture(root);
        let system = t.0.path();
        let pci = |dev: &str, id: u16| {
            device(
                system,
                &format!("0000:ff:{dev}"),
                "0x8086",
                &format!("{id:04x}"),
            )
        };
        let c = pci(addr, id);
        let d = pci(tad, slot);
        fs::create_dir_all(t.cache().parent().unwrap()).unwrap();
        let props = properties(1333).replace("DDR4", "DDR3");
        let mut doc = json!({"version":1,"sampled_ms":service::now_ms(),"scrambling":[],
            "channels":[{"bus":255,"device":format!("{id:04x}"),"registers":&words[..count]}],
            "modules":[slots(&format!("{slot:04x}"), [0,0x4000,0])]});
        fs::write(t.cache(), doc.to_string()).unwrap();
        let serviced = t.controller(&props);
        assert_eq!(serviced["status"], "");
        assert_eq!(serviced["sets"][0]["channels"], json!([label]));
        assert_eq!(serviced["sets"][0]["timings"], expected);
        doc["channels"][0]["registers"] = json!(&words[..if count == 7 { 11 } else { 7 }]);
        fs::write(t.cache(), doc.to_string()).unwrap();
        assert_eq!(t.controller(&props)["status"], "sampler_unavailable");
        fs::write(&d, config(slot, &[0x80, 0x84, 0x88], &[0, 0x4000, 0])).unwrap();
        fs::write(&c, config(id, &offsets[..count], &words)).unwrap();
        assert_eq!(t.controller(&props), serviced);
        for (index, value) in [(2, u32::MAX), (0, 0xc1e529), (3, u32::MAX)] {
            let mut bad = words;
            bad[index] = value;
            fs::write(&c, config(id, &offsets[..count], &bad)).unwrap();
            assert_eq!(t.controller(&props)["status"], "undecoded");
        }
    }
}

#[test]
fn inventory_heading_never_assumes_ddr4() {
    let t = tempfile::tempdir().unwrap();
    for kind in ["DDR2", "DDR3", "DDR5", "LPDDR5", "Unknown"] {
        let inv = inventory_at(t.path(), &properties(1333).replace("DDR4", kind));
        let text = crate::display::modules(&inv, 79)
            .into_iter()
            .map(|l| l.text)
            .collect::<String>();
        assert!(
            !text.contains("DDR4") && !text.contains("unsupported controller"),
            "{text}"
        );
        if kind != "Unknown" {
            assert!(text.contains(&format!("{kind} · active timings unavailable")));
        }
    }
}
