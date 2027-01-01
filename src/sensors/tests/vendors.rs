use super::*;

mod boards;

fn pci(t: &Tree, slot: &str, vendor: &str, class: &str) -> PathBuf {
    t.put(
        &format!("bus/pci/devices/{slot}"),
        &[("vendor", vendor), ("device", "0x2684"), ("class", class)],
    )
}

#[test]
fn platform_cpu_identity() {
    let t = Tree::new();
    t.put("devices/system/cpu", &[("present", "0")]);
    t.put(
        "devices/system/cpu/cpu0/topology",
        &[
            ("physical_package_id", "0"),
            ("die_id", "0"),
            ("core_id", "0"),
        ],
    );
    t.put(
        "class/hwmon/hwmon0",
        &[("name", "coretemp"), ("temp1_input", "43000")],
    );
    for (vendor, family, model, brand) in [
        ("GenuineIntel", 6, 15, "Intel Core 2 Duo E6600"),
        ("AuthenticAMD", 15, 67, "AMD Athlon 64 X2"),
        (
            "GenuineIntel",
            6,
            62,
            "Intel(R) Xeon(R) CPU E5-2697 v2 @ 2.70GHz",
        ),
        ("AuthenticAMD", 23, 113, "AMD Ryzen 7 3700X"),
        ("AuthenticAMD", 25, 97, "AMD Ryzen 9 7950X"),
        (
            "GenuineIntel",
            6,
            183,
            "13th Gen Intel(R) Core(TM) i9-13900K",
        ),
    ] {
        let info = format!(
            "processor : 0\nvendor_id : {vendor}\ncpu family : {family}\nmodel : {model}\nmodel name : {brand}\nstepping : 4\n"
        );
        t.put("../proc", &[("cpuinfo", &info)]);
        let groups = t.read();
        assert_eq!(groups[0].sensors[0].value, Some(43.));
        assert_eq!(
            groups[0].label,
            format!("{brand} · {vendor} family {family} model {model} stepping 4")
        );
        if model == 62 {
            assert_eq!(groups[0].sensors[1].source, "TSC ÷ 27");
        }
    }
}

#[test]
fn platform_cpu_missing_brand_and_incomplete_records() {
    let t = Tree::new();
    t.put(
        "../proc",
        &[(
            "cpuinfo",
            "vendor_id: AuthenticAMD\ncpu family: 26\nmodel: 68\nstepping: bad\n",
        )],
    );
    assert_eq!(
        t.read().first().map(|g| g.label.as_str()),
        Some("AMD CPU · AuthenticAMD family 26 model 68")
    );
    t.put(
        "../proc",
        &[(
            "cpuinfo",
            "vendor_id: GenuineIntel\ncpu family: 6\nmodel name: Xeon\n\nmodel: 62\n",
        )],
    );
    assert_eq!(t.read()[0].label, "Xeon");
}

#[test]
fn platform_cpu_power_only_keeps_socket_and_model() {
    let t = Tree::new();
    t.put(
        "../proc",
        &[(
            "cpuinfo",
            "vendor_id: GenuineIntel\ncpu family: 6\nmodel: 62\nmodel name: Xeon E5\n",
        )],
    );
    t.put(
        "class/powercap/intel-rapl:0",
        &[("name", "package-0"), ("power_uw", "40000000")],
    );
    let groups = t.read();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0].label,
        "CPU package 0 · Xeon E5 · GenuineIntel family 6 model 62"
    );
}

#[test]
fn platform_board_chipset_and_host() {
    let t = Tree::new();
    t.put(
        "class/dmi/id",
        &[
            ("sys_vendor", "Dell Inc."),
            ("product_name", "PowerEdge R720"),
        ],
    );
    for (slot, class, device) in [
        ("00.0", "0x060000", "0x0e00"),
        ("1f.0", "0x060100", "0x1d41"),
        ("1f.3", "0x0c0500", "0x1d22"),
    ] {
        fs::write(
            pci(&t, &format!("0000:00:{slot}"), "0x8086", class).join("device"),
            device,
        )
        .unwrap();
    }
    let groups = t.read();
    let board = &groups[0];
    assert_eq!(
        board.label,
        "Dell Inc. PowerEdge R720 · Intel C600/X79 LPC [8086:1d41]"
    );
    assert!(board.detail.contains("Xeon E5 v2"));
    assert!(board.detail.contains("[8086:0e00]"));
    assert!(board.detail.contains("SMBus [8086:1d22]"));
    assert_eq!(board.sensors[0].value, None);
}

