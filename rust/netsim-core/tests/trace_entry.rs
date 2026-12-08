// SPDX-License-Identifier: Apache-2.0
//! A Trace entry made from a Frame (docs/design/trace.md): its host time, an
//! extended id, and the sender check of rx entries only.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{body_star, needs_openeac};
use netsim_core::channel::Frame;
use netsim_core::network::{self, Network};
use netsim_core::trace::{Dir, Entry};

fn body() -> Option<Arc<Network>> {
    let openeac = needs_openeac()?;
    Some(Arc::new(network::load(&body_star(&openeac), None).unwrap()))
}

fn door_status(extended: bool, host_time: Instant) -> Frame {
    Frame::new(0x120, &[0, 0, 0, 0, 0, 0, 0, 0], 0, extended, host_time).unwrap()
}

#[test]
fn host_us_counts_from_the_start_in_rounded_microseconds() {
    let Some(body) = body() else { return };
    let start = Instant::now();
    for (after, us) in [
        (Duration::ZERO, 0),
        (Duration::from_nanos(1_234_400), 1234),
        (Duration::from_nanos(1_234_600), 1235),
        (Duration::from_secs(3), 3_000_000),
    ] {
        let entry = Entry::new(&body, Dir::Tx, "Body".into(), door_status(false, start + after), None, start);
        assert_eq!(entry.host_us, us, "{after:?} after the start");
    }
}

#[test]
fn an_extended_id_is_unknown_even_where_a_standard_one_is_known() {
    let Some(body) = body() else { return };
    let start = Instant::now();
    let entry = Entry::new(&body, Dir::Rx, "Body".into(), door_status(true, start), Some("Door".into()), start);
    assert!(entry.network_frame().is_none());
    assert_eq!(entry.problem.as_deref(), Some("unknown"));
    assert!(entry.raws.is_empty());
    assert!(entry.text().contains(" 0x00000120 "), "{}", entry.text());
}

#[test]
fn only_an_rx_entry_is_checked_against_the_network_sender() {
    let Some(body) = body() else { return };
    let start = Instant::now();
    // DoorStatus is the Door's: given as the Bcm's, an rx entry says so, a tx one does not.
    let rx = Entry::new(&body, Dir::Rx, "Body".into(), door_status(false, start), Some("Bcm".into()), start);
    assert_eq!(rx.problem.as_deref(), Some("sent by Door in the network"));
    assert_eq!(rx.ecu.as_deref(), Some("Bcm"));
    let tx = Entry::new(&body, Dir::Tx, "Body".into(), door_status(false, start), Some("Bcm".into()), start);
    assert_eq!(tx.problem, None);
    assert_eq!(tx.ecu, None);
    assert_eq!(tx.network_frame().unwrap().name, "DoorStatus");
}
