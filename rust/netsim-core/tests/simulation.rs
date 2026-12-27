// SPDX-License-Identifier: Apache-2.0
//! The Simulation core: the states of its ECUs under test, starting and ending,
//! its events, and the consoles it keeps (what its clock does is in
//! simulation_time.rs, the Simulation file in simulation_file.rs).

mod common;

use common::{body_star, change_json, door_star, needs_openeac, write_manifest, Act, FakeStep, StepEcu, TempDir, EXTENDED};
use netsim_core::simulation::{EcuState, Event, Failure, FramesSentBy, SetupEcu, SimState, Simulation, SimulationSetup, SimulationTime};
use netsim_core::trace::Dir;
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const SECOND: Duration = Duration::from_secs(1);
const MS: Duration = Duration::from_millis(1);

fn until(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn quiet(_: &FakeStep) -> Act {
    Act::Done(Vec::new())
}

/// Every event of a Simulation, kept as they are looked at.
struct Events {
    events: mpsc::Receiver<Arc<Event>>,
    seen: Mutex<Vec<Arc<Event>>>,
}

impl Events {
    fn new(simulation: &Simulation) -> Events {
        Events {
            events: simulation.subscribe(1 << 16).events,
            seen: Mutex::new(Vec::new()),
        }
    }

    fn all(&self) -> Vec<Arc<Event>> {
        let mut seen = self.seen.lock().unwrap();
        seen.extend(self.events.try_iter());
        seen.clone()
    }

    fn notes(&self) -> Vec<String> {
        let all = self.all();
        let notes = all.iter().filter_map(|e| match &**e {
            Event::Note { text, .. } => Some(text.clone()),
            _ => None,
        });
        notes.collect()
    }

    fn has_note(&self, note: &str) -> bool {
        self.notes().iter().any(|n| n == note)
    }
}

/// A Simulation of these ECUs under test on the Door's network, that stands
/// still until `run_until`.
fn held(openeac: &Path, ecus: &[SetupEcu], rest_of_bus: bool, timeout: Duration) -> (Arc<Simulation>, Events) {
    let setup = SimulationSetup {
        rest_of_bus,
        ..SimulationSetup::new(ecus.to_vec()).with_network(door_star(openeac), None)
    };
    let time = SimulationTime {
        held: true,
        ..SimulationTime::default()
    };
    let simulation = Arc::new(setup.create_with(timeout, time, &[]).unwrap());
    let events = Events::new(&simulation);
    (simulation, events)
}

fn states(simulation: &Simulation) -> Vec<EcuState> {
    simulation.ecus().iter().map(|e| e.state).collect()
}

/// An extended id keeps its flag from one ECU to the other; the Trace says
/// who sent each Frame, and what it is.
#[test]
fn frames_go_between_the_ecus_under_test() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let long = 0x18da_f110;
    let door = StepEcu::new(tmp.path(), "door", move |s| {
        Act::Done(match s.until_ns {
            1_002_000 => vec![
                (0, 0x120, vec![0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0], 102),
                (0, long | EXTENDED, vec![1, 2], 202),
            ],
            _ => Vec::new(),
        })
    });
    let bcm = StepEcu::new(tmp.path(), "bcm", |s| {
        Act::Done(match s.until_ns {
            1_002_000 => vec![(0, 0x200, vec![0x02, 0x34, 0x12, 0x00], 302)],
            _ => Vec::new(),
        })
    });
    let ecus = [
        SetupEcu::new(door.manifest(tmp.path(), "door", "Door"), false),
        SetupEcu::new(bcm.manifest(tmp.path(), "bcm", "Bcm"), false),
    ];
    let (simulation, events) = held(&openeac, &ecus, true, 5 * SECOND);
    simulation.start().unwrap();
    assert_eq!(states(&simulation), [EcuState::Running, EcuState::Running]);
    assert_eq!(simulation.played_frames(), Some(vec![])); // every ECU of DOOR is under test
    assert!(simulation.run_until(3 * MS));
    let got = |ecu: &StepEcu| ecu.steps().into_iter().flat_map(|s| s.got).collect::<Vec<_>>();
    let status = (0, 0x120, vec![0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0]);
    assert_eq!(got(&bcm), [status, (0, long | EXTENDED, vec![1, 2])]); // to the other one only
    assert_eq!(got(&door), [(0, 0x200, vec![0x02, 0x34, 0x12, 0x00])]);
    let all = events.all();
    let traced: Vec<_> = all
        .iter()
        .filter_map(|e| match &**e {
            Event::Trace(t) => Some((
                t.dir,
                t.ecu.as_deref(),
                t.network_frame().map(|f| f.name.as_str()),
                t.problem.as_deref(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        traced,
        [
            (Dir::Rx, Some("Door"), Some("DoorStatus"), None),
            (Dir::Rx, Some("Door"), None, Some("unknown")),
            (Dir::Rx, Some("Bcm"), Some("BcmCommand"), None),
        ]
    );
    simulation.stop();
    assert_eq!(simulation.state(), SimState::Stopped);
    assert_eq!(states(&simulation), [EcuState::Stopped, EcuState::Stopped]);
}

/// Its Frames stop, as on a real bus where it died: the Rest of Bus does not
/// take it over (#10), and a note and its state say so.
#[test]
fn an_ecu_under_test_that_ends_mid_run_falls_silent() {
    let Some(openeac) = needs_openeac() else { return };
    for rest_of_bus in [true, false] {
        let tmp = TempDir::new();
        let door = StepEcu::new(tmp.path(), "door", quiet);
        let bcm = StepEcu::new(tmp.path(), "bcm", |s| match s.until_ns {
            5_002_000 => Act::End(Vec::new()),
            _ => Act::Done(Vec::new()),
        });
        let ecus = [
            SetupEcu::new(door.manifest(tmp.path(), "door", "Door"), false),
            SetupEcu::new(bcm.manifest(tmp.path(), "bcm", "Bcm"), false),
        ];
        let (simulation, events) = held(&openeac, &ecus, rest_of_bus, 5 * SECOND);
        simulation.start().unwrap();
        let sent_by = |s: &Simulation| s.ecus().iter().map(|e| (e.frames_sent_by, e.ended_mid_run)).collect::<Vec<_>>();
        assert_eq!(
            sent_by(&simulation),
            [(Some(FramesSentBy::Ecu), false), (Some(FramesSentBy::Ecu), false)]
        );
        assert!(simulation.run_until(200 * MS), "the Door goes on");
        assert_eq!(states(&simulation), [EcuState::Running, EcuState::Closed]);
        assert_eq!(sent_by(&simulation), [(Some(FramesSentBy::Ecu), false), (None, true)]);
        assert!(door.steps().iter().all(|s| s.got.is_empty())); // a BcmCommand would be due every 50 ms
        let mut note = "bcm: its step pipes closed: its Frames are no longer sent".to_string();
        if rest_of_bus {
            assert_eq!(simulation.played_frames(), Some(vec![]));
            note += " (the Rest of Bus does not take over an ECU under test that ends)";
        }
        assert!(events.has_note(&note), "{:?}", events.notes());
        assert!(!simulation.wait(Duration::ZERO)); // the Door still runs
        simulation.stop();
        assert!(simulation.ecus().iter().all(|e| e.frames_sent_by.is_none())); // stopped: nothing sends
    }
}

#[test]
fn an_ecu_that_exits_before_it_can_be_reached_fails_at_once() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    let command = ["sh", "-c", "echo 'no pipes for you'; exit 4"];
    change_json(&manifest, serde_json::json!({ "command": command }));
    let (simulation, events) = held(&openeac, &[SetupEcu::new(&manifest, false)], true, 30 * SECOND);
    let started = Instant::now();
    simulation.start().unwrap();
    assert!(started.elapsed() < 5 * SECOND); // not the 30 s connect timeout
    let door = &simulation.ecus()[0];
    assert_eq!((door.state, door.failure), (EcuState::Failed, Some(Failure::Start)));
    let reason = "cannot reach it through its step pipes: its command exited with status 4";
    assert_eq!(door.reason.as_deref(), Some(reason));
    assert!(simulation.wait(SECOND));
    simulation.stop();
    until(SECOND, || {
        let all = events.all();
        let mut lines = all
            .iter()
            .filter(|e| matches!(&***e, Event::Console { line, .. } if line == "no pipes for you"));
        lines.next().is_some()
    });
}

#[test]
fn stop_aborts_a_start_that_waits_for_an_ecu() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    let (simulation, events) = held(&openeac, &[SetupEcu::new(&manifest, false)], true, 30 * SECOND);
    let s = simulation.clone();
    let starting = std::thread::spawn(move || s.start());
    until(5 * SECOND, || simulation.ecus()[0].state == EcuState::Starting);
    let asked = Instant::now();
    simulation.stop();
    let _ = starting.join().unwrap();
    assert!(asked.elapsed() < 5 * SECOND);
    assert_eq!(simulation.state(), SimState::Stopped);
    assert!(events.has_note("door: the manifest has no command: attaching to the running ECU"));
}

#[test]
fn a_simulation_can_start_again() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let ecus = [SetupEcu::new(door.manifest(tmp.path(), "door", "Door"), true)];
    let (simulation, _events) = held(&openeac, &ecus, true, 5 * SECOND);
    simulation.start().unwrap();
    let error = simulation.start().unwrap_err().to_string();
    assert!(error.contains("is running"), "{error}");
    assert!(simulation.run_until(5 * MS));
    simulation.stop();
    simulation.start().unwrap();
    assert_eq!(states(&simulation), [EcuState::Running], "{:?}", simulation.ecus());
    assert_eq!(simulation.simulation_time(), Duration::ZERO);
    assert!(simulation.run_until(2 * MS));
    simulation.stop();
    assert_eq!(door.steps().len(), 7);
}

#[test]
fn the_info_of_a_simulation() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    let simulation = SimulationSetup::new(vec![SetupEcu::new(&manifest, false)])
        .with_network(body_star(&openeac), None)
        .create(5 * SECOND)
        .unwrap();
    let info = simulation.info();
    assert_eq!(info.state, SimState::Stopped);
    assert_eq!(info.network_name, "BODY");
    assert!(info.rest_of_bus);
    let door = &info.ecus[0];
    assert_eq!(info.ecus.len(), 1);
    assert_eq!(
        (door.application.as_str(), door.ecu.as_str(), door.manifest.as_path()),
        ("door", "Door", manifest.as_path())
    );
    assert!(door.attach); // no command
    assert_eq!(door.buses, ["Body"]);
    assert_eq!(door.state, EcuState::Stopped);
    assert_eq!(
        (door.reason.as_deref(), door.failure, door.frames_sent_by, door.ended_mid_run),
        (None, None, None, false)
    );
}

