// SPDX-License-Identifier: Apache-2.0
//! A Trace entry made from a Frame (docs/design/trace.md): an extended
//! id, and the sender check of rx entries only.

mod common;

use std::sync::Arc;

use common::{body_star, needs_openeac};
use netsim_core::frame::Frame;
use netsim_core::network::{self, Network};
use netsim_core::trace::{Dir, Entry};

fn body() -> Option<Arc<Network>> {
    let openeac = needs_openeac()?;
    Some(Arc::new(network::load(&body_star(&openeac), None).unwrap()))
}

fn door_status(extended: bool) -> Frame {
    Frame::new(0x120, &[0, 0, 0, 0, 0, 0, 0, 0], 0, extended).unwrap()
}

#[test]
fn an_extended_id_is_unknown_even_where_a_standard_one_is_known() {
    let Some(body) = body() else { return };
    let entry = Entry::new(&body, Dir::Rx, "Body".into(), door_status(true), Some("Door".into()), 9_700);
    assert!(entry.network_frame().is_none());
    assert_eq!(entry.problem.as_deref(), Some("unknown"));
    assert!(entry.raws.is_empty());
    assert!(entry.text().contains(" 0x00000120 "), "{}", entry.text());
    assert!(entry.text().starts_with("sim       9700 us"), "{}", entry.text());
}

#[test]
fn only_an_rx_entry_is_checked_against_the_network_sender() {
    let Some(body) = body() else { return };
    // DoorStatus is the Door's: given as the Bcm's, an rx entry says so, a tx one does not.
    let rx = Entry::new(&body, Dir::Rx, "Body".into(), door_status(false), Some("Bcm".into()), 9_700);
    assert_eq!(rx.problem.as_deref(), Some("sent by Door in the network"));
    assert_eq!(rx.ecu.as_deref(), Some("Bcm"));
    let tx = Entry::new(&body, Dir::Tx, "Body".into(), door_status(false), Some("Bcm".into()), 9_700);
    assert_eq!(tx.problem, None);
    assert_eq!(tx.ecu, None);
    assert_eq!(tx.network_frame().unwrap().name, "DoorStatus");
}
