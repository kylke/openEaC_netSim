// SPDX-License-Identifier: Apache-2.0
//! A Simulation's events as JSON, as the GUI receives them
//! (docs/design/simulation.md, Events): each type with its fields.

use std::time::Duration;

use netsim_core::simulation::{Event, SimState, Timing};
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
    assert_eq!(
        parsed(Event::Timing(Timing {
            late: Duration::from_micros(400),
            skipped: 2
        })),
        json!({"type": "timing", "late_ms": 0.4, "skipped": 2})
    );
}