#[test]
fn an_ecu_under_test_that_cannot_start_is_played_by_the_rest_of_bus() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let b = write_manifest(tmp.path(), &["Body"], "Bcm", None, "bcm.ecu.json");
    change_json(&b, serde_json::json!({"application": "bcm", "command": ["./missing-run"]}));
    let ecus = [
        SetupEcu::new(door.manifest(tmp.path(), "door", "Door"), false),
        SetupEcu::new(&b, false),
    ];
    let (simulation, events) = held(&openeac, &ecus, true, 5 * SECOND);
    simulation.start().unwrap();
    assert_eq!(states(&simulation), [EcuState::Running, EcuState::Failed]);
    assert!(simulation.run_until(60 * MS));
    let got: Vec<u32> = door.steps().iter().flat_map(|s| s.got.iter().map(|f| f.1)).collect();
    assert_eq!(got, [0x200, 0x200]); // the Bcm's BcmCommand
    for note in [
        "bcm: cannot start: No such file or directory",
        "bcm: not running: the Rest of Bus plays ECU Bcm",
    ] {
        assert!(events.has_note(note), "{:?}", events.notes());
    }
    assert_eq!(simulation.ecus()[1].frames_sent_by, Some(FramesSentBy::RestOfBus));
    simulation.stop();
}