#[test]
fn platform_board_local_database_and_limits() {
    let t = Tree::new();
    t.put(
        "class/dmi/id",
        &[
            ("board_vendor", "ASRock"),
            ("board_name", &format!("X870 {}", "A".repeat(120))),
        ],
    );
    t.put(
        "class/hwmon/hwmon0",
        &[("name", "it8688"), ("fan1_input", "810")],
    );
    fs::write(
        pci(&t, "0000:00:00.0", "0x1022", "0x060000").join("device"),
        "0x14d8",
    )
    .unwrap();
    fs::write(
        pci(&t, "0000:00:14.3", "0x1022", "0x060100").join("device"),
        "0x790e",
    )
    .unwrap();
    t.put("../usr/share/hwdata", &[("pci.ids", "1002  ATI\n\t790e  Wrong vendor\n1022  AMD\n\t14d8  Raphael/Granite Ridge Root Complex\n\t790e  FCH LPC Bridge\n\t\t790e 0001  Wrong board\n")]);
    let groups = t.read();
    let board = &groups[0];
    assert!(board.label.starts_with("ASRock X870 "));
    assert!(board.label.ends_with(" · AMD FCH LPC Bridge [1022:790e]"));
    assert!(board.label.chars().count() <= 120);
    assert_eq!(
        board.detail,
        "it8688 · AMD Raphael/Granite Ridge Root Complex [1022:14d8]"
    );
    assert_eq!(board.sensors[0].value, Some(810.));
}

#[test]
fn platform_board_no_dmi_fallback() {
    let t = Tree::new();
    pci(&t, "0000:00:01.0", "0x8086", "0x060400");
    fs::write(
        pci(&t, "0000:00:02.0", "0x8086", "0x060100").join("device"),
        "0x8d47bad",
    )
    .unwrap();
    assert!(t.read().is_empty());
    for (vendor, class, device, title) in [
        ("8086", "060100", "27b8", "Intel ICH7 LPC"),
        ("1002", "060100", "439d", "AMD SB7x0/SB8x0/SB9x0 LPC"),
        ("8086", "060100", "8d47", "Intel C610/X99 LPC"),
        ("8086", "060100", "7a04", "Intel Z790 eSPI"),
        ("1022", "0c0500", "790b", "AMD FCH SMBus"),
        (
            "1022",
            "060000",
            "1480",
            "AMD Starship/Matisse Root Complex",
        ),
        ("8086", "060000", "beef", "Intel host bridge"),
    ] {
        let dir = pci(
            &t,
            "0000:00:00.0",
            &format!("0x{vendor}"),
            &format!("0x{class}"),
        );
        fs::write(dir.join("device"), format!("0x{device}")).unwrap();
        assert_eq!(
            t.read().into_iter().map(|g| g.label).collect::<Vec<_>>(),
            [format!("{title} [{vendor}:{device}]")]
        );
    }
}

#[test]
fn socket_local_pairing_requires_unambiguous_coretemp_devices() {
    let t = Tree::new();
    let cpu = "devices/system/cpu";
    t.put(cpu, &[("present", "0-1")]);
    for n in 0..2 {
        let id = n.to_string();
        t.put(
            &format!("{cpu}/cpu{n}/topology"),
            &[
                ("physical_package_id", &id),
                ("die_id", &id),
                ("core_id", "8"),
            ],
        );
        t.put(
            &format!("{cpu}/cpufreq/policy{n}"),
            &[
                ("affected_cpus", &id),
                ("scaling_cur_freq", &(1500000 + n * 100000).to_string()),
            ],
        );
        t.put(
            &format!("class/hwmon/hwmon{}", 1 - n),
            &[
                ("name", "coretemp"),
                ("temp1_label", &format!("Package id {n}")),
                ("temp1_input", "39000"),
                ("temp2_label", "Core 8"),
                ("temp2_input", &(34000 + n * 1000).to_string()),
            ],
        );
        t.put(
            &format!("class/powercap/intel-rapl:{}", 1 - n),
            &[
                ("name", &format!("package-{n}")),
                ("power_uw", &(40_000_000 + n * 1_000_000).to_string()),
            ],
        );
        t.put(
            &format!("class/powercap/intel-rapl:{}:1", 1 - n),
            &[("name", "dram"), ("power_uw", "4000000")],
        );
    }
    let groups = t.read();
    for n in 0..2 {
        let pkg = groups
            .iter()
            .find(|g| g.id == format!("cpu:package:{n}"))
            .unwrap();
        assert!(pkg.label.contains(&format!("CPU package {n}")));
        let temp = find(pkg, "Core 8");
        let freq = find(pkg, "Core 8 frequency");
        assert_eq!(find(pkg, "Package power").value, Some(40. + f64::from(n)));
        assert_eq!(temp.value, Some(34. + f64::from(n)));
        assert_eq!(freq.value, Some(1500. + 100. * f64::from(n)));
        assert_eq!(freq.core_temp_id.as_ref(), Some(&temp.id));
        assert!(
            groups
                .iter()
                .any(|g| g.id == format!("powercap:intel-rapl:{}:1", 1 - n)
                    && g.detail.contains(&format!("CPU package {n}")))
        );
    }
    t.put("class/hwmon/hwmon0", &[("temp1_label", "Package id 0")]);
    assert!(
        t.read()
            .iter()
            .flat_map(|g| &g.sensors)
            .all(|r| r.core_temp_id.is_none())
    );
}

