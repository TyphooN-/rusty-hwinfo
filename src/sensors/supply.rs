use super::*;
use Kind::*;
use std::collections::HashSet;

pub(super) fn collect(root: &Path) -> (Vec<Group>, HashSet<PathBuf>) {
    let mut paths = HashSet::new();
    let mut groups = vec![];
    for entry in entries(root.join("class/power_supply")) {
        let Some(p) = resolve(&entry, root) else {
            continue;
        };
        if !paths.insert(p.clone()) {
            continue;
        }
        let key = name(&entry);
        let ty = text(p.join("type"));
        if ty.is_empty() || number(p.join("present")) == Ok(0) {
            continue;
        }
        let battery = ty == "Battery";
        let usb = key.starts_with("ucsi-source-psy-") || key.starts_with("ucsi-sink-psy-");
        let offline = !battery && number(p.join("online")) == Ok(0);
        let state = if battery {
            text(p.join("status"))
        } else if offline {
            "Offline".into()
        } else {
            String::new()
        };
        let model = text(p.join("model_name"));
        let title = if usb { "USB-C port" } else { &ty };
        let model = if model.is_empty() { key } else { &model };
        let detail = if state.is_empty() {
            "power_supply".into()
        } else {
            format!("power_supply · {state}")
        };
        let mut g = Group::new(
            format!("supply:{key}"),
            "supply",
            &format!("{title} · {model}"),
            &detail,
        );
        let rate = "Battery power (rate)";
        for (file, kind, label, div) in [
            ("voltage_now", Voltage, "Voltage", 1e6),
            ("current_now", Current, "Current", 1e6),
            (
                "power_now",
                Power,
                if battery { rate } else { "Power" },
                1e6,
            ),
            ("capacity", Percent, "Charge level", 1.),
            ("temp", Temperature, "Temperature", 10.),
        ] {
            if (usb && !matches!(kind, Voltage | Current)) || !p.join(file).is_file() {
                continue;
            }
            let value = if offline {
                Err("offline")
            } else {
                number(p.join(file)).map(|v| v as f64 / div)
            };
            let value = if battery && kind == Power {
                value.map(f64::abs)
            } else {
                value
            };
            let label = if usb {
                format!("Negotiated {}", label.to_lowercase())
            } else {
                label.to_owned()
            };
            g.sensors.push(Sensor::new(
                file,
                &label,
                kind,
                value,
                if usb { "contract" } else { "reading" },
                &format!("power_supply/{file}"),
            ));
        }
        let get = |k| g.sensors.iter().find(|s| s.kind == k).and_then(|s| s.value);
        if battery
            && !usb
            && !g.sensors.iter().any(|s| s.kind == Power)
            && let (Some(v), Some(a)) = (get(Voltage), get(Current))
            && v > 0.0
        {
            g.sensors.push(Sensor::new(
                "rate",
                rate,
                Power,
                Ok((v * a).abs()),
                "estimated",
                "power_supply/voltage_now × current_now",
            ));
        }
        if !g.sensors.is_empty() {
            groups.push(g);
        }
    }
    (groups, paths)
}
