// SPDX-License-Identifier: Apache-2.0
//! The lookups of a Network by CAN id, and the names a network file assigns.

mod common;

use common::{body_star, door_star, needs_openeac};
use netsim_core::network;

#[test]
fn a_frame_is_found_by_its_bus_and_id() {
    let Some(openeac) = needs_openeac() else { return };
    let body = network::load(&body_star(&openeac), None).unwrap();
    assert_eq!(body.frame_by_id("Body", 0x120).unwrap().name, "DoorStatus");
    assert_eq!(body.frame_by_id("Body", 0x200).unwrap().name, "BcmCommand");
    let index = body.frame_index_by_id("Body", 0x121).unwrap();
    assert_eq!(body.frames()[index].name, "DoorWindow");
}

#[test]
fn an_unknown_id_or_bus_finds_no_frame() {
    let Some(openeac) = needs_openeac() else { return };
    let body = network::load(&body_star(&openeac), None).unwrap();
    assert!(body.frame_by_id("Body", 0x7FF).is_none());
    assert!(body.frame_by_id("Chassis", 0x120).is_none());
    assert!(body.frame_index_by_id("Chassis", 0x120).is_none());
}

#[test]
fn a_network_file_lists_the_names_it_assigns() {
    let Some(openeac) = needs_openeac() else { return };
    assert!(network::evaluate(&body_star(&openeac))
        .unwrap()
        .top_level_names()
        .contains(&"BODY".to_string()));
    let door = network::evaluate(&door_star(&openeac)).unwrap().top_level_names();
    assert!(door.contains(&"DOOR".to_string()));
    assert!(!door.contains(&"BODY".to_string()), "a loaded name is not assigned: {door:?}");
}
