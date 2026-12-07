// SPDX-License-Identifier: Apache-2.0
//! A Simulation goes through `starting`, `running`, `stopping` and `stopped`,
//! and says each in a `simulation` event (docs/design/simulation.md).

mod common;

use std::sync::{mpsc, Arc};
use std::time::Duration;

use common::{door_star, hello, needs_openeac, write_manifest, EcuSide, TempDir};
use netsim_core::simulation::{Event, SetupEcu, SimState, SimulationSetup};

#[test]
fn a_simulation_says_each_state_it_goes_through() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("door.sock"));
    let manifest = write_manifest(tmp.path(), &[("Body", side.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let simulation = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&manifest, true)])
            .with_network(door_star(&openeac), None)
            .create(Duration::from_secs(5))
            .unwrap(),
    );
    let subscription = simulation.subscribe(1 << 16);
    let (done, started) = mpsc::channel();
    let s = simulation.clone();
    std::thread::spawn(move || {
        let _ = s.start();
        let _ = done.send(());
    });
    side.send(&hello(2, 0));
    started.recv_timeout(Duration::from_secs(10)).expect("start() returned");
    simulation.stop();
    assert_eq!(simulation.state(), SimState::Stopped);
    let states: Vec<SimState> = subscription
        .events
        .try_iter()
        .filter_map(|e| match &*e {
            Event::Simulation(state) => Some(*state),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        [SimState::Starting, SimState::Running, SimState::Stopping, SimState::Stopped]
    );
}
