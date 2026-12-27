// SPDX-License-Identifier: Apache-2.0
//! How a Simulation and its ECUs under test end (docs/design/simulation.md,
//! States and Ending): an ECU whose command exits, and the Simulation's own states.

mod common;

use std::sync::{mpsc, Arc};
use std::time::Duration;

use common::{door_star, needs_openeac, Act, FakeStep, StepEcu, TempDir};
use netsim_core::simulation::{EcuState, Event, Failure, SetupEcu, SimState, Simulation, SimulationSetup, SimulationTime};

const SECOND: Duration = Duration::from_secs(1);

/// A started Simulation, at real time, of a Door that netsim starts: its
/// command is the shell `script`.
fn door(
    tmp: &TempDir,
    script: &str,
    act: impl FnMut(&FakeStep) -> Act + Send + 'static,
) -> Option<(Simulation, mpsc::Receiver<Arc<Event>>)> {
    let openeac = needs_openeac()?;
    let manifest = StepEcu::new(tmp.path(), "door", act).started_manifest(tmp.path(), "door", "Door", script);
    let time = SimulationTime {
        pace: netsim_core::simulation::Pace::RealTime,
        ..SimulationTime::default()
    };
    let simulation = SimulationSetup::new(vec![SetupEcu::new(&manifest, false)])
        .with_network(door_star(&openeac), None)
        .create_with(5 * SECOND, time, &[])
        .unwrap();
    let events = simulation.subscribe(1 << 16).events;
    simulation.start().unwrap();
    Some((simulation, events))
}

/// Exited, with its status; its Frames are no longer sent, and the Simulation has ended.
#[test]
fn an_ecu_whose_command_exits_is_exited_with_its_status() {
    let tmp = TempDir::new();
    let go = tmp.join("go");
    let script = format!("while [ ! -e {} ]; do sleep 0.01; done; exit 7", go.display());
    let Some((simulation, events)) = door(&tmp, &script, move |s| match s.until_ns {
        ..50_000_000 => Act::Done(Vec::new()),
        _ => {
            std::fs::write(&go, "").unwrap();
            Act::End(Vec::new())
        }
    }) else {
        return;
    };
    assert_eq!(simulation.ecus()[0].state, EcuState::Running);
    assert!(simulation.wait(10 * SECOND));
    let ecu = &simulation.ecus()[0];
    assert_eq!(ecu.state, EcuState::Exited);
    assert_eq!(ecu.reason.as_deref(), Some("exited with status 7"));
    assert_eq!((ecu.failure, ecu.frames_sent_by, ecu.ended_mid_run), (None, None, true));
    // the last ECU under test: the note is only the reason
    let noted = |e: Arc<Event>| matches!(&*e, Event::Note { text, .. } if text == "door: exited with status 7");
    assert!(events.try_iter().any(noted));
    simulation.stop();
}

/// An ECU that starts again with a protocol version netsim does not know is
/// failed, not merely closed.
#[test]
fn an_ecu_that_starts_again_with_an_unknown_version_is_failed() {
    let tmp = TempDir::new();
    let mut n = 0;
    let act = move |_: &FakeStep| {
        n += 1;
        if n == 3 {
            Act::RestartAs(9)
        } else {
            Act::Done(Vec::new())
        }
    };
    let Some((simulation, _events)) = door(&tmp, "exec sleep 30", act) else {
        return;
    };
    assert!(simulation.wait(10 * SECOND));
    let ecu = &simulation.ecus()[0];
    assert_eq!(
        (ecu.state, ecu.failure, ecu.ended_mid_run),
        (EcuState::Failed, Some(Failure::Protocol), true)
    );
    assert!(ecu.reason.as_deref().unwrap_or("").contains("protocol version 9"), "{ecu:?}");
    simulation.stop();
}

/// The Simulation is stopped, then starting, running, stopping, and stopped
/// again; only a stopped Simulation can start.
#[test]
fn the_simulation_goes_through_its_states() {
    let tmp = TempDir::new();
    let Some((simulation, events)) = door(&tmp, "exec sleep 30", |_| Act::Done(Vec::new())) else {
        return;
    };
    assert_eq!(simulation.state(), SimState::Running);
    let again = simulation.start().unwrap_err().to_string();
    assert!(again.contains("the Simulation is running"), "{again}");
    simulation.stop();
    assert_eq!(simulation.state(), SimState::Stopped);
    let ecu = &simulation.ecus()[0];
    assert_eq!((ecu.state, ecu.reason.as_deref()), (EcuState::Stopped, Some("stopped")));
    let states = events.try_iter().filter_map(|e| match &*e {
        Event::Simulation(state) => Some(*state),
        _ => None,
    });
    assert_eq!(
        states.collect::<Vec<_>>(),
        [SimState::Starting, SimState::Running, SimState::Stopping, SimState::Stopped]
    );
}