/// The Rest of Bus plays only buses with an ECU under test running.
#[test]
fn an_ecu_that_cannot_start_is_not_played_where_no_ecu_under_test_runs() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let b = write_manifest(tmp.path(), &["Body"], "Bcm", None, "bcm.ecu.json");
    change_json(&b, serde_json::json!({"command": ["./missing-run"]}));
    let (simulation, events) = held(&openeac, &[SetupEcu::new(&b, false)], true, 5 * SECOND);
    simulation.start().unwrap();
    let bcm = &simulation.ecus()[0];
    assert_eq!((bcm.state, bcm.frames_sent_by), (EcuState::Failed, None));
    until(SECOND, || {
        events.has_note("bus Body has no ECU under test running: its Frames are not played")
    });
    assert!(!events.notes().iter().any(|n| n.contains("the Rest of Bus plays")));
    simulation.stop();
}

/// Once stopped, the Simulation waits a second for a subscriber that does not
/// read, then goes on without it: the next event it gets says how many it lost.
#[test]
fn a_subscriber_too_far_behind_a_stop_is_told_how_many_events_it_lost() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    let (simulation, seen) = held(&openeac, &[SetupEcu::new(&manifest, false)], true, 30 * SECOND);
    let behind = simulation.subscribe(1); // room for one event
    let start = |simulation: &Arc<Simulation>| {
        let s = simulation.clone();
        std::thread::spawn(move || s.start())
    };
    let first = start(&simulation);
    until(5 * SECOND, || !seen.all().is_empty());
    simulation.stop();
    let _ = first.join().unwrap();
    let lost = seen.all().len() as u64 - 1;
    assert!(matches!(*behind.events.recv().unwrap(), Event::Simulation(SimState::Starting)));
    let again = start(&simulation);
    match &*behind.events.recv().unwrap() {
        Event::Lagged(n) => assert_eq!(*n, lost),
        other => panic!("{other:?}"),
    }
    simulation.unsubscribe(behind.id);
    while behind.events.recv().is_ok() {} // unsubscribed: the channel ends
    simulation.stop();
    let _ = again.join().unwrap();
}

