//! Synthetic fixed PCI config-space vectors, never live hardware.
use super::*;
use serde_json::{Value, json};
use std::os::unix::fs::symlink;

const K8: [u32; 4] = [0x1383_3545, 0xb31, 0x1004_0c00, 0x067c_0707];
const CPU: &str = "processor : 0\nvendor_id : AuthenticAMD\ncpu family : 15\nmodel : 47\n";

fn device(root: &Path, addr: &str, id: u32) -> PathBuf {
    let dir = root.join("sys/bus/pci/devices").join(addr);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("vendor"), format!("0x{:04x}", id & 65535)).unwrap();
    fs::write(dir.join("device"), format!("0x{:04x}", id >> 16)).unwrap();
    dir.join("config")
}

fn config(id: u32, start: usize, regs: &[u32]) -> Vec<u8> {
    let mut raw = vec![0; start];
    raw[..4].copy_from_slice(&id.to_le_bytes());
    raw.extend(regs.iter().flat_map(|word| word.to_le_bytes()));
    raw
}

fn inventory(root: &Path, kind: &str) -> Inventory {
    inventory_at(
        root,
        &format!("MEMORY_DEVICE_0_SIZE=536870912\nMEMORY_DEVICE_0_TYPE={kind}\n"),
    )
}

fn report(inv: &Inventory) -> String {
    crate::display::modules(inv, 79)
        .into_iter()
        .map(|l| l.text)
        .collect::<String>()
}

fn controller(root: &Path) -> Value {
    serde_json::to_value(inventory(root, "DDR").controller).unwrap()
}

#[test]
fn ddr1_k8_nodes_export_half_cl_modes_and_cycles_without_inventing_channels() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("proc")).unwrap();
    fs::write(root.join("proc/cpuinfo"), CPU).unwrap();
    for addr in [
        "0000:00:18.2",
        "0000:00:1f.2",
        "0000:01:18.2",
        "0000:00:17.2",
        "0000:00:19.1",
        "0001:00:19.2",
    ] {
        fs::write(
            device(root, addr, 0x1102_1022),
            config(0x1102_1022, 0x88, &K8),
        )
        .unwrap();
    }
    let expected = json!({"status":"", "source":"amd_k8", "type":"DDR1", "grade":null,
        "scrambling":null, "undecoded":0, "sets":[{"channels":["00:18.2", "00:1f.2"],
        "timings":{"CL":2.5,"tRCD":3,"tRP":3,"tRAS":8,"tRC":11,"tRFC":14,"tRRD":3,
            "tWR":3,"tWTR":2,"tRWT":4,"tCWL":1,"CR":2,"IdleLimit":32},
        "modes":{"Idle":"dynamic","MemClk":"200 MHz","Tref":"7.8 us @ 200 MHz",
            "AsyncLat":"7 ns","RdPreamble":"5.5 ns"},"chips":{},"below":{}}]});
    assert_eq!(controller(root), expected);
    for kind in ["DDR1", "DDR", ""] {
        let inv = inventory(root, kind);
        assert_eq!(serde_json::to_value(&inv.controller).unwrap(), expected);
        let text = report(&inv);
        for part in [
            "Active DDR1",
            "AMD K8",
            "PCI 00:18.2, 00:1f.2",
            "2.5-3-3-8",
            "CR=2T",
            "tRWT=4",
            "RdPreamble=5.5 ns",
        ] {
            assert!(text.contains(part), "{text}");
        }
        assert!(!text.contains("Channels") && !text.contains("CLx2") && !text.contains("MR0"));
    }
    for kind in ["DDR2", "DDR4", "LPDDR5", "SDRAM"] {
        assert!(inventory(root, kind).controller.sets.is_empty());
    }
    let mut different = K8;
    different[0] = 0x1383_3541;
    fs::write(
        device(root, "0000:00:1f.2", 0x1102_1022),
        config(0x1102_1022, 0x88, &different),
    )
    .unwrap();
    assert_eq!(controller(root)["sets"][1]["timings"]["CL"], 2);
}

