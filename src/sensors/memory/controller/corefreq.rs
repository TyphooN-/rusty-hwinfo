//! CoreFreq x86_64 `-M` in the C locale. Match complete headings, not just
//! column positions. `-j` omits most Zen timings and names union members
//! as DDR3 even when the controller is not DDR3.
use super::*;

const ZEN: &[(&str, &str)] = &[
    (
        "Cha CL RCDr RCDw RP RAS RC RRDs RRDl FAW WTRs WTRl WR clRR clWW",
        "CL tRCD_RD tRCD_WR tRP tRAS tRC tRRD_S tRRD_L tFAW tWTR_S tWTR_L tWR tRDRDSCL tWRWRSCL",
    ),
    (
        "CWL RTP RdWr WrRd scWW sdWW ddWW scRR sdRR ddRR drRR drWW drWR drRRD",
        "tCWL tRTP tRDWR tWRRD tWRWRSC tWRWRSD tWRWRDD tRDRDSC tRDRDSD tRDRDDD tRDRDSC_DLR tWRWRSC_DLR tWRRDSC_DLR tRRD_DLR",
    ),
    (
        "REFI RFC1 RFC2 RFCsb RCPB RPPB BGS:Alt Ban Page CKE CMD GDM ECC",
        "tREFI tRFC1 tRFC2 tRFCsb tRCPB tRPPB BGS BGS_ALT Ban tRCPage tCKE CR GDM ECC",
    ),
    (
        "MRD:PDA MOD:PDA WRMPR STAG PDM RDDATA WRD WRL RDL XS XP CPDED",
        "tMRD tMRD_PDA tMOD tMOD_PDA tWRMPR tSTAG PDM tRDDATA tPHYWRD tPHYWRL tPHYRDL tXS tXP tCPDED",
    ),
];
const INTEL: &[(&str, &str)] = &[
    (
        "Cha CL RCDr RCDw RP RAS RRDs RRDl FAW WR RTPr WTPr CWL CKE CMD",
        "CL tRCD_RD tRCD_WR tRP tRAS tRRD_S tRRD_L tFAW tWR tRTPr tWTPr tCWL tCKE CR",
    ),
    (
        "sgRR dgRR drRR ddRR sgRW dgRW drRW ddRW sgWR dgWR drWR ddWR",
        "tRDRD_SG tRDRD_DG tRDRD_DR tRDRD_DD tRDWR_SG tRDWR_DG tRDWR_DR tRDWR_DD tWRRD_SG tWRRD_DG tWRRD_DR tWRRD_DD",
    ),
    (
        "sgWW dgWW drWW ddWW REFI RFC XS XP CPDED GEAR ECC",
        "tWRWR_SG tWRWR_DG tWRWR_DR tWRWR_DD tREFI tRFC tXS tXP tCPDED Gear ECC",
    ),
];
const LEGACY: &[(&str, &str)] = &[
    (
        "Cha CL RCD RP RAS RRD RFC WR RTPr WTPr FAW B2B CWL CMD REFI",
        "CL tRCD tRP tRAS tRRD tRFC tWR tRTPr tWTPr tFAW B2B tCWL CR tREFI",
    ),
    (
        "ddWR drWR srWR ddRW drRW srRW ddRR drRR srRR ddWW drWW srWW CKE ECC",
        "tWRRDDD tWRRDDR tWRRDSR tRDWRDD tRDWRDR tRDWRSR tRDRDDD tRDRDDR tRDRDSR tWRWRDD tWRWRDR tWRWRSR tCKE ECC",
    ),
];

type Modes = BTreeMap<&'static str, String>;

fn cell(t: &mut Timings, modes: &mut Modes, key: &'static str, value: &str) -> Option<()> {
    match key {
        "GDM" | "BGS" | "BGS_ALT" => {
            if !matches!(value, "ON" | "OFF") {
                return None;
            }
            modes.insert(key, value.into());
        }
        "PDM" => {
            if !re!(r"^(?:[0-9]|1[0-5]):[FP]:[01]$").is_match(value) {
                return None;
            }
            modes.insert(key, value.into());
        }
        "Ban" => {
            let ban = re!(r"^R([0-9])W([0-9])$").captures(value)?;
            t.insert("tRDRDBAN", ban[1].parse().ok()?);
            t.insert("tWRWRBAN", ban[2].parse().ok()?);
        }
        "Gear" => match value {
            "0" => {}
            "1" | "2" | "4" => {
                modes.insert(key, value.into());
            }
            _ => return None,
        },
        _ => {
            let value = if key == "CR" {
                if !matches!(value, "0T" | "1T" | "2T" | "3T") {
                    return None;
                }
                value.strip_suffix('T')?
            } else {
                value
            };
            if value.len() > 7 || !value.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let n: u32 = value.parse().ok()?;
            if n > if key == "tREFI" { 1_048_575 } else { 65535 } {
                return None;
            }
            // Unreported timings default to zero. ECC is not a timing.
            if n > 0 && key != "ECC" {
                t.insert(key, n);
            }
        }
    }
    Some(())
}

