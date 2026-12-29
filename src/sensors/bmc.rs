//! No device access or network activity: only the current user's fresh publication.
use super::{Group, Kind, Sensor, service};
use crate::bmc_frame::{self, Frame, Metric, Protocol};
use std::path::Path;

pub(super) fn collect(root: &Path) -> Option<Group> {
    let dir = if root == Path::new("/sys") {
        bmc_frame::directory()
    } else {
        root.parent()?.join("run/hwinfo-bmc")
    };
    let bytes = service::read_private(&dir)?;
    if !bytes.is_ascii() {
        return None;
    }
    // Require objects (not Serde positional structs) with explicit null for a
    // missing value. Decode the original bytes to catch duplicate keys.
    let shape: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if !shape
        .get("sensors")?
        .as_array()?
        .iter()
        .all(|s| s.get("value").is_some())
    {
        return None;
    }
    let frame: Frame = serde_json::from_slice(&bytes).ok()?;
    if !service::fresh(frame.version, frame.sampled_ms, service::now_ms(), 120_000)
        || !frame.valid()
    {
        return None;
    }
    let (tag, name) = match frame.protocol {
        Protocol::Local => ("local", "Local IPMI"),
        Protocol::Ipmi => ("ipmi", "IPMI 2.0"),
        Protocol::Redfish => ("redfish", "Redfish"),
    };
    let mut group = Group::new(
        format!("bmc:{tag}:{}", frame.target),
        "bmc",
        &format!("BMC · {} · {name}", frame.target),
        "Management controller",
    );
    for row in frame.sensors {
        let kind = match row.kind {
            Metric::Power => Kind::Power,
            Metric::Voltage => Kind::Voltage,
            Metric::Current => Kind::Current,
            Metric::Temperature => Kind::Temperature,
            Metric::Fan => Kind::Fan,
            Metric::Percent => Kind::Percent,
        };
        let source = format!("{name} / {}", row.id);
        group.sensors.push(Sensor::new(
            row.id,
            &row.label,
            kind,
            row.value.ok_or("unavailable"),
            "bmc",
            &source,
        ));
    }
    if group.sensors.is_empty() {
        group.sensors.push(Sensor::new(
            "bmc/telemetry",
            "BMC telemetry",
            Kind::Availability,
            Err("unavailable"),
            "bmc",
            name,
        ));
    }
    for row in &mut group.sensors {
        row.sample_ms = Some(frame.sampled_ms);
    }
    Some(group)
}
