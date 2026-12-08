// SPDX-License-Identifier: Apache-2.0
//! Without a network of its own, a Simulation plays the one its ECU Manifests
//! name: "They must all name the same file and value, and at least one must
//! name one" (docs/user/cli.md). A manifest that names none leaves it to the
//! others; the same file with another value is another network.

mod common;

use common::{body_star, change_json, door_star, needs_openeac, write_manifest, TempDir};
use netsim_core::simulation::{SetupEcu, SimulationSetup};
use serde_json::json;

#[test]
fn a_manifest_that_names_no_network_leaves_it_to_the_others() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = door_star(&openeac);
    let a = write_manifest(tmp.path(), &[("Body", "a.sock")], "Door", None, "a.ecu.json");
    let b = write_manifest(tmp.path(), &[("Body", "b.sock")], "Bcm", Some((&door, Some("DOOR"))), "b.ecu.json");
    change_json(&b, json!({"application": "bcm"}));
    let setup = SimulationSetup::new(vec![SetupEcu::new(&a, false), SetupEcu::new(&b, false)]);
    assert_eq!(setup.check().unwrap().network.name, "DOOR");
}

#[test]
fn the_same_file_with_another_value_is_another_network() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let body = body_star(&openeac);
    let a = write_manifest(tmp.path(), &[("Body", "a.sock")], "Door", Some((&body, Some("BODY"))), "a.ecu.json");
    let b = write_manifest(tmp.path(), &[("Body", "b.sock")], "Bcm", Some((&body, None)), "b.ecu.json");
    change_json(&b, json!({"application": "bcm"}));
    let setup = SimulationSetup::new(vec![SetupEcu::new(&a, false), SetupEcu::new(&b, false)]);
    assert_eq!(
        setup.check().unwrap_err().to_string(),
        "the ECU Manifests name different networks (body.star, body.star BODY): give the Simulation's"
    );
}