#[test]
fn health_corsair_rails_and_total_do_not_enter_platform_power() {
    let t = Tree::new();
    t.put(
        "class/powercap/intel-rapl:0",
        &[("name", "package-0"), ("power_uw", "46000000")],
    );
    t.put(
        "class/hwmon/hwmon0",
        &[("name", "amdgpu"), ("power1_input", "15000000")],
    );
    let psu = "class/hwmon/hwmon1";
    t.put(
        psu,
        &[
            ("name", "corsairpsu"),
            ("power1_input", "100500000"),
            ("power1_label", "power total"),
            ("power2_input", "85000000"),
            ("power2_label", "power +12v"),
            ("power3_input", "0"),
            ("power4_input", "0"),
            ("power4_fault", "1"),
            ("in0_input", "230000"),
            ("in0_label", "v_in"),
            ("curr2_input", "7100"),
        ],
    );
    let groups = t.read();
    let g = groups.iter().find(|g| g.kind == "supply").unwrap();
    assert_eq!(g.label, "Corsair PSU");
    for (label, value) in [
        ("PSU total power", Some(100.5)),
        ("+12 V power", Some(85.)),
        ("+5 V power", Some(0.)),
        ("+3.3 V power", None),
        ("AC input voltage", Some(230.)),
        ("+12 V current", Some(7.1)),
    ] {
        assert_eq!(
            g.sensors.iter().find(|r| r.label == label).unwrap().value,
            value
        );
    }
    assert_eq!(
        groups
            .iter()
            .flat_map(|g| &g.sensors)
            .find(|r| r.id == "total/system")
            .unwrap()
            .value,
        Some(61.)
    );
    t.put(&format!("{psu}/power"), &[("runtime_status", "suspended")]);
    assert!(
        t.read()
            .iter()
            .filter(|g| g.kind == "supply")
            .flat_map(|g| &g.sensors)
            .all(|r| r.value.is_none())
    );
}

#[test]
fn acpi_meter_is_not_a_component_or_an_estimate() {
    let t = Tree::new();
    t.put(
        "class/powercap/intel-rapl:0",
        &[("name", "package-0"), ("power_uw", "46000000")],
    );
    t.put(
        "class/hwmon/hwmon0",
        &[("name", "amdgpu"), ("power1_input", "15000000")],
    );
    t.put(
        "class/hwmon/hwmon1",
        &[
            ("name", "power_meter"),
            ("power1_is_battery", "0"),
            ("power1_average", "340000000"),
            ("power1_cap", "560000000"),
        ],
    );
    let system = || {
        t.read()
            .into_iter()
            .filter(|g| g.kind == "system")
            .flat_map(|g| g.sensors)
            .filter(|r| r.kind == Kind::Power)
            .map(|r| (r.label, r.value, r.method))
            .collect::<Vec<_>>()
    };
    let meter = ("ACPI meter power".to_owned(), Some(340.), "driver_avg");
    assert_eq!(system(), vec![meter.clone()]);
    t.put("class/hwmon/hwmon1", &[("power1_is_battery", "1")]);
    assert_eq!(
        system(),
        vec![("Total System Power Draw".into(), Some(61.), "package_gpu")]
    );
    t.put("class/hwmon/hwmon1", &[("power1_is_battery", "0")]);
    t.put(
        "class/powercap/intel-rapl:1",
        &[("name", "psys"), ("power_uw", "98000000")],
    );
    assert_eq!(
        system(),
        vec![
            meter,
            ("Total System Power Draw".into(), Some(98.), "reading")
        ]
    );
}

#[test]
fn reported_frequency_fallback_only_without_policies() {
    let t = Tree::new();
    let path = t.0.path().join("proc");
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("cpuinfo"),
        "processor : 2\ncpu MHz : 2099.125\n\nprocessor : 5\ncpu MHz : nan\n",
    )
    .unwrap();
    assert_eq!(
        find(&t.read()[0], "CPU 2 reported frequency").value,
        Some(2099.125)
    );
    t.put(
        "devices/system/cpu/cpufreq/policy2",
        &[("affected_cpus", "2"), ("scaling_cur_freq", "2000000")],
    );
    let g = t.read();
    assert_eq!(g[0].sensors.len(), 1);
    assert_eq!(g[0].sensors[0].value, Some(2000.));
}