fn channel_count(name: &str) -> Option<usize> {
    Some(match name {
        "Single" => 1,
        "Dual" => 2,
        "Triple" => 3,
        "Quad" => 4,
        "Six" => 6,
        "Eight" => 8,
        "Twelve" => 12,
        _ => return None,
    })
}

pub(super) fn parse(report: &str, modules: &[Module]) -> Option<Controller> {
    if report.len() > 65_536 || !report.is_ascii() || report.contains('\0') {
        return None;
    }
    let lines: Vec<_> = report
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.split_ascii_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    let mut result = Controller {
        source: Some("corefreq"),
        status: "",
        ..Controller::default()
    };
    let mut total = 0;
    let mut layout = None;
    for (mc, (index, head)) in lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("Controller #"))
        .enumerate()
    {
        let mut words = head.split_whitespace();
        if mc >= 64 || words.nth(1)? != format!("#{mc}") {
            return None;
        }
        let label = words.next()?;
        if label == "Undefined"
            && lines
                .get(index + 1)
                .is_none_or(|l| l.starts_with("Controller #"))
        {
            continue;
        }
        if words.next()? != "Channel" || words.next().is_some() {
            return None;
        }
        let count = channel_count(label)?;
        total += count;
        let version = re!(r"^Bus Rate ?[0-9]+(?: (?:MHz|MT/s|MB/s))? Bus Speed ?[0-9]+(?: (?:MHz|MT/s|MB/s))? (?:REG )?((?:LP)?DDR[2-5]) Speed ?[0-9]+(?: (?:MHz|MT/s|MB/s))?$").captures(lines.get(index+1)?)?;
        let kind = KINDS.into_iter().find(|&k| k == &version[1])?;
        if total > 64
            || result.kind.is_some_and(|k| k != kind)
            || !memory_type_matches(kind, modules)
        {
            return None;
        }
        result.kind = Some(kind);
        let mut i = index + 2;
        let legacy = kind.ends_with(['2', '3']);
        let banks = if legacy {
            LEGACY
        } else if lines.get(i)? == ZEN[0].0 {
            ZEN
        } else {
            INTEL
        };
        if layout
            .replace(banks)
            .is_some_and(|previous| previous != banks)
        {
            return None;
        }
        let mut rows: Vec<_> = (0..count).map(|_| (Timings::new(), Modes::new())).collect();
        for &(header, columns) in banks {
            let expected = if kind.ends_with('4') && header.contains("RFCsb") {
                "REFI RFC1 RFC2 RFC4 RCPB RPPB BGS:Alt Ban Page CKE CMD GDM ECC"
            } else {
                header
            };
            if lines.get(i)? != expected {
                return None;
            }
            i += 1;
            for (ch, (t, modes)) in rows.iter_mut().enumerate() {
                // #%-2u%5u: channels 10/11 can touch a full-width Zen tREFI.
                let row = lines.get(i)?.strip_prefix(&format!("#{ch}"))?;
                if !row.starts_with(' ')
                    && !(ch >= 10
                        && columns.starts_with("tREFI ")
                        && re!(r"^[0-9]{5,7} ").is_match(row))
                {
                    return None;
                }
                let mut fields = row.split_whitespace();
                for key in columns.split_whitespace() {
                    let key = if key == "tRFCsb" && kind.ends_with('4') {
                        "tRFC4"
                    } else {
                        key
                    };
                    cell(t, modes, key, fields.next()?)?;
                }
                if fields.next().is_some() {
                    return None;
                }
                i += 1;
            }
        }
        if lines
            .get(i)
            .is_some_and(|l| !l.starts_with("DIMM Geometry ") && !l.starts_with("Controller #"))
        {
            return None;
        }
        for (ch, (timings, modes)) in rows.into_iter().enumerate() {
            let rcd = if legacy { "tRCD" } else { "tRCD_RD" };
            if !["CL", rcd, "tRP", "tRAS"]
                .iter()
                .all(|k| matches!(timings.get(k), Some(1..=1023)))
            {
                result.undecoded += 1;
                continue;
            }
            result.group_channel(format!("MC{mc}:{ch}"), timings, modes);
        }
    }
    (!result.sets.is_empty()).then_some(result)
}