#[test]
fn ddr1_k8_protected_nodes_require_fresh_bound_snapshots_and_consistent_cpuid() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("proc")).unwrap();
    let info = root.join("proc/cpuinfo");
    fs::write(&info, CPU).unwrap();
    let file = device(root, "0000:00:18.2", 0x1102_1022);
    fs::write(&file, config(0x1102_1022, 64, &[])).unwrap();
    let cache = root.join("run/omarchy-hwinfo/memory.json");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    let row = json!({"slot":24, "registers":K8});
    let doc = json!({"version":1, "sampled_ms":service::now_ms(), "k8":[row]});
    let save = |v: &Value| fs::write(&cache, v.to_string()).unwrap();
    save(&doc);
    assert_eq!(controller(root)["sets"][0]["timings"]["CL"], 2.5);
    for cpu in [
        String::new(),
        CPU.replace("47", "64"),
        CPU.replace("47", "0"),
        CPU.replace("15", "16"),
        CPU.replace("AuthenticAMD", "GenuineIntel"),
        format!("{CPU}\n{}", CPU.replace("47", "65")),
    ] {
        fs::write(&info, cpu).unwrap();
        assert!(inventory(root, "DDR1").controller.sets.is_empty());
    }
    fs::write(&info, CPU).unwrap();
    for (path, bad) in [
        ("/version", json!(2)),
        ("/sampled_ms", json!(service::now_ms() + 5000)),
        ("/k8", json!([row, row])),
        ("/k8/0/slot", json!(25)),
        ("/k8/0/registers", json!([1, 2, 3])),
        ("/k8/0/registers/0", json!(false)),
    ] {
        let mut invalid = doc.clone();
        *invalid.pointer_mut(path).unwrap() = bad;
        save(&invalid);
        assert!(inventory(root, "DDR").controller.sets.is_empty());
    }
    save(&doc);
    let mut direct = K8;
    direct[0] = 0x1383_3542;
    fs::write(&file, config(0x1102_1022, 0x88, &direct)).unwrap();
    assert_eq!(controller(root)["sets"][0]["timings"]["CL"], 3);
    for (word, bad) in [
        (0, 0),
        (0, 0x1383_3543),
        (0, 0x1383_35f5),
        (0, 0x1387_3545),
        (1, 0xb61),
        (1, 0xf31),
        (1, 0x200b31),
        (2, 0),
        (2, K8[2] | 0x2000),
        (2, K8[2] | 0x100),
        (3, 0),
        (3, 0x0610_0707),
        (3, u32::MAX),
    ] {
        let mut regs = K8;
        regs[word] = bad;
        fs::write(&file, config(0x1102_1022, 0x88, &regs)).unwrap();
        assert!(
            inventory(root, "DDR").controller.sets.is_empty(),
            "{regs:x?}"
        );
    }
}

#[test]
fn ddr1_i845_variants_have_different_clock_encodings_and_require_normal_ddr() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let drc = 0x2000_0171;
    for (id, drt, primary, timings, modes) in [
        (
            0x1a30_8086,
            0x20204,
            "2.5-2-3-6",
            json!({"CL":2.5,"tRCD":2,"tRP":3,"tRAS":6}),
            json!({"Idle":"8 cycles","Tref":"15.6 us"}),
        ),
        (
            0x2560_8086,
            0x20646,
            "1.5-3-2-5",
            json!({"CL":1.5,"tRCD":3,"tRP":2,"tRAS":5}),
            json!({"Idle":"64 cycles","Tref":"7.8 us","tRASmax":"120 us"}),
        ),
    ] {
        let file = device(root, "0000:00:00.0", id);
        fs::write(&file, config(id, 0x78, &[drt, drc])).unwrap();
        assert_eq!(
            controller(root),
            json!({"source":"intel_845","type":"DDR1","status":"","grade":null,"scrambling":null,"undecoded":0,"sets":[{"channels":["00:00.0"],"timings":timings,"chips":{},"below":{},"modes":modes}]})
        );
        let text = report(&inventory(root, "DDR1"));
        assert!(text.contains(primary) && text.contains("Intel 845") && !text.contains("Channels"));
        assert!(inventory(root, "DDR3").controller.sets.is_empty());
        for bad in [drc ^ (1 << 29), drc ^ 0x10, drc ^ 1, drc ^ 0x100, u32::MAX] {
            fs::write(&file, config(id, 0x78, &[drt, bad])).unwrap();
            assert!(inventory(root, "DDR").controller.sets.is_empty());
        }
        for bad in [0x60, 0x620, 0x70000, u32::MAX] {
            fs::write(&file, config(id, 0x78, &[bad, drc])).unwrap();
            assert!(inventory(root, "DDR").controller.sets.is_empty());
        }
        fs::write(&file, config(id ^ 1, 0x78, &[drt, drc])).unwrap();
        assert!(inventory(root, "DDR").controller.sets.is_empty());
        fs::write(&file, config(id, 0x78, &[drt])).unwrap();
        assert!(inventory(root, "DDR").controller.sets.is_empty());
    }
    let file = device(root, "0000:00:00.0", 0x1a30_8086);
    let other = root.join("other");
    fs::write(&other, config(0x1a30_8086, 0x78, &[0x20204, drc])).unwrap();
    fs::remove_file(&file).unwrap();
    symlink(&other, &file).unwrap();
    assert!(inventory(root, "DDR").controller.sets.is_empty());
}
