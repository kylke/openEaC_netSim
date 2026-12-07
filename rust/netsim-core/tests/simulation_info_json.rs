// SPDX-License-Identifier: Apache-2.0
//! A Simulation's info as JSON (docs/design/simulation.md, Events and infos)
//! with more than one of each list: ECUs under test, contributors, buses, and
//! Frames dropped on several buses.

use std::path::PathBuf;
use std::time::Duration;

use netsim_core::simulation::{EcuInfo, EcuState, Failure, FramesSentBy, SimState, SimulationInfo, Timing};
use serde_json::{json, Value};

fn ecu(application: &str, buses: &[&str], dropped: &[(&str, u64)]) -> EcuInfo {
    EcuInfo {
        application: application.into(),
        ecu: application.to_uppercase(),
        manifest: PathBuf::from(format!("/m/{application}.ecu.json")),
        attach: false,
        buses: buses.iter().map(|b| b.to_string()).collect(),
        state: EcuState::Running,
        reason: None,
        failure: None,
        frames_sent_by: Some(FramesSentBy::Ecu),
        ended_mid_run: false,
        dropped: dropped.iter().map(|(b, n)| (b.to_string(), *n)).collect(),
    }
}

#[test]
fn an_info_with_several_of_each_is_valid_json() {
    let mut seat = ecu("seat", &["Body"], &[]);
    (seat.state, seat.failure, seat.reason, seat.frames_sent_by) =
        (EcuState::Failed, Some(Failure::Start), Some("cannot start".into()), None);
    let info = SimulationInfo {
        state: SimState::Running,
        network_name: "DOOR".into(),
        contributors: vec!["oem".into(), "door-supplier".into()],
        buses: vec!["Body".into(), "Chassis".into()],
        rest_of_bus: true,
        ecus: vec![ecu("door", &["Body", "Chassis"], &[("Body", 3), ("Chassis", 0)]), seat],
        timing: Some(Timing {
            late: Duration::from_micros(400),
            skipped: 2,
        }),
    };
    let parsed: Value = serde_json::from_str(&info.to_json()).unwrap_or_else(|e| panic!("{e}: {}", info.to_json()));
    assert_eq!(
        parsed["network"],
        json!({"name": "DOOR", "contributors": ["oem", "door-supplier"], "buses": ["Body", "Chassis"]})
    );
    assert_eq!(parsed["ecus"].as_array().unwrap().len(), 2);
    assert_eq!(parsed["ecus"][0]["buses"], json!(["Body", "Chassis"]));
    assert_eq!(parsed["ecus"][0]["dropped"], json!({"Body": 3, "Chassis": 0}));
    assert_eq!(
        (
            &parsed["ecus"][1]["state"],
            &parsed["ecus"][1]["failure"],
            &parsed["ecus"][1]["frames_sent_by"]
        ),
        (&json!("failed"), &json!("start"), &Value::Null)
    );
    assert_eq!(parsed["timing"], json!({"late_ms": 0.4, "skipped": 2}));
    assert_eq!(parsed["state"], "running");
    assert_eq!(parsed["rest_of_bus"], true);
}
