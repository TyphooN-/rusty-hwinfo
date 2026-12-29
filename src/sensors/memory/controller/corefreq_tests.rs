//! Synthetic channels printed by CoreFreq 2.1.7 -M; whitespace normalized.
use super::*;

const ZEN: &str = "Controller #0 Dual Channel
Bus Rate 0 MHz Bus Speed 0 MHz DDR5 Speed 3200 MT/s
Cha CL RCDr RCDw RP RAS RC RRDs RRDl FAW WTRs WTRl WR clRR clWW
#0 16 18 17 19 38 57 4 7 20 5 11 20 9 10
#1 16 18 17 19 38 57 4 7 20 5 11 20 9 10
CWL RTP RdWr WrRd scWW sdWW ddWW scRR sdRR ddRR drRR drWW drWR drRRD
#0 14 10 5 6 11 12 7 13 14 8 15 16 17 18
#1 14 10 5 6 11 12 7 13 14 8 15 16 17 18
REFI RFC1 RFC2 RFCsb RCPB RPPB BGS:Alt Ban Page CKE CMD GDM ECC
#0 23456 550 362 259 41 22 ON OFF R1W2 12 6 2T ON 0
#1 23456 550 362 259 41 22 ON OFF R1W2 12 6 2T ON 0
MRD:PDA MOD:PDA WRMPR STAG PDM RDDATA WRD WRL RDL XS XP CPDED
#0 8 10 24 25 23 42 0:F:0 9 7 5 34 600 6 5
#1 8 10 24 25 23 42 0:F:0 9 7 5 35 600 6 5";

const INTEL: &str = "Controller #0 Dual Channel
Bus Rate 0 MHz Bus Speed 0 MHz DDR5 Speed 3200 MT/s
Cha CL RCDr RCDw RP RAS RRDs RRDl FAW WR RTPr WTPr CWL CKE CMD
#0 16 18 17 19 38 4 7 20 20 10 12 14 6 2T
#1 16 18 17 19 38 4 7 20 20 10 12 14 6 2T
sgRR dgRR drRR ddRR sgRW dgRW drRW ddRW sgWR dgWR drWR ddWR
#0 5 6 7 8 9 10 11 12 13 14 15 16
#1 5 6 7 8 9 10 11 12 13 14 15 16
sgWW dgWW drWW ddWW REFI RFC XS XP CPDED GEAR ECC
#0 17 18 1 2 123456 550 600 6 5 2 0
#1 17 18 1 2 123456 550 600 6 5 2 0";

const LEGACY: &str = "Controller #0 Dual Channel
Bus Rate 0 MHz Bus Speed 0 MHz DDR2 Speed 3200 MT/s
Cha CL RCD RP RAS RRD RFC WR RTPr WTPr FAW B2B CWL CMD REFI
#0 16 18 19 38 4 550 20 10 12 20 4 14 2T 23456
#1 16 18 19 38 4 550 20 10 12 20 4 14 2T 23456
ddWR drWR srWR ddRW drRW srRW ddRR drRR srRR ddWW drWW srWW CKE ECC
#0 6 14 13 5 12 11 8 10 9 7 16 15 6 0
#1 6 14 13 5 12 11 8 10 9 7 16 15 6 0";

fn report(text: &str) -> Controller {
    corefreq::parse(text, &[]).unwrap_or_default()
}