#[test]
fn nouveau_and_intel_gt_hwmon_are_not_new_cards() {
    let t = Tree::new();
    for (i, (chip, vendor)) in [
        ("nouveau", "0x10de"),
        ("i915_gt0", "0x8086"),
        ("xe", "0x8086"),
    ]
    .into_iter()
    .enumerate()
    {
        let dev = pci(&t, &format!("0000:0{i}:00.0"), vendor, "0x030000");
        t.put(
            &format!("class/hwmon/hwmon{i}"),
            &[("name", chip), ("temp1_input", "41000")],
        );
        t.link(&format!("class/hwmon/hwmon{i}/device"), &dev);
    }
    let g = t.read();
    assert_eq!(g.len(), 3);
    assert!(
        g.iter()
            .all(|g| g.kind == "gpu" && g.sensors.len() == 1 && g.sensors[0].value == Some(41.))
    );
}

#[test]
fn platform_gpu_devfreq_is_not_a_pci_device_or_memory_bus() {
    let t = Tree::new();
    for device in ["fde60000.gpu", "dmc"] {
        let parent = t.dir(&format!("devices/platform/{device}"));
        t.put(
            &format!("class/devfreq/{device}"),
            &[("cur_freq", "650000000")],
        );
        t.link(&format!("class/devfreq/{device}/device"), &parent);
    }
    let g = t.read();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].kind, "gpu");
    assert_eq!(g[0].sensors[0].value, Some(650.));
    t.put(
        "class/hwmon/hwmon0",
        &[("name", "panfrost"), ("temp1_input", "42000")],
    );
    t.link(
        "class/hwmon/hwmon0/device",
        &t.dir("devices/platform/fde60000.gpu"),
    );
    let g = t.read();
    assert_eq!(g.len(), 1);
    assert_eq!(
        g[0].sensors.iter().map(|r| r.value).collect::<Vec<_>>(),
        [Some(42.), Some(650.)]
    );
}

#[test]
fn partial_nvidia_response_cannot_undercount() {
    let t = Tree::new();
    for id in ["0000:01:00.0", "0000:02:00.0"] {
        pci(&t, id, "0x10de", "0x030200");
    }
    let mut c = Collector::at(t.0.path());
    c.nvidia_query = Some(|| {
        Some("0000:01:00.0, NVIDIA A, 50, N/A, 40, 35, 25, 440, 1600, 0, 100, 200\n".into())
    });
    assert_eq!(
        find(&c.snapshot().groups[0], "Total GPU Power Draw").value,
        None
    );
}

#[test]
fn inventory_only_is_not_a_wattage() {
    let t = Tree::new();
    pci(&t, "0000:03:00.0", "0x1a03", "0x030000");
    t.put(
        "class/dmi/id",
        &[("board_vendor", "ASRock"), ("board_name", "X870")],
    );
    let mut c = Collector::at(t.0.path());
    c.cpu = "AMD EPYC".into();
    let g = c.snapshot().groups;
    assert_eq!(
        g.iter().map(|g| g.kind).collect::<Vec<_>>(),
        ["cpu", "gpu", "board"]
    );
    assert!(
        g.iter()
            .flat_map(|g| &g.sensors)
            .all(|r| r.value.is_none() && r.id.ends_with("telemetry"))
    );
}

#[test]
fn counter_only_gpu_and_cpu_direct_precedence() {
    let t = Tree::new();
    let gpu = t.put(
        "class/hwmon/hwmon0",
        &[("name", "xe_gt0"), ("energy1_input", "1000000")],
    );
    t.put(
        "class/hwmon/hwmon1",
        &[
            ("name", "amd_energy"),
            ("energy1_input", "1500000"),
            ("energy1_label", "Esocket0"),
        ],
    );
    let mut c = Collector::at(t.0.path());
    let first = c.snapshot().groups;
    assert_eq!(first.len(), 3);
    assert!(
        first
            .iter()
            .flat_map(|g| &g.sensors)
            .all(|r| r.status == "warming")
    );
    std::thread::sleep(std::time::Duration::from_millis(250));
    fs::write(gpu.join("energy1_input"), "14700000").unwrap();
    let g = c.snapshot().groups;
    assert_eq!(g[0].sensors[0].value, Some(0.));
    assert_eq!(g[2].sensors[0].method, "counter");
    assert!(g[2].sensors[0].value.unwrap() > 0.);
    assert_eq!(
        find(&g[1], "Total GPU Power Draw").value,
        g[2].sensors[0].value
    );
    fs::write(gpu.join("power1_average"), "1000000").unwrap();
    let g = c.snapshot().groups;
    for group in &g[1..=2] {
        assert_eq!(group.sensors.len(), 1);
        assert_eq!(group.sensors[0].value, Some(1.));
    }
}

