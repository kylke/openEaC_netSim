// SPDX-License-Identifier: Apache-2.0
//! Attaching to an ECU under test that already runs (docs/design/simulation.md,
//! An ECU attached to): what netsim notes once its channel has started.

mod common;

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use common::{door_star, frame_bytes, hello, needs_openeac, write_manifest, EcuSide, TempDir};
use netsim_core::simulation::{EcuState, Event, SetupEcu, Simulation, SimulationSetup};

const SECOND: Duration = Duration::from_secs(1);

fn until(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An attached Door (its manifest has no command) whose ECU side already runs:
/// it sends a Frame first, then answers the hello request with `answer`, or
/// never. Returns the Simulation, started, and the notes of its start.
fn join_a_running_door(tmp: &TempDir, answer: Option<Vec<u8>>) -> (Arc<Simulation>, Vec<String>) {
    let openeac = needs_openeac().unwrap();
    let side = EcuSide::new(tmp.join("door.sock"));
    let manifest = write_manifest(tmp.path(), &[("Body", side.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let simulation = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&manifest, false)])
            .with_network(door_star(&openeac), None)
            .create_in_host_time(5 * SECOND, &[])
            .unwrap(),
    );
    let events = simulation.subscribe(1 << 16).events;
    let (done, started) = mpsc::channel();
    let s = simulation.clone();
    std::thread::spawn(move || {
        s.start().unwrap();
        let _ = done.send(());
    });
    side.send(&frame_bytes(0x120, &[0; 8], 1000)); // a running ECU: its first run is no hello
    if let Some(answer) = answer {
        until(5 * SECOND, || side.hello_requests() >= 1);
        side.send(&answer);
    }
    started.recv_timeout(10 * SECOND).expect("start() returned");
    let notes = events
        .try_iter()
        .filter_map(|e| match &*e {
            Event::Note { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    (simulation, notes)
}

#[test]
fn a_running_ecu_that_answers_the_hello_request_is_noted_with_its_hello() {
    if needs_openeac().is_none() {
        return;
    }
    let tmp = TempDir::new();
    let (simulation, notes) = join_a_running_door(&tmp, Some(hello(2, 0)));
    assert!(
        notes
            .iter()
            .any(|n| n == "door: Bus Channel Body: joined a running ECU: controller 0, protocol version 2"),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n == "door: the manifest has no command: attaching to the running ECU"),
        "{notes:?}"
    );
    assert_eq!(simulation.ecus()[0].state, EcuState::Running);
    simulation.stop();
}

/// Without a hello within 1 s more, netsim speaks version 1, which has none.
#[test]
fn a_running_ecu_without_a_hello_is_taken_as_version_1() {
    if needs_openeac().is_none() {
        return;
    }
    let tmp = TempDir::new();
    let (simulation, notes) = join_a_running_door(&tmp, None);
    assert!(
        notes
            .iter()
            .any(|n| n == "door: Bus Channel Body: joined a running ECU, no hello: assuming protocol version 1"),
        "{notes:?}"
    );
    assert_eq!(simulation.ecus()[0].state, EcuState::Running);
    simulation.stop();
}