// How a Simulation and its ECUs under test end (docs/design/simulation.md, States and Ending)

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

// An ECU started from its command (docs/design/simulation.md): its console, whose
// last 200 lines are kept, and the note, as the command line shows it
// (`netsim: door: starting …/door-run`)

#[test]
fn a_simulation_keeps_the_last_200_console_lines_of_an_ecu_in_order() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    // 250 lines, then it ends without its step pipes: it cannot start, but
    // its console is read to the end.
    let script = "i=0; while [ $i -lt 250 ]; do echo line$i; i=$((i+1)); done; exit 4";
    change_json(&manifest, serde_json::json!({ "command": ["sh", "-c", script] }));
    let simulation = SimulationSetup::new(vec![SetupEcu::new(&manifest, false)])
        .with_network(door_star(&openeac), None)
        .create(Duration::from_secs(30))
        .unwrap();
    simulation.start().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let console = loop {
        let console = simulation.console("door");
        if console.last().map(String::as_str) == Some("line249") || Instant::now() > deadline {
            break console;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    simulation.stop();
    let expected: Vec<String> = (50..250).map(|i| format!("line{i}")).collect();
    assert_eq!(console, expected);
    assert!(simulation.console("no such application").is_empty());
}

#[test]
fn a_started_ecu_is_noted_with_its_command() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    // It exits at once: the start fails, after the note.
    change_json(&manifest, serde_json::json!({"command": ["sh", "-c", "exit 0"]}));
    let simulation = SimulationSetup::new(vec![SetupEcu::new(&manifest, false)])
        .with_network(door_star(&openeac), None)
        .create(Duration::from_secs(5))
        .unwrap();
    let subscription = simulation.subscribe(1024);
    let _ = simulation.start();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut notes = Vec::new();
    while !notes.iter().any(|n: &String| n.starts_with("door: starting ")) {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(event) = subscription.events.recv_timeout(left) else {
            panic!("no starting note: {notes:?}")
        };
        if let Event::Note { text, .. } = &*event {
            notes.push(text.clone());
        }
    }
    simulation.stop();
    assert!(notes.contains(&"door: starting sh -c exit 0".to_string()), "{notes:?}");
}