#[test]
fn named_devices_and_thermal_zones() {
    let t = Tree::new();
    for chip in [
        "k8temp",
        "k10temp",
        "zenpower",
        "sbtsi",
        "coretemp",
        "via-cputemp",
        "cpu-thermal",
    ] {
        t.put(
            "class/hwmon/hwmon0",
            &[("name", chip), ("temp1_input", "52500")],
        );
        assert_eq!(t.read()[0].kind, "cpu", "{chip}");
    }
    for chip in [
        "asus_wmi_sensors",
        "asrock",
        "gigabyte_wmi",
        "msi_ec",
        "nct6687",
        "dell_smm",
        "thinkpad",
        "hp_wmi_sensors",
        "f71882fg",
        "w83795",
        "it8628",
        "supermicro",
        "acpitz",
    ] {
        t.put(
            "class/hwmon/hwmon0",
            &[("name", chip), ("temp1_input", "37500")],
        );
        assert_eq!(t.read()[0].kind, "board", "{chip}");
    }
    t.put(
        "class/thermal/thermal_zone0",
        &[("type", "acpitz"), ("temp", "37500")],
    );
    t.put(
        "class/thermal/thermal_zone1",
        &[("type", "x86_pkg_temp"), ("temp", "49000")],
    );
    assert_eq!(
        t.read().iter().map(|g| g.kind).collect::<Vec<_>>(),
        ["cpu", "board"]
    );
}

#[test]
fn headless_nvidia_without_hwmon_or_tools() {
    let t = Tree::new();
    pci(&t, "0000:01:00.0", "0x10de", "0x030200");
    pci(&t, "0000:01:00.1", "0x10de", "0x040300");
    let g = t.read();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].id, "gpu:0000:01:00.0");
    assert!(g[0].label.contains("NVIDIA"));
    assert_eq!(g[0].kind, "gpu");
    assert!(
        g[0].sensors
            .iter()
            .all(|r| r.status == "unavailable" && r.value.is_none())
    );
}

#[test]
fn drm_and_pci_without_hwmon() {
    let t = Tree::new();
    let intel = pci(&t, "0000:00:02.0", "0x8086", "0x030000");
    t.link("class/drm/card1/device", &intel);
    t.put("class/drm/card1", &[("gt_act_freq_mhz", "950")]);
    pci(&t, "0000:0a:00.0", "0x1002", "0x038000");
    t.put(
        "bus/pci/devices/0000:0a:00.0",
        &[
            ("gpu_busy_percent", "93"),
            ("mem_busy_percent", "0"),
            ("mem_info_vram_total", "400"),
            ("mem_info_vram_used", "100"),
        ],
    );
    pci(&t, "0000:0b:00.0", "0x8086", "0x030000");
    t.put(
        "bus/pci/devices/0000:0b:00.0/tile0/gt0/freq0",
        &[("act_freq", "1700"), ("cur_freq", "2100")],
    );
    let groups = t.read();
    assert_eq!(groups.len(), 3);
    assert_eq!(find(&groups[0], "Graphics clock").value, Some(950.));
    assert_eq!(find(&groups[1], "GPU utilization").value, Some(93.));
    assert_eq!(find(&groups[1], "Memory controller load").value, Some(0.));
    assert_eq!(find(&groups[1], "VRAM used").value, Some(25.));
    assert_eq!(find(&groups[2], "Graphics clock").value, Some(1700.));
}

#[test]
fn gpu_memory_amounts_and_active_dpm_levels() {
    let t = Tree::new();
    let d = pci(&t, "0000:03:00.0", "0x1002", "0x030000");
    t.put(
        "bus/pci/devices/0000:03:00.0",
        &[
            ("mem_info_vram_total", "8388608"),
            ("mem_info_vram_used", "1572864"),
            ("mem_info_gtt_total", "4194304"),
            ("mem_info_gtt_used", "0"),
            ("mem_info_vis_vram_total", "1024"),
            ("mem_info_vis_vram_used", "1025"),
            ("pp_dpm_socclk", "0: 480Mhz *\n1: 1200Mhz"),
            ("pp_dpm_fclk", "0: 500Mhz *\n1: 666Mhz *"),
            ("pp_dpm_vclk", "0: 0MHz *"),
            ("pp_dpm_dclk", "0: 4Mhz"),
        ],
    );
    let groups = t.read();
    let g = &groups[0];
    assert_eq!(find(g, "VRAM used").value, Some(18.75));
    assert_eq!(find(g, "SoC clock (DPM)").value, Some(480.));
    assert_eq!(find(g, "Video clock (DPM)").value, Some(0.));
    assert_eq!(find(g, "VRAM allocated").value, Some(1.5));
    assert_eq!(find(g, "GTT allocated").value, Some(0.));
    assert_eq!(g.sensors.len(), 5);
    std::fs::create_dir_all(d.join("power")).unwrap();
    std::fs::write(d.join("power/runtime_status"), "suspended").unwrap();
    assert!(t.read()[0].sensors.iter().all(|s| s.value.is_none()));
}

