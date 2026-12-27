// SPDX-License-Identifier: Apache-2.0
//! What a Simulation says, as JSON (docs/design/simulation.md, Events and
//! infos): its events, as the GUI receives them, and its info.

use std::path::PathBuf;

use netsim_core::simulation::{EcuInfo, EcuState, Event, Failure, FramesSentBy, SimState, SimulationInfo};
use serde_json::{json, Value};

fn parsed(event: Event) -> Value {
    let text = event.to_json();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

#[test]
fn each_event_carries_its_type_and_fields() {
    assert_eq!(
        parsed(Event::Simulation(SimState::Running)),
        json!({"type": "simulation", "state": "running"})
    );
    assert_eq!(
        parsed(Event::Console {
            application: "door".into(),
            line: "LockRequest 1".into()
        }),
        json!({"type": "console", "application": "door", "line": "LockRequest 1"})
    );
    assert_eq!(
        parsed(Event::Note {
            application: Some("door".into()),
            text: "door: started".into()
        }),
        json!({"type": "note", "application": "door", "text": "door: started"})
    );
    assert_eq!(
        parsed(Event::Note {
            application: None,
            text: "network DOOR".into()
        }),
        json!({"type": "note", "application": null, "text": "network DOOR"})
    );
    assert_eq!(parsed(Event::Lagged(3)), json!({"type": "lagged", "count": 3}));
}

fn ecu(application: &str, buses: &[&str]) -> EcuInfo {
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
    }
}

#[test]
fn an_info_with_several_of_each_is_valid_json() {
    let mut seat = ecu("seat", &["Body"]);
    (seat.state, seat.failure, seat.reason, seat.frames_sent_by) =
        (EcuState::Failed, Some(Failure::Start), Some("cannot start".into()), None);
    let info = SimulationInfo {
        state: SimState::Running,
        network_name: "DOOR".into(),
        contributors: vec!["oem".into(), "door-supplier".into()],
        buses: vec!["Body".into(), "Chassis".into()],
        rest_of_bus: true,
        ecus: vec![ecu("door", &["Body", "Chassis"]), seat],
    };
    let parsed: Value = serde_json::from_str(&info.to_json()).unwrap_or_else(|e| panic!("{e}: {}", info.to_json()));
    assert_eq!(
        parsed["network"],
        json!({"name": "DOOR", "contributors": ["oem", "door-supplier"], "buses": ["Body", "Chassis"]})
    );
    assert_eq!(parsed["ecus"].as_array().unwrap().len(), 2);
    assert_eq!(parsed["ecus"][0]["buses"], json!(["Body", "Chassis"]));
    assert_eq!(
        (
            &parsed["ecus"][1]["state"],
            &parsed["ecus"][1]["failure"],
            &parsed["ecus"][1]["frames_sent_by"]
        ),
        (&json!("failed"), &json!("start"), &Value::Null)
    );
    assert_eq!(parsed["state"], "running");
    assert_eq!(parsed["rest_of_bus"], true);
}
