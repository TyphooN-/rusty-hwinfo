use super::*;
use crate::bmc_frame::{Metric, Row};
use serde_json::json;
use std::os::unix::fs::{PermissionsExt, symlink};

fn observed(rows: Vec<Row>) -> Value {
    serde_json::to_value(rows).unwrap()
}

#[test]
fn ipmi_analog_columns_not_discrete_state_or_thresholds() {
    let data = "CPU Temp,45.000,degrees C,ok,na,na,na,80.000,90.000,100.000\n\
                FAN1,0.000,RPM,cr,na,na,500,na,na,na\n\
                PS1,na,Watts,na,na,na,na,na,na,na\n\
                Intrusion,0x1,discrete,0x0100,na,na,na,na,na,na\n\
                CPU Temp,42.000,degrees C,ok,na,na,na,na,na,na\n\
                +12V,12.125,Volts,ok,na,na,na,na,na,na\n\
                PSU,1.250,Amps,ok,na,na,na,na,na,na\n\
                Intake,68.000,degrees F,ok,na,na,na,na,na,na\n\
                Missing,na,RPM,na,na,na,na,2500,2700,3000\n\
                Bad,5,VA,ok,1,2,3,4,5,6\n\
                Limit,12,Watts,ok,0,1,2,3,4,5\n\
                Fake,7,fan,ok\n";
    let rows = ipmi(data);
    assert_eq!(rows.len(), 8);
    assert_ne!(rows[0].id, rows[3].id);
    let data = observed(rows);
    for (i, (kind, value)) in [
        ("temperature", json!(45.0)),
        ("fan", json!(0.0)),
        ("power", Value::Null),
        ("temperature", json!(42.0)),
        ("voltage", json!(12.125)),
        ("current", json!(1.25)),
        ("temperature", json!(20.0)),
        ("fan", Value::Null),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(data[i]["kind"], kind);
        assert_eq!(data[i]["value"], value);
    }
    assert!(ipmi("Fake,0xFF,RPM,ok,n,n,n,n,n,n\nFake,NaN,Watts,ok,n,n,n,n,n,n").is_empty());
}

#[test]
fn idrac_legacy_thermal_and_power_use_measured_values_only() {
    let mut calls = vec![];
    let data = redfish("System.Embedded.1", false, |path| {
        calls.push(path.to_owned());
        match path {
            "/redfish/v1/Chassis/System.Embedded.1/Thermal" => Some(json!({
                "Temperatures":[{"Name":"Inlet","MemberId":"0","ReadingCelsius":28.5},
                    {"Name":"CPU 2","MemberId":"1","ReadingCelsius":0,"Status":{"State":"Absent"}}],
                "Fans":[{"Name":"Fan 1","MemberId":"0","Reading":4000,"ReadingUnits":"RPM"},
                    {"Name":"Fan 2","MemberId":"1","Reading":39,"ReadingUnits":"Percent"}]})),
            "/redfish/v1/Chassis/System.Embedded.1/Power" => Some(json!({
                "PowerControl":[{"Name":"Chassis","PowerConsumedWatts":132.5,"PowerCapacityWatts":1000,
                    "PowerLimit":{"LimitInWatts":500}}],"Voltages":[{"Name":"Vcore","ReadingVolts":1.025}],
                "PowerSupplies":[{"Name":"PS 1","PowerInputWatts":150,"PowerOutputWatts":129,"LineInputVoltage":230},
                    {"Name":"PS 2","PowerCapacityWatts":750}]})),
            _ => panic!("unexpected GET"),
        }
    });
    assert_eq!(calls.len(), 2);
    let rows = observed(data.unwrap());
    let pairs: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| json!([r["kind"], r["value"]]))
        .collect();
    assert_eq!(
        json!(pairs),
        json!([
            ["temperature", 28.5],
            ["temperature", null],
            ["fan", 4000.0],
            ["percent", 39.0],
            ["power", 132.5],
            ["voltage", 1.025],
            ["power", 150.0],
            ["power", 129.0],
            ["voltage", 230.0],
            ["percent", 86.0]
        ])
    );
    assert_ne!(rows[6]["label"], rows[7]["label"]);
    assert_eq!(rows[9]["label"], "PS 1 efficiency (calc)");
}

#[test]
fn redfish_efficiency_pairs_only_watts_from_one_supply() {
    let power = json!({"PowerSupplies":[
        {"Name":"PSU","MemberId":"A","PowerInputWatts":200,"PowerOutputWatts":175},
        {"Name":"PSU","MemberId":"B","PowerInputWatts":30,"PowerOutputWatts":0},
        {"Name":"PSU","MemberId":"C","PowerInputWatts":0,"PowerOutputWatts":0},
        {"Name":"PSU","MemberId":"D","PowerInputWatts":20,"PowerOutputWatts":21},
        {"Name":"PSU","MemberId":"E","PowerInputWatts":80,"PowerOutputWatts":null},
        {"Name":"PSU","MemberId":"F","PowerInputWatts":40,"PowerOutputWatts":35,"Status":{"State":"Disabled"}},
        {"Name":"PSU","MemberId":"G","PowerInputWatts":200,"PowerCapacityWatts":750,"EfficiencyPercent":95},
        {"Name":"PSU","MemberId":"H","PowerOutputWatts":180},
        {"Name":"PSU","MemberId":"I","PowerInputWatts":"200","PowerOutputWatts":150}
    ]});
    let rows = redfish("1", false, |p| {
        Some(if p.ends_with("/Power") {
            power.clone()
        } else {
            json!({})
        })
    })
    .unwrap();
    let pairs: Vec<_> = rows
        .iter()
        .filter(|r| matches!(r.kind, Metric::Percent))
        .map(|r| (r.id.as_str(), r.value))
        .collect();
    assert_eq!(
        pairs,
        [
            ("efficiency.A", Some(87.5)),
            ("efficiency.B", Some(0.0)),
            ("efficiency.C", None),
            ("efficiency.D", None),
            ("efficiency.E", None),
            ("efficiency.F", None),
        ]
    );
    assert!(
        rows.iter()
            .any(|r| r.id == "output.D" && r.value == Some(21.))
    );
}

