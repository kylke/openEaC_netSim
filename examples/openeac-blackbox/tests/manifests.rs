// SPDX-License-Identifier: Apache-2.0
//! The ECU Manifests netsim runs the ECU Applications with (README, Network
//! Simulator) are written by hand: they must still say what the Applications
//! are.

mod common;

use std::collections::HashMap;

use common::{door_network, realpath, sim_dir, DOOR_BUSES};
use netsim_core::manifest;

fn the_door_manifest_matches_the_door(name: &str, build: &str) {
    let app = sim_dir().join("apps/door");
    let m = manifest::load(&app.join(name)).unwrap_or_else(|e| panic!("{e}"));
    m.check(&door_network()).unwrap_or_else(|e| panic!("{e}"));
    let built = realpath(&sim_dir().join("build").join(build).join("apps/door"));
    assert_eq!((m.application.as_str(), m.ecu.as_str()), ("door", "Door"));
    let network = sim_dir().join("networks/door-supplier/door.star");
    assert_eq!(realpath(m.network_file.as_deref().unwrap()), realpath(&network));
    assert_eq!(m.network_value.as_deref(), Some("DOOR"));
    let buses: HashMap<&str, Option<u64>> = m.channels.iter().map(|c| (c.bus.as_str(), c.controller)).collect();
    assert_eq!(buses, DOOR_BUSES.iter().map(|(b, c)| (*b, Some(*c))).collect());
    for c in &m.channels {
        assert_eq!(realpath(&c.socket), built.join(format!("door.can{}.sock", c.controller.unwrap())));
    }
    let program = m.command.as_ref().unwrap().last().unwrap();
    assert_eq!(realpath(&m.directory().join(program)), built.join("door-run"));
    let step = m.step.as_ref().unwrap();
    let mut command = m.command.clone().unwrap();
    command.push("--step".into());
    assert_eq!(step.command.as_ref(), Some(&command));
    assert_eq!(realpath(&step.input), built.join("door.step.in"));
    assert_eq!(realpath(&step.output), built.join("door.step.out"));
}

#[test]
fn the_door_manifests_match_the_door_target() {
    the_door_manifest_matches_the_door("door.ecu.json", "mps2-an386");
}

#[test]
fn the_door_manifests_match_the_door_host_run() {
    the_door_manifest_matches_the_door("door.host.ecu.json", "host-mps2-an386");
}
