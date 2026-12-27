// SPDX-License-Identifier: Apache-2.0
//! How a Simulation and its ECUs under test end (docs/design/simulation.md,
//! States and Ending): an ECU whose command exits while its channels are
//! open, and the Simulation's own states.

mod common;

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use common::{change_json, door_star, hello, needs_openeac, write_manifest, EcuSide, TempDir};
use netsim_core::simulation::{EcuState, Event, SetupEcu, SimState, Simulation, SimulationSetup};

const SECOND: Duration = Duration::from_secs(1);

fn until(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A Door whose command is the shell `script`, its Bus Channel served by a
/// fake ECU side in this process; the Simulation started, the side's hello
/// sent. The side serves its socket once the command runs: netsim removes the
/// file at the socket's path before it starts the command.
fn door(tmp: &TempDir, script: &str) -> (Arc<Simulation>, mpsc::Receiver<Arc<Event>>, EcuSide) {
    let openeac = needs_openeac().unwrap();
    let socket = tmp.join("door.sock");
    let manifest = write_manifest(tmp.path(), &[("Body", socket.to_str().unwrap())], "Door", None, "door.ecu.json");
    let script = format!("touch started; {script}");
    change_json(&manifest, serde_json::json!({ "command": ["sh", "-c", script] }));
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
    until(10 * SECOND, || tmp.join("started").exists());
    let side = EcuSide::new(socket);
    side.send(&hello(2, 0));
    started.recv_timeout(10 * SECOND).expect("start() returned");
    (simulation, events, side)
}

fn notes(events: &[Arc<Event>]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match &**e {
            Event::Note { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// "Its command exited, its channels still open: exited", with its status;
/// it is released, its Frames are no longer sent, and the Simulation has ended.
#[test]
fn an_ecu_whose_command_exits_is_exited_with_its_status() {
    if needs_openeac().is_none() {
        return;
    }
    let tmp = TempDir::new();
    let (simulation, events, _side) = door(&tmp, "sleep 2; exit 7");
    assert_eq!(simulation.ecus()[0].state, EcuState::Running);
    until(10 * SECOND, || simulation.wait(Duration::from_millis(50)));
    let ecu = &simulation.ecus()[0];
    assert_eq!(ecu.state, EcuState::Exited);
    assert_eq!(ecu.reason.as_deref(), Some("exited with status 7"));
    assert_eq!(ecu.failure, None);
    assert_eq!(ecu.frames_sent_by, None);
    assert!(ecu.ended_mid_run);
    // the last ECU under test: the note is only the reason
    let seen: Vec<Arc<Event>> = events.try_iter().collect();
    assert!(notes(&seen).iter().any(|n| n == "door: exited with status 7"), "{:?}", notes(&seen));
    simulation.stop();
}

/// The Simulation is stopped, then starting, running, stopping, and stopped
/// again; only a stopped Simulation can start.
#[test]
fn the_simulation_goes_through_its_states() {
    if needs_openeac().is_none() {
        return;
    }
    let tmp = TempDir::new();
    let (simulation, events, _side) = door(&tmp, "sleep 30");
    assert_eq!(simulation.state(), SimState::Running);
    let again = simulation.start().unwrap_err().to_string();
    assert!(again.contains("the Simulation is running"), "{again}");
    simulation.stop();
    assert_eq!(simulation.state(), SimState::Stopped);
    let ecu = &simulation.ecus()[0];
    assert_eq!((ecu.state, ecu.reason.as_deref()), (EcuState::Stopped, Some("stopped")));
    let states: Vec<SimState> = events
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
