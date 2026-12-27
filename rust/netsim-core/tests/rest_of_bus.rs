// SPDX-License-Identifier: Apache-2.0
//! The Rest of Bus plays the other ECUs (docs/design/rest-of-bus.md): periodic
//! Frames without drift or bursts, on-change Frames once at start, then when
//! they change, and what drives it besides its schedule. The test holds the clock.

mod common;

use std::sync::{Arc, Mutex};

use common::{body_star, door_star, needs_openeac};
use netsim_core::codec::decode;
use netsim_core::network::{self, Network};
use netsim_core::rest_of_bus::{FrameSink, RestOfBus, Schedule};

const MS: u64 = 1_000_000;

/// Keeps what it is sent.
#[derive(Default)]
struct Sent(Mutex<Vec<(u32, Vec<u8>)>>);

impl FrameSink for Sent {
    fn send(&self, can_id: u32, data: &[u8]) {
        self.0.lock().unwrap().push((can_id, data.to_vec()));
    }
}

impl Sent {
    /// What came since the last call.
    fn take(&self) -> Vec<(u32, Vec<u8>)> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

fn body() -> Option<Arc<Network>> {
    let openeac = needs_openeac()?;
    Some(Arc::new(network::load(&body_star(&openeac), Some("BODY")).unwrap()))
}

/// The Rest of Bus around that ECU under test, its schedule and what it sends.
fn around(network: &Arc<Network>, under_test: &str) -> (RestOfBus, Schedule, Arc<Sent>) {
    let sent = Arc::new(Sent::default());
    let rest = RestOfBus::new(network.clone(), [under_test], [("Body", sent.clone() as Arc<dyn FrameSink>)]);
    let schedule = rest.schedule();
    (rest, schedule, sent)
}

fn signal(network: &Network, frame: &str, data: &[u8], name: &str) -> i128 {
    let f = network.frame(frame).unwrap();
    decode(f, data).into_iter().find(|(n, _)| *n == name).unwrap().1
}

/// When (ms) it sends which ids, called every `step` ms.
fn times(schedule: &mut Schedule, sent: &Sent, step: u64, until: u64) -> Vec<(u64, u32)> {
    let mut times = Vec::new();
    for ms in (0..until).step_by(step as usize) {
        schedule.send_due(ms * MS);
        times.extend(sent.take().into_iter().map(|(id, _)| (ms, id)));
    }
    times
}

#[test]
fn the_bcm_around_the_door() {
    let Some(body) = body() else { return };
    let (_rest, mut schedule, sent) = around(&body, "Door");
    schedule.send_due(0);
    let first = sent.take();
    assert_eq!(first[0].0, 0x200);
    let bcm = body.frame("BcmCommand").unwrap();
    assert_eq!(decode(bcm, &first[0].1), [("LockRequest", 0), ("VehicleSpeed", 0)]);
    // only the Bcm's Frame, every 50 ms: the Door's are the ECU under test's
    let expected = [50, 100, 150, 200].map(|ms| (ms, 0x200));
    assert_eq!(times(&mut schedule, &sent, 1, 201), expected);
}

/// With the Bcm under test, the Rest of Bus is the Door: DoorWindow (on
/// change) goes out once with its initial value, then only when WindowPos changes.
#[test]
fn on_change_frames_go_out_once_at_start_then_on_change() {
    let Some(body) = body() else { return };
    let (rest, mut schedule, sent) = around(&body, "Bcm");
    schedule.send_due(0);
    let first = sent.take();
    let of = |id: u32| &first.iter().find(|f| f.0 == id).unwrap().1;
    assert_eq!(first.len(), 2);
    assert_eq!(signal(&body, "DoorWindow", of(0x121), "WindowPos"), 0);
    assert_eq!(signal(&body, "DoorStatus", of(0x120), "DoorTemp"), -40);
    assert_eq!(times(&mut schedule, &sent, 10, 250), [(100, 0x120), (200, 0x120)]);
    rest.set(&[("WindowPos", 5)]).unwrap();
    rest.set(&[("WindowPos", 5)]).unwrap(); // no change: nothing sent
    let changed = sent.take();
    assert_eq!(changed.len(), 1);
    assert_eq!(signal(&body, "DoorWindow", &changed[0].1, "WindowPos"), 5);
}

/// The clock that calls it moves in Steps: what was due in between goes out
/// once, late, and the next on its own time again.
#[test]
fn a_late_call_sends_once_and_does_not_drift() {
    let Some(body) = body() else { return };
    let (_rest, mut schedule, sent) = around(&body, "Door");
    let times = times(&mut schedule, &sent, 70, 500);
    let times: Vec<u64> = times.iter().map(|t| t.0).collect();
    // due at 0, 50, 100, 150, 200, 250, 300, 350, 400, 450
    assert_eq!(times, [0, 70, 140, 210, 280, 350, 420, 490]);
    schedule.send_due(1_020 * MS);
    assert_eq!(sent.take().len(), 1); // no burst
    schedule.send_due(1_049 * MS);
    assert_eq!(sent.take().len(), 0);
    schedule.send_due(1_050 * MS);
    assert_eq!(sent.take().len(), 1);
}

#[test]
fn a_signal_it_does_not_send_is_refused() {
    let Some(body) = body() else { return };
    let (rest, _, _) = around(&body, "Door");
    assert_eq!(
        rest.set(&[("WindowPos", 1)]).unwrap_err().to_string(),
        "WindowPos is not a Signal sent by the Rest of Bus"
    );
}

/// The values before it in the same call are not taken either, so setting
/// them again sends them.
#[test]
fn a_refused_set_changes_nothing() {
    let Some(body) = body() else { return };
    let (rest, _, sent) = around(&body, "Bcm");
    assert!(rest.set(&[("WindowPos", 5), ("LockRequest", 1)]).is_err()); // LockRequest is the Bcm's
    assert_eq!((rest.values()["WindowPos"], sent.take().len()), (0, 0));
    rest.set(&[("WindowPos", 5)]).unwrap();
    assert_eq!(sent.take().len(), 1);
}

#[test]
fn buses_without_a_sink_are_not_played() {
    let Some(body) = body() else { return };
    let rest = RestOfBus::new(body, ["Door"], Vec::<(String, Arc<dyn FrameSink>)>::new());
    assert!(rest.frames().is_empty());
}

#[test]
fn it_leaves_out_every_ecu_under_test() {
    let Some(openeac) = needs_openeac() else { return };
    let door = Arc::new(network::load(&door_star(&openeac), Some("DOOR")).unwrap());
    let (rest, _, _) = around(&door, "Door");
    let frames = rest.frames();
    assert!(!frames.is_empty() && frames.iter().all(|f| f.sender == "Bcm"));
    let sink = [("Body", Arc::new(Sent::default()) as Arc<dyn FrameSink>)];
    assert!(RestOfBus::new(door, ["Door", "Bcm"], sink).frames().is_empty());
}

/// Silencing an ECU stops its Frames, periodic and on change, until it is resumed.
#[test]
fn a_silenced_ecu_sends_nothing_until_resumed() {
    let Some(body) = body() else { return };
    let (rest, mut schedule, sent) = around(&body, "Bcm");
    schedule.send_due(0);
    sent.take();
    rest.silence("Door");
    rest.set(&[("WindowPos", 7)]).unwrap(); // on change, but silent
    assert_eq!(times(&mut schedule, &sent, 10, 250), []);
    rest.resume("Door");
    schedule.send_due(299 * MS);
    assert_eq!(sent.take().len(), 0);
    schedule.send_due(300 * MS);
    assert_eq!(sent.take()[0].0, 0x120);
}

/// A mixed Frame (BcmCommand, every 50 ms) also goes out at once when one of
/// its Signals changes.
#[test]
fn a_mixed_frame_also_goes_out_on_change() {
    let Some(body) = body() else { return };
    let (rest, mut schedule, sent) = around(&body, "Door");
    schedule.send_due(0);
    sent.take();
    rest.set(&[("LockRequest", 2)]).unwrap(); // sent on this thread, before set() returns
    let changed = sent.take();
    assert_eq!((changed.len(), changed[0].0), (1, 0x200));
    assert_eq!(signal(&body, "BcmCommand", &changed[0].1, "LockRequest"), 2);
    schedule.send_due(49 * MS);
    assert_eq!(sent.take().len(), 0);
    schedule.send_due(50 * MS); // its period goes on as before
    assert_eq!(sent.take().len(), 1);
}