#[test]
fn thermal_fallback_and_motherboard_labels() {
    let t = Tree::new();
    t.put(
        "class/dmi/id",
        &[
            ("board_vendor", "Default string"),
            ("board_name", "To be filled by O.E.M."),
            ("sys_vendor", "Lenovo"),
            ("product_name", "ThinkPad"),
        ],
    );
    t.put(
        "class/thermal/thermal_zone0",
        &[("type", "cpu-thermal"), ("temp", "48000")],
    );
    t.put(
        "class/thermal/thermal_zone1",
        &[("type", "wifi"), ("temp", "44000")],
    );
    t.put(
        "class/hwmon/hwmon0",
        &[
            ("name", "it8688"),
            ("in1_label", "CPU VCORE"),
            ("in1_input", "1010"),
            ("fan1_label", "CPU fan"),
            ("fan1_input", "810"),
            ("in2_input", "640"),
            ("in3_label", "DDR5 VDD"),
            ("in3_input", "1100"),
        ],
    );
    let g = t.read();
    let b = g.iter().find(|g| g.kind == "board").unwrap();
    assert_eq!(b.label, "Lenovo ThinkPad");
    assert_eq!(b.sensors.len(), 2);
    assert_eq!(find(b, "CPU fan").value, Some(810.));
    assert_eq!(find(b, "in2").method, "raw");
    assert_eq!(
        find(g.iter().find(|g| g.kind == "memory").unwrap(), "DDR5 VDD").value,
        Some(1.1)
    );
    let cpu = |g: Vec<Group>| {
        g.into_iter()
            .filter(|g| g.kind == "cpu")
            .flat_map(|g| g.sensors)
            .filter_map(|r| r.value)
            .collect::<Vec<_>>()
    };
    let readings = cpu(g);
    assert!(readings.contains(&1.01) && readings.contains(&48.) && readings.len() == 2);
    t.put(
        "class/hwmon/hwmon1",
        &[("name", "peci_cputemp"), ("temp1_input", "51000")],
    );
    let readings = cpu(t.read());
    assert!(readings.contains(&51.) && readings.len() == 2);
}

const CSV: &str = "00000001:0A:00.0, NVIDIA RTX A, 60.25, 200, 61, 93, 12, 1600, 8600, 45, 100, 400\n00000000:0A:00.0, NVIDIA RTX A, 50, N/A, 57, 0, [Not Supported], 200, 240, N/A, 5, 0\n";

#[test]
fn server_graphics_identifies_matrox_without_claiming_sensors() {
    let t = Tree::new();
    t.put(
        "bus/pci/devices/0000:0a:00.0",
        &[
            ("vendor", "0x102b"),
            ("device", "0x0534"),
            ("class", "0x030000"),
        ],
    );
    let g = Collector::at(t.0.path()).snapshot().groups;
    assert_eq!(g[0].label, "Matrox G200eR2");
    assert_eq!(g[0].sensors.len(), 1);
    assert_eq!(g[0].sensors[0].kind, Kind::Availability);
}

#[test]
fn nvidia_extra_draw_is_optional_and_bound_to_pci_domain() {
    const PRIMARY: &str = "00000000:42:00.0, NVIDIA GTX, N/A, 120, 29, 7, 0, 200, 405, 30, 40, 4096\n00000001:42:00.0, NVIDIA GTX, 0, 120, 31, 7, 0, 200, 405, 30, 40, 4096\n";
    let t = Tree::new();
    let mut c = Collector::at(t.0.path());
    c.nvidia_query = Some(|| Some(PRIMARY.into()));
    c.nvidia_power_query =
        Some(|| Some("0001:42:00.0, 40, 30\n0000:42:00.0, 12.25, 10.5\n".into()));
    let g = c.snapshot().groups;
    assert_eq!(
        find(&g[1], "GPU power").source,
        "nvidia-smi/power.draw.instant"
    );
    assert_eq!(find(&g[0], "Total GPU Power Draw").value, Some(12.25));
    assert_eq!(find(&g[1], "GPU power limit").value, Some(120.));
    assert_eq!(find(&g[2], "GPU power").value, Some(0.));
    c.nvidia_power_query = Some(|| Some("00000000:42:00.0, N/A, 10.5".into()));
    let g = c.snapshot().groups;
    assert_eq!(find(&g[1], "GPU power").method, "driver_avg");
    assert_eq!(find(&g[0], "Total GPU Power Draw").value, Some(10.5));
    c.nvidia_power_query = Some(|| Some("0000:42:00.0, 1, 2\n".repeat(2)));
    assert_eq!(
        find(&c.snapshot().groups[0], "Total GPU Power Draw").value,
        None
    );
    c.nvidia_power_query = Some(|| panic!("retry too soon"));
    assert_eq!(find(&c.snapshot().groups[1], "GPU power").value, None);
    c.next_power_probe = std::time::Instant::now();
    c.nvidia_query = Some(|| Some(PRIMARY.replace("N/A", "23")));
    c.nvidia_power_query = Some(|| panic!("already has power"));
    assert_eq!(find(&c.snapshot().groups[1], "GPU power").value, Some(23.));
}

