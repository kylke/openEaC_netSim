// SPDX-License-Identifier: Apache-2.0
//! An ECU under test whose later hello has a protocol version netsim does not
//! know is `failed`, failure `protocol` (docs/design/simulation.md, Ending),
//! not merely `closed`.

mod common;

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use common::{door_star, hello, needs_openeac, write_manifest, EcuSide, TempDir};
use netsim_core::simulation::{EcuState, Failure, SetupEcu, SimulationSetup};

#[test]
fn a_later_hello_of_an_unknown_version_fails_the_ecu_with_a_protocol_failure() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("door.sock"));
    let manifest = write_manifest(tmp.path(), &[("Body", side.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let simulation = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&manifest, true)])
            .with_network(door_star(&openeac), None)
            .create_in_host_time(Duration::from_secs(5), &[])
            .unwrap(),
    );
    let (done, started) = mpsc::channel();
    let s = simulation.clone();
    std::thread::spawn(move || {
        let _ = s.start();
        let _ = done.send(());
    });
    side.send(&hello(2, 0));
    started.recv_timeout(Duration::from_secs(10)).expect("start() returned");
    assert_eq!(simulation.ecus()[0].state, EcuState::Running);

    side.send(&hello(9, 0));
    let deadline = Instant::now() + Duration::from_secs(10);
    while simulation.ecus()[0].state == EcuState::Running {
        assert!(Instant::now() < deadline, "still running");
        std::thread::sleep(Duration::from_millis(10));
    }
    let door = simulation.ecus()[0].clone();
    simulation.stop();
    assert_eq!((door.state, door.failure), (EcuState::Failed, Some(Failure::Protocol)), "{door:?}");
    assert!(door.reason.as_deref().unwrap_or("").contains("protocol version 9"), "{door:?}");
}
