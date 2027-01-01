//! Only analog readings. Thresholds, capacities, negotiated limits and discrete
//! status bits do not belong in the sensor history.
use crate::bmc_frame::{MAX_ROWS, Metric, Row, identifier};
use serde_json::Value;

fn push(rows: &mut Vec<Row>, key: &str, name: &str, kind: Metric, value: Option<f64>) {
    if rows.len() > MAX_ROWS
        || !name
            .bytes()
            .all(|b| (32..=126).contains(&b) && !b"<>".contains(&b))
    {
        return;
    }
    let label = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if label.is_empty()
        || label.len() > 72
        || label
            .to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|s| {
                matches!(
                    s,
                    "limit" | "threshold" | "capacity" | "cap" | "setpoint" | "vid"
                )
            })
    {
        return;
    }
    // ipmitool does not escape identifiers or guarantee unique SDR names.
    // Preserve duplicates in provider order rather than folding their readings.
    let base: String = key
        .chars()
        .take(42)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut id = base.clone();
    let mut index = 1;
    while rows.iter().any(|r| r.id == id) {
        index += 1;
        id = format!("{base}.{index}");
    }
    rows.push(Row {
        id,
        label,
        kind,
        value,
    });
}

pub fn ipmi(text: &str) -> Vec<Row> {
    let mut rows = vec![];
    for line in text.lines() {
        let mut fields = line.split(',').map(str::trim);
        let (Some(name), Some(reading), Some(unit), Some(status)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if fields.count() != 6 {
            continue;
        }
        let kind = match unit {
            "Volts" => Metric::Voltage,
            "Amps" => Metric::Current,
            "Watts" => Metric::Power,
            "degrees C" | "degrees F" | "degrees K" => Metric::Temperature,
            "RPM" => Metric::Fan,
            "percent" | "%" => Metric::Percent,
            _ => continue,
        };
        let value = match status {
            "na" | "ns" if reading == "na" => None,
            "ok" | "nc" | "cr" | "nr" | "lnc" | "unc" | "lcr" | "ucr" | "lnr" | "unr" => {
                let Some(x) = reading.parse::<f64>().ok().filter(|v| v.is_finite()) else {
                    continue;
                };
                Some(match unit {
                    "degrees F" => (x - 32.) * 5. / 9.,
                    "degrees K" => x - 273.15,
                    _ => x,
                })
            }
            _ => continue,
        };
        push(&mut rows, &format!("sdr.{name}"), name, kind, value);
    }
    rows
}

fn reading(rows: &mut Vec<Row>, item: &Value, key: &str, field: &str, suffix: &str, kind: Metric) {
    let Some(raw) = item.get(field) else { return };
    let value = match item["Status"]["State"].as_str() {
        Some("Enabled") | None if raw.is_number() || raw.is_null() => raw.as_f64(),
        Some("Enabled") | None => return,
        _ => None,
    };
    redfish_row(rows, item, key, suffix, kind, value);
}

fn redfish_row(
    rows: &mut Vec<Row>,
    item: &Value,
    key: &str,
    suffix: &str,
    kind: Metric,
    value: Option<f64>,
) {
    let Some(name) = item["Name"].as_str().or_else(|| item["Id"].as_str()) else {
        return;
    };
    let member = item["MemberId"]
        .as_str()
        .or_else(|| item["Id"].as_str())
        .unwrap_or(name);
    push(
        rows,
        &format!("{key}.{member}"),
        &format!("{name}{suffix}"),
        kind,
        value,
    );
}

fn sensor(rows: &mut Vec<Row>, item: &Value) {
    let kind = match (item["ReadingType"].as_str(), item["ReadingUnits"].as_str()) {
        (Some("Temperature"), Some("Cel")) => Metric::Temperature,
        (Some("Voltage"), Some("V")) => Metric::Voltage,
        (Some("Current"), Some("A")) => Metric::Current,
        (Some("Power"), Some("W")) => Metric::Power,
        (Some("Rotational"), Some("RPM" | "{rev}/min" | "rev/min")) => Metric::Fan,
        (Some("Humidity" | "Percent"), Some("%")) => Metric::Percent,
        _ => return,
    };
    reading(rows, item, "sensor", "Reading", "", kind);
}

fn items<'a>(doc: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    doc[key].as_array().into_iter().flatten()
}

pub fn redfish(
    chassis: &str,
    individual: bool,
    mut get: impl FnMut(&str) -> Option<Value>,
) -> Option<Vec<Row>> {
    if !identifier(chassis, 128) {
        return None;
    }
    let base = format!("/redfish/v1/Chassis/{chassis}");
    let mut rows = vec![];
    if individual {
        let path = format!("{base}/Sensors");
        let doc = get(&path)?;
        let members = doc["Members"].as_array()?;
        if members.len() > MAX_ROWS || !doc["Members@odata.nextLink"].is_null() {
            return None;
        }
        let prefix = format!("{path}/");
        for member in members {
            if member.get("Reading").is_some() {
                sensor(&mut rows, member);
            } else {
                // Never follow an arbitrary management URL, even on the same host.
                let id = member["@odata.id"].as_str()?.strip_prefix(&prefix)?;
                if !identifier(id, 128) {
                    return None;
                }
                sensor(&mut rows, &get(&format!("{prefix}{id}"))?);
            }
        }
    } else {
        let thermal = get(&format!("{base}/Thermal"))?;
        let power = get(&format!("{base}/Power"))?;
        if !thermal.is_object() && !power.is_object() {
            return None;
        }
        for t in items(&thermal, "Temperatures") {
            reading(
                &mut rows,
                t,
                "temp",
                "ReadingCelsius",
                "",
                Metric::Temperature,
            );
        }
        for f in items(&thermal, "Fans") {
            let kind = match f["ReadingUnits"].as_str() {
                Some("RPM") => Metric::Fan,
                Some("Percent") => Metric::Percent,
                _ => continue,
            };
            reading(&mut rows, f, "fan", "Reading", "", kind);
        }
        for p in items(&power, "PowerControl") {
            reading(
                &mut rows,
                p,
                "power",
                "PowerConsumedWatts",
                "",
                Metric::Power,
            );
        }
        for v in items(&power, "Voltages") {
            reading(&mut rows, v, "volts", "ReadingVolts", "", Metric::Voltage);
        }
        let mut efficiencies = vec![];
        for ps in items(&power, "PowerSupplies") {
            let start = rows.len();
            reading(
                &mut rows,
                ps,
                "input",
                "PowerInputWatts",
                " input",
                Metric::Power,
            );
            reading(
                &mut rows,
                ps,
                "output",
                "PowerOutputWatts",
                " output",
                Metric::Power,
            );
            // Pair only accepted readings from this member, never by name or ID.
            if let [input, output] = &rows[start..] {
                let value = match (input.value, output.value) {
                    (Some(ac), Some(dc)) if ac > 0. && (0.0..=ac).contains(&dc) => {
                        Some(dc / ac * 100.)
                    }
                    _ => None,
                };
                redfish_row(
                    &mut efficiencies,
                    ps,
                    "efficiency",
                    " efficiency (calc)",
                    Metric::Percent,
                    value,
                );
            }
            reading(
                &mut rows,
                ps,
                "line",
                "LineInputVoltage",
                " line",
                Metric::Voltage,
            );
        }
        // Measurements take priority. Do not hide an overflowing raw frame.
        efficiencies.truncate(MAX_ROWS.saturating_sub(rows.len()));
        rows.extend(efficiencies);
    }
    Some(rows)
}