#[test]
fn all_zen_banks_with_asymmetric_phy_and_read_write_delays_reach_the_display() {
    let c = report(ZEN);
    assert_eq!(c.status, "");
    assert_eq!(c.source, Some("corefreq"));
    assert_eq!(c.kind, Some("DDR5"));
    assert_eq!(c.sets.len(), 2);
    assert_eq!(c.sets[0].channels, ["MC0:0"]);
    assert_eq!(c.sets[1].channels, ["MC0:1"]);
    let t = &c.sets[0].timings;
    assert_eq!(t.len(), 52);
    for (key, value) in [
        ("tRCD_RD", 18),
        ("tRCD_WR", 17),
        ("tRFCsb", 259),
        ("tWRWRSC_DLR", 16),
        ("tRDRDBAN", 1),
        ("tWRWRBAN", 2),
        ("tMRD_PDA", 10),
        ("tPHYRDL", 34),
    ] {
        assert_eq!(t[key], value, "{key}");
    }
    assert_eq!(c.sets[1].timings["tPHYRDL"], 35);
    assert!(c.grade.is_none() && c.scrambling.is_none());
    let inv = Inventory {
        controller: c,
        ..Inventory::default()
    };
    for width in [39, 79, 119] {
        let lines = crate::display::modules(&inv, width);
        let text = lines
            .iter()
            .map(|l| l.text.trim())
            .collect::<Vec<_>>()
            .join(" ");
        for label in [
            "CoreFreq",
            "16-18/17-19-38",
            "GDM=ON",
            "tRFCsb=259",
            "tPHYRDL=35",
            "tWRWRSC_DLR=16",
        ] {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(!text.contains("MR0") && !text.contains("Scrambling"));
    }
}

#[test]
fn legacy_and_intel_banks_preserve_channel_identity_and_long_refresh() {
    let intel = report(INTEL);
    assert_eq!(intel.sets.len(), 1);
    assert_eq!(intel.sets[0].channels, ["MC0:0", "MC0:1"]);
    let t = &intel.sets[0].timings;
    assert_eq!((t.len(), t["tWRRD_DG"], t["tREFI"]), (35, 14, 123456));
    let c = report(&format!(
        "{LEGACY}\n{}",
        LEGACY.replace("Controller #0", "Controller #1")
    ));
    assert_eq!(c.kind, Some("DDR2"));
    assert_eq!(c.sets[0].channels, ["MC0:0", "MC0:1", "MC1:0", "MC1:1"]);
    assert_eq!(c.sets[0].timings["tWRRDSR"], 13);
    assert_eq!(c.sets[0].timings.len(), 27);
    let ddr4 = report(&ZEN.replace("DDR5", "DDR4").replace("RFCsb", "RFC4"));
    assert_eq!(ddr4.sets[0].timings["tRFC4"], 259);
    assert!(!ddr4.sets[0].timings.contains_key("tRFCsb"));
}

#[test]
fn reject_unknown_layout_partial_bank_and_unsafe_values() {
    for bad in [
        ZEN.replace("RFCsb", "RFC4"),
        ZEN.replace("RCDr RCDw", "RCDw RCDr"),
        format!("{ZEN}\n{ZEN}"),
        ZEN.replace("#1 14", "#0 14"),
        ZEN.replace("#1 14", "#1 14 14"),
        ZEN.rsplit_once('\n').unwrap().0.to_owned(),
        ZEN.replace("23456", "-1"),
        ZEN.replace("2T", "7T"),
        INTEL.replace("123456", "4294967295"),
        LEGACY.replace("DDR2", "DRAM"),
    ] {
        assert!(report(&bad).sets.is_empty(), "{bad}");
    }
    let modules = firmware("MEMORY_DEVICE_0_SIZE=4294967296\nMEMORY_DEVICE_0_TYPE=DDR4\n").modules;
    assert_eq!(modules.len(), 1);
    assert!(corefreq::parse(ZEN, &modules).is_none());
    let partial = report(&ZEN.replace("#1 16", "#1 0").replace(" 23 42 ", " 0 42 "));
    assert_eq!(partial.undecoded, 1);
    assert!(!partial.sets[0].timings.contains_key("tWRMPR"));
}

#[test]
fn one_layout_per_report_and_ignore_geometry_rows() {
    let text = format!(
        "Chipset [  0]\n{}\n DIMM Geometry for channel #0\n Slot Bank Rank Rows Columns Memory Size (MB)\n #0 8 1 16 10 8192",
        ZEN.replace("DDR5", "LPDDR5")
    );
    assert_eq!(report(&text).sets[1].timings["tPHYRDL"], 35);
    for bad in [
        format!("{ZEN}\n{}", INTEL.replace("Controller #0", "Controller #1")),
        ZEN.replace("Dual Channel", "Dual"),
        ZEN.replace("Bus Rate", "Error"),
        ZEN.replace("Speed 3200", "Speed 3200 DDR4 Speed 3200"),
    ] {
        assert!(report(&bad).sets.is_empty());
    }
}

#[test]
fn twelve_channels_use_fixed_width_refresh() {
    let mut lines = vec![];
    for line in ZEN.lines() {
        if let Some(row) = line.strip_prefix("#0 ") {
            for ch in 0..12 {
                let sep = if ch >= 10 && row.starts_with("23456") {
                    ""
                } else {
                    " "
                };
                lines.push(format!("#{ch}{sep}{row}"));
            }
        } else if !line.starts_with("#1 ") {
            lines.push(line.replace("Dual Channel", "Twelve Channel"));
        }
    }
    let c = report(&lines.join("\n"));
    assert_eq!(c.sets.len(), 1);
    assert_eq!(c.sets[0].channels.len(), 12);
    assert_eq!(c.sets[0].channels[11], "MC0:11");
    assert_eq!(c.sets[0].timings["tREFI"], 23456);
}
