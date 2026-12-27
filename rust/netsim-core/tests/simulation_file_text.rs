// SPDX-License-Identifier: Apache-2.0
//! The text of a saved Simulation file (spec/simulation-file.md, Writing), as
//! Python's `json.dump(data, f, indent=2)` writes it: with several ECUs and a
//! network, every separator and every indent.

mod common;

use common::TempDir;
use netsim_core::simulation::{SetupEcu, SimulationSetup};

#[test]
fn a_saved_file_with_two_ecus_and_a_network_is_python_json() {
    let tmp = TempDir::new();
    let setup = SimulationSetup::new(vec![
        SetupEcu::new(tmp.join("door.ecu.json"), false),
        SetupEcu::new(tmp.join("bcm/bcm.ecu.json"), true),
    ])
    .with_network(tmp.join("net/body.star"), Some("BODY"));
    let file = tmp.join("door.sim.json");
    setup.save(&file).unwrap();
    // As CPython 3 writes it: json.dump({...}, f, indent=2)
    let expected = r#"{
  "format": "netsim-simulation/1",
  "network": {
    "file": "net/body.star",
    "value": "BODY"
  },
  "ecus": [
    {
      "manifest": "door.ecu.json",
      "attach": false
    },
    {
      "manifest": "bcm/bcm.ecu.json",
      "attach": true
    }
  ],
  "rest_of_bus": true
}"#;
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text.trim_end_matches('\n'), expected, "{text}");
}
