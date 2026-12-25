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
        device(t.0.path(), "0000:ff:14.0", "0x8086", "6fb0");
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
    let t = Fixture::new();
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
