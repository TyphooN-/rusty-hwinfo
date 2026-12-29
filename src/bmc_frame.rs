//! Wire contract shared by the optional sampler and the passive reader.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

pub const LIMIT: u64 = 65_536;
pub const MAX_ROWS: usize = 256;

pub fn directory() -> PathBuf {
    let uid = rustix::process::geteuid().as_raw();
    PathBuf::from(format!("/run/user/{uid}/hwinfo-bmc"))
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Local,
    Ipmi,
    Redfish,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Metric {
    Power,
    Voltage,
    Current,
    Temperature,
    Fan,
    Percent,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub label: String,
    pub kind: Metric,
    pub value: Option<f64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub version: u8,
    pub sampled_ms: u64,
    pub target: String,
    pub protocol: Protocol,
    pub sensors: Vec<Row>,
}

pub fn identifier(s: &str, max: usize) -> bool {
    s.len() <= max
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

impl Frame {
    pub fn valid(&self) -> bool {
        let mut seen = HashSet::new();
        self.version == 1
            && identifier(&self.target, 32)
            && self.sensors.len() <= MAX_ROWS
            && self.sensors.iter().all(|row| {
                identifier(&row.id, 48)
                    && seen.insert(&row.id)
                    && !row.label.trim().is_empty()
                    && row.label.len() <= 72
                    && row
                        .label
                        .bytes()
                        .all(|b| (32..=126).contains(&b) && !b"<>".contains(&b))
                    && row.value.is_none_or(|v| match row.kind {
                        Metric::Percent => (0.0..=100.0).contains(&v),
                        Metric::Power | Metric::Fan => (0.0..=1e9).contains(&v),
                        _ => v.abs() <= 1e9,
                    })
            })
    }
}