#[test]
fn redfish_efficiency_uses_only_spare_rows_after_measured_watts() {
    let mut supplies = vec![
        json!({"Name":"PSU","PowerInputWatts":50,"PowerOutputWatts":50}),
        json!({"Name":"PSU","PowerInputWatts":200,"PowerOutputWatts":180}),
    ];
    let sample =
        |psus: &[Value]| redfish("1", false, |_| Some(json!({"PowerSupplies":psus}))).unwrap();
    let rows = sample(&supplies);
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[4].id, "efficiency.PSU");
    assert_eq!(rows[4].value, Some(100.));
    assert_eq!(rows[5].id, "efficiency.PSU.2");
    assert_eq!(rows[5].value, Some(90.));

    supplies.extend((0..253).map(|i| json!({"Name": format!("Extra{i}"),"PowerInputWatts":10})));
    for extra in [251, 252] {
        let rows = sample(&supplies[..2 + extra]);
        assert_eq!(rows.len(), 256);
        assert_eq!(rows[3 + extra].value, Some(10.));
        assert_eq!(rows[255].id.starts_with("efficiency."), extra == 251);
    }
    assert_eq!(sample(&supplies).len(), 257); // Raw overflow must still fail publication.
}

#[test]
fn supermicro_sensors_are_typed_and_links_stay_below_chassis() {
    let rows = redfish("1", true, |path| match path {
        "/redfish/v1/Chassis/1/Sensors" => Some(json!({"Members":[
            {"@odata.id":"/redfish/v1/Chassis/1/Sensors/20"},
            {"Id":"22","Name":"System","ReadingType":"Temperature","ReadingUnits":"Cel","Reading":32},
            {"Id":"23","Name":"Mismatch","ReadingType":"Current","ReadingUnits":"V","Reading":1},
            {"Id":"24","Name":"Missing","ReadingType":"Power","ReadingUnits":"W","Reading":null},
            {"Id":"25","Name":"Fan","ReadingType":"Rotational","ReadingUnits":"RPM","Reading":0},
            {"Id":"26","Name":"Bad","ReadingType":"Power","ReadingUnits":"W","Reading":"N/A"}
        ]})),
        "/redfish/v1/Chassis/1/Sensors/20" => Some(json!({"Id":"20","Name":"VRM","ReadingType":"Current","ReadingUnits":"A","Reading":5.5})),
        _ => panic!("unexpected GET"),
    }).unwrap();
    let rows = observed(rows);
    assert_eq!(rows.as_array().unwrap().len(), 4);
    assert_eq!(rows[0]["value"], 5.5);
    assert_eq!(rows[1]["kind"], "temperature");
    assert!(rows[2]["value"].is_null());
    assert_eq!(rows[3]["value"], 0.0);
    for bad in [
        "https://other.invalid/",
        "/redfish/v1/Chassis/10/Sensors/20",
        "/redfish/v1/Chassis/1/Sensors/..",
        "/redfish/v1/Chassis/1/Sensors/%2e",
        "/redfish/v1/Chassis/1/Sensors/20?foo",
    ] {
        let mut calls = 0;
        let out = redfish("1", true, |_| {
            calls += 1;
            Some(json!({"Members":[{"@odata.id":bad}]}))
        });
        assert!(out.is_none());
        assert_eq!(calls, 1);
    }
}

#[test]
fn publishes_only_private_bounded_complete_samples() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("hwinfo-bmc");
    let mut data = Frame {
        version: 1,
        sampled_ms: 1234,
        target: "board".into(),
        protocol: Protocol::Ipmi,
        sensors: vec![Row {
            id: "a".into(),
            label: "Inlet".into(),
            kind: Metric::Temperature,
            value: Some(30.25),
        }],
    };
    assert!(publish(&dir, &data).is_some());
    let path = dir.join("sensors.json");
    let saved = fs::read(&path).unwrap();
    assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        serde_json::from_slice::<Value>(&saved).unwrap()["sensors"][0]["value"],
        30.25
    );
    data.sensors[0].value = Some(f64::INFINITY);
    assert!(publish(&dir, &data).is_none());
    assert_eq!(saved, fs::read(&path).unwrap());
    data.sensors.clear();
    assert!(publish(&dir, &data).is_some());
    let redirect = tmp.path().join("redirect");
    symlink(&dir, &redirect).unwrap();
    assert!(publish(&redirect, &data).is_none());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(publish(&dir, &data).is_none());
}
