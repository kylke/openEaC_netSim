// SPDX-License-Identifier: Apache-2.0
//! Starting an ECU under test from its command first notes "starting
//! <command>" (docs/design/simulation.md, An ECU started from its command),
//! as the command line shows it (`netsim: door: starting …/door-run`).

mod common;

use std::time::{Duration, Instant};

use common::{change_json, door_star, needs_openeac, write_manifest, TempDir};
use netsim_core::simulation::{Event, SetupEcu, SimulationSetup};

#[test]
fn a_started_ecu_is_noted_with_its_command() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &[("Body", "door.sock")], "Door", None, "door.ecu.json");
    // It exits at once: the start fails, after the note.
    change_json(&manifest, serde_json::json!({"command": ["sh", "-c", "exit 0"]}));
    let simulation = SimulationSetup::new(vec![SetupEcu::new(&manifest, false)])
        .with_network(door_star(&openeac), None)
        .create_in_host_time(Duration::from_secs(5), &[])
        .unwrap();
    let subscription = simulation.subscribe(1024);
    let _ = simulation.start();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut notes = Vec::new();
    while !notes.iter().any(|n: &String| n.starts_with("door: starting ")) {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(event) = subscription.events.recv_timeout(left) else {
            panic!("no starting note: {notes:?}")
        };
        if let Event::Note { text, .. } = &*event {
            notes.push(text.clone());
        }
    }
    simulation.stop();
    assert!(notes.contains(&"door: starting sh -c exit 0".to_string()), "{notes:?}");
}