#[test]
fn nvidia_pci_identity_units_and_no_double_counting() {
    let t = Tree::new();
    let d = pci(&t, "0000:0a:00.0", "0x10de", "0x030200");
    pci(&t, "0001:0a:00.0", "0x10de", "0x030200");
    t.put(
        "class/hwmon/hwmon1",
        &[
            ("name", "nvidia"),
            ("power1_input", "12500000"),
            ("temp1_input", "49000"),
        ],
    );
    t.link("class/hwmon/hwmon1/device", &d);
    let mut c = Collector::at(t.0.path());
    c.nvidia_query = Some(|| Some(CSV.into()));
    let g = c.snapshot().groups;
    let [summary, g @ ..] = g.as_slice() else {
        panic!("missing graphics summary");
    };
    assert_eq!(summary.kind, "gpu_summary");
    assert_eq!(g.len(), 2);
    assert_eq!(g[0].label, "NVIDIA RTX A");
    assert_eq!(
        g[0].sensors
            .iter()
            .filter(|r| r.kind == Kind::Temperature)
            .map(|r| r.value)
            .collect::<Vec<_>>(),
        [Some(49.)]
    );
    assert_eq!(find(summary, "Total GPU Power Draw").value, Some(72.75));
    assert_eq!(
        g[0].sensors
            .iter()
            .filter(|r| r.kind == Kind::Power)
            .map(|r| r.value)
            .collect::<Vec<_>>(),
        [Some(12.5)]
    );
    assert_eq!(find(&g[1], "GPU power limit").kind, Kind::Limit);
    assert_eq!(find(&g[1], "GPU fan speed").kind, Kind::Percent);
    assert_eq!(find(&g[1], "GPU power").source, "nvidia-smi/power.draw");
    assert_eq!(find(&g[1], "VRAM used").value, Some(25.));
    assert_eq!(find(&g[1], "VRAM allocated").value, Some(100.));
    assert!(!g[0].sensors.iter().any(|s| s.label == "VRAM allocated"));
    assert_eq!(find(&g[1], "GPU utilization").value, Some(93.));
    assert_eq!(find(&g[1], "Memory clock").value, Some(8600.));
    c.nvidia_query = Some(|| Some(CSV.replace("60.25", "N/A")));
    assert_eq!(
        find(&c.snapshot().groups[0], "Total GPU Power Draw").value,
        None
    );
}

#[test]
fn smi_only_malformed_conflicting_and_sleeping() {
    const LINE: &str = "0000:01:00.0, NVIDIA A, 0, N/A, 40, 101, NaN, -1, 0, N/A, 500, 20\n";
    let t = Tree::new();
    let mut c = Collector::at(t.0.path());
    c.nvidia_query = Some(|| Some(LINE.into()));
    let g = c.snapshot().groups;
    assert_eq!(g[0].sensors.len(), 1);
    assert_eq!(find(&g[0], "Total GPU Power Draw").value, Some(0.));
    assert_eq!(g[1].sensors.len(), 2);
    assert_eq!(find(&g[1], "GPU power").value, Some(0.));
    assert_eq!(find(&g[1], "GPU temperature").value, Some(40.));
    c.nvidia_query = Some(|| Some(LINE.repeat(2)));
    assert!(c.snapshot().groups.is_empty());
    c.nvidia_query = Some(|| Some(LINE.replace("0000:", "01000000:")));
    assert!(c.snapshot().groups.is_empty());
    pci(&t, "0000:01:00.0", "0x8086", "0x030000");
    c.nvidia_query = Some(|| Some(LINE.into()));
    assert!(c.snapshot().groups[0].label.contains("Intel"));
    pci(&t, "0000:01:00.0", "0x10de", "0x030200");
    t.put(
        "bus/pci/devices/0000:01:00.0/power",
        &[("runtime_status", "suspended")],
    );
    c.nvidia_query = Some(|| panic!("would wake GPU"));
    assert!(
        c.snapshot().groups[0]
            .sensors
            .iter()
            .all(|r| r.status == "sleeping")
    );
}

