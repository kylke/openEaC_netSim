// SPDX-License-Identifier: Apache-2.0
//! The console a Simulation keeps of each started ECU under test
//! (`Simulation::console`, docs/design/simulation.md, Starting): its last 200
//! lines, in order.

mod common;

use std::time::{Duration, Instant};

use common::{change_json, door_star, needs_openeac, write_manifest, TempDir};
use netsim_core::simulation::{SetupEcu, SimulationSetup};

#[test]
fn a_simulation_keeps_the_last_200_console_lines_of_an_ecu_in_order() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &[("Body", "door.sock")], "Door", None, "door.ecu.json");
    // 250 lines, then it ends without serving its socket: it cannot start, but
    // its console is read to the end.
    let script = "i=0; while [ $i -lt 250 ]; do echo line$i; i=$((i+1)); done; exit 4";
    change_json(&manifest, serde_json::json!({ "command": ["sh", "-c", script] }));
    let simulation = SimulationSetup::new(vec![SetupEcu::new(&manifest, false)])
        .with_network(door_star(&openeac), None)
        .create_in_host_time(Duration::from_secs(30), &[])
        .unwrap();
    simulation.start().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let console = loop {
        let console = simulation.console("door");
        if console.last().map(String::as_str) == Some("line249") || Instant::now() > deadline {
            break console;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    simulation.stop();
    let expected: Vec<String> = (50..250).map(|i| format!("line{i}")).collect();
    assert_eq!(console, expected);
    assert!(simulation.console("no such application").is_empty());
}