#[test]
fn cpu_packages_deduplicate_smt_and_keep_socket_and_cache_geometry() {
    let t = Tree::new();
    t.put(
        "devices/system/cpu",
        &[("online", "0-3,8"), ("present", "0-3,8-9")],
    );
    t.put(
        "../proc",
        &[(
            "cpuinfo",
            concat!(
                "processor : 0\nvendor_id : GenuineIntel\nmodel name : Xeon\ncpu family : 6\n",
                "model : 79\nstepping : 1\nmicrocode : 0xb000040\nflags : sse2 avx avx2 junk\n\n",
                "processor : 8\nvendor_id : AuthenticAMD\nmodel name : Ryzen\nmodel : 97\n"
            ),
        )],
    );
    for n in [0, 1, 2, 3, 8] {
        let root = format!("devices/system/cpu/cpu{n}");
        t.put(
            &format!("{root}/topology"),
            &[
                ("physical_package_id", &(n / 8).to_string()),
                ("die_id", "0"),
                ("core_id", &(n / 2).to_string()),
            ],
        );
        for (index, kind) in ["Data", "Instruction"].into_iter().enumerate() {
            t.put(
                &format!("{root}/cache/index{index}"),
                &[
                    ("type", kind),
                    ("level", "1"),
                    ("size", "32K"),
                    ("ways_of_associativity", "8"),
                    ("coherency_line_size", "64"),
                    ("shared_cpu_list", &format!("{}-{}", n & !1, n | 1)),
                ],
            );
        }
        for (index, level, size, sharing) in [
            (3, "3", "16M", if n == 8 { "8" } else { "0-3" }),
            (4, "2", "2M", "0-3,8"),
            (5, "2", "-1K", "0-3"),
        ] {
            t.put(
                &format!("{root}/cache/index{index}"),
                &[
                    ("type", "Unified"),
                    ("level", level),
                    ("size", size),
                    ("shared_cpu_list", sharing),
                ],
            );
        }
    }
    let snapshot = Collector::at(t.0.path()).snapshot();
    let data = serde_json::to_value(&snapshot).unwrap();
    let first = &data["cpuPackages"][0];
    assert_eq!(first["name"], "Xeon");
    assert_eq!(
        first["features"],
        serde_json::json!(["SSE2", "AVX", "AVX2"])
    );
    assert_eq!(first["microcode"], "0xb000040");
    assert_eq!(first["cores"], 2);
    assert_eq!(first["threads"], 4);
    assert_eq!(
        first["caches"],
        serde_json::json!([
        {"level":1,"type":"Data","count":2,"sizeKiB":32,"ways":8,"lineBytes":64,"sharedThreads":2},
        {"level":1,"type":"Instruction","count":2,"sizeKiB":32,"ways":8,"lineBytes":64,"sharedThreads":2},
        {"level":3,"type":"Unified","count":1,"sizeKiB":16384,"ways":null,"lineBytes":null,"sharedThreads":4}])
    );
    let second = &data["cpuPackages"][1];
    assert_eq!(second["name"], "Ryzen");
    assert!(second["family"].is_null());
    assert_eq!(second["caches"][0]["sharedThreads"], 1);
    let mut model = crate::model::Model::default();
    model.update(snapshot);
    assert!(!crate::display::plain(&model).contains("L1 Data"));
    model.view = crate::model::View::Cpu;
    let plain = crate::display::plain(&model);
    for part in [
        "Socket 0",
        "Socket 1",
        "2 cores",
        "4 threads",
        "microcode 0xb000040",
        "AVX2",
        "L1 Data",
        "2 × 32 KiB",
        "8-way",
        "64 B",
        "16 MiB",
    ] {
        assert!(plain.contains(part), "missing {part}: {plain}");
    }
}

#[test]
fn gpu_inventory_reuses_the_first_resolved_pci_sample() {
    let t = Tree::new();
    pci(&t, "0001:0a:00.0", "0x10de", "0x030200");
    pci(&t, "0000:0a:00.0", "0x1002", "0x030000");
    t.put("bus/pci/devices/0000:0a:00.0", &[("revision", "0xc1")]);
    let mut c = Collector::at(t.0.path());
    c.amd.insert("0x2684:0xc1".into(), "Test Radeon".into());
    c.nvidia_query = Some(|| Some(CSV.into()));
    let info = c.snapshot().hardware;
    assert!(
        info[0]
            .fields
            .contains(&["Product".into(), "Test Radeon".into()])
    );
    assert!(!info[0].fields.iter().any(|f| f[0] == "VRAM"));
    assert!(
        info[1]
            .fields
            .contains(&["Product".into(), "NVIDIA RTX A".into()])
    );
    assert!(info[1].fields.contains(&["VRAM".into(), "400 MiB".into()]));
    c.nvidia_query = None;
    assert_eq!(c.snapshot().hardware[1].fields, info[1].fields);
}
