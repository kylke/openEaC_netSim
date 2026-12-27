// SPDX-License-Identifier: Apache-2.0
//! A Simulation that follows the clock of its outside connection
//! (docs/design/simulation-time.md, The outside), with a fake kind whose
//! outside is the test, and fake ECUs on real pipes.

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use common::{body_star, door_star, needs_openeac, Act, StepEcu, TempDir};
use netsim_core::connection::{ConnectionEvents, ConnectionKind, NextStep, OutsideConnection, OutsideFrame, SetupConnection, SharedBus};
use netsim_core::simulation::{Event, SetupEcu, SimState, Simulation, SimulationSetup, SimulationTime, Subscription};
use netsim_core::trace::Dir;

const SECOND: Duration = Duration::from_secs(1);
const MS: Duration = Duration::from_millis(1);

type Script = dyn FnMut(usize, &Outside) -> NextStep + Send;

#[derive(Default)]
struct State {
    events: Option<ConnectionEvents>,
    /// (the step it was sent in, bus, id).
    sent: Vec<(usize, String, u32)>,
    /// The steps asked for so far.
    steps: usize,
    step: Option<Duration>,
    closed: usize,
}

/// A kind with a clock: a script says what happens before each step begins.
#[derive(Clone)]
struct Outside {
    state: Arc<Mutex<State>>,
    script: Arc<Mutex<Box<Script>>>,
    /// While false, no step begins.
    grants: Arc<(Mutex<bool>, Condvar)>,
}

impl Outside {
    fn new(script: impl FnMut(usize, &Outside) -> NextStep + Send + 'static) -> Outside {
        Outside {
            state: Arc::default(),
            script: Arc::new(Mutex::new(Box::new(script))),
            grants: Arc::new((Mutex::new(true), Condvar::new())),
        }
    }

    fn kinds(&self) -> Vec<Arc<dyn ConnectionKind>> {
        vec![Arc::new(self.clone())]
    }

    fn receive(&self, bus: &str, can_id: u32, data: &[u8], time: Duration) {
        let events = self.state.lock().unwrap().events.clone().unwrap();
        let frame = OutsideFrame {
            can_id,
            extended: false,
            remote: false,
            fd: false,
            data,
            time_ns: time.as_nanos() as u64,
        };
        events.received(bus, &frame);
    }

    fn sent(&self) -> Vec<(usize, u32)> {
        self.state.lock().unwrap().sent.iter().map(|(step, _, id)| (*step, *id)).collect()
    }

    fn grant(&self, on: bool) {
        *self.grants.0.lock().unwrap() = on;
        self.grants.1.notify_all();
    }
}

impl ConnectionKind for Outside {
    fn name(&self) -> &str {
        "lab"
    }

    fn check(&self, _setup: &SetupConnection) -> Result<(), String> {
        Ok(())
    }

    fn open(&self, _setup: &SetupConnection, _events: ConnectionEvents) -> Result<Box<dyn OutsideConnection>, String> {
        panic!("opened without its clock");
    }

    fn has_clock(&self) -> bool {
        true
    }

    fn open_with_clock(
        &self,
        _setup: &SetupConnection,
        events: ConnectionEvents,
        step: Duration,
    ) -> Result<Box<dyn OutsideConnection>, String> {
        let mut state = self.state.lock().unwrap();
        state.events = Some(events);
        state.step = Some(step);
        state.steps = 0;
        drop(state);
        Ok(Box::new(self.clone()))
    }
}

impl OutsideConnection for Outside {
    fn send(&self, bus: &str, can_id: u32, _data: &[u8], _extended: bool) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let step = state.steps - 1;
        state.sent.push((step, bus.to_string(), can_id));
        if can_id == 0x121 {
            return Err("no room".into());
        }
        Ok(())
    }

    fn next_step(&self, go_on: &mut dyn FnMut() -> bool) -> NextStep {
        let mut grants = self.grants.0.lock().unwrap();
        while !*grants {
            if !go_on() {
                return NextStep::GaveUp;
            }
            grants = self.grants.1.wait_timeout(grants, Duration::from_millis(5)).unwrap().0;
        }
        drop(grants);
        let step = {
            let mut state = self.state.lock().unwrap();
            state.steps += 1;
            state.steps - 1
        };
        (self.script.lock().unwrap())(step, self)
    }

    fn close(&self) {
        self.state.lock().unwrap().closed += 1;
    }
}

fn shares(kind: &str, ecus: &[&str]) -> SetupConnection {
    SetupConnection {
        kind: kind.into(),
        buses: vec![SharedBus {
            bus: "Body".into(),
            name: None,
        }],
        ecus: ecus.iter().map(|e| e.to_string()).collect(),
        settings: Default::default(),
    }
}

/// `None` without openEaC.
fn setup(manifests: &[PathBuf], ecus_outside: &[&str]) -> Option<SimulationSetup> {
    let ecus = manifests.iter().map(|m| SetupEcu::new(m, false)).collect();
    Some(SimulationSetup {
        connections: vec![shares("lab", ecus_outside)],
        ..SimulationSetup::new(ecus).with_network(door_star(&needs_openeac()?), None)
    })
}

fn start(setup: &SimulationSetup, outside: &Outside, time: SimulationTime) -> (Simulation, Subscription) {
    let simulation = setup.create_in_simulation_time(5 * SECOND, time, &outside.kinds()).unwrap();
    let events = simulation.subscribe(1 << 16);
    simulation.start().unwrap();
    (simulation, events)
}

fn lasting(duration: Duration) -> SimulationTime {
    SimulationTime {
        duration: Some(duration),
        ..SimulationTime::default()
    }
}

/// The Trace, as (simulation time, who sent it, its id), and the notes.
fn told(events: &Subscription) -> (Vec<(u64, Dir, u32)>, Vec<String>) {
    let (mut trace, mut notes) = (Vec::new(), Vec::new());
    for event in events.events.try_iter() {
        match &*event {
            Event::Trace(t) => trace.push((t.sim_us.unwrap(), t.dir, t.frame.can_id)),
            Event::Note { text, .. } => notes.push(text.clone()),
            _ => {}
        }
    }
    (trace, notes)
}

fn has(notes: &[String], text: &str) -> bool {
    notes.iter().any(|n| n.contains(text))
}

fn ids(ecu: &StepEcu) -> Vec<Vec<u32>> {
    ecu.steps().iter().map(|s| s.got.iter().map(|f| f.1).collect()).collect()
}

/// Whatever the order the tools' Frames arrive in, and whether one sent at T
/// comes before or after the step that begins at T.
#[test]
fn frames_from_outside_count_from_the_next_step_in_a_fixed_order() {
    for early in [false, true] {
        let tmp = TempDir::new();
        let door = StepEcu::new(tmp.path(), "door", |_| Act::Done(Vec::new()));
        let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], &["Bcm"]) else {
            return;
        };
        let outside = Outside::new(move |step, outside| {
            // two tools send at 1 ms: that comes before netsim has begun its step, or after
            let frames: &[(u32, u32)] = match (step, early) {
                (1, true) => &[(0x200, 1), (0x201, 1), (0x300, 0)],
                (1, false) => &[(0x300, 0)],
                (2, false) => &[(0x201, 1), (0x200, 1)],
                _ => &[],
            };
            for (id, sent) in frames {
                outside.receive("Body", *id, &[1, 0, 0, 0], *sent * MS);
            }
            NextStep::Started
        });
        let (simulation, events) = start(&setup, &outside, lasting(5 * MS));
        assert!(simulation.wait(10 * SECOND));
        simulation.stop();
        assert_eq!(ids(&door), [vec![], vec![0x300], vec![0x200, 0x201], vec![], vec![]]);
        let (trace, _) = told(&events);
        assert_eq!(trace, [(0, Dir::Ext, 0x300), (1_000, Dir::Ext, 0x200), (1_000, Dir::Ext, 0x201)]);
        assert!(outside.sent().is_empty(), "{:?}", outside.sent()); // not back to where they came from
    }
}

#[test]
fn what_the_ecus_and_the_rest_of_bus_send_goes_outside_in_the_step_after() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |s| {
        Act::Done(match s.until_ns {
            // at 1.5 ms, in step 1
            2_002_000 => vec![(0, 0x120, vec![2, 1, 0, 0, 0, 0, 0, 0], 1_502), (0, 0x121, vec![1, 0], 1_602)],
            _ => Vec::new(),
        })
    });
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], &[]) else {
        return;
    };
    let outside = Outside::new(|_, _| NextStep::Started);
    let time = SimulationTime {
        step: MS,
        ..lasting(3 * MS)
    };
    let (simulation, events) = start(&setup, &outside, time);
    assert!(simulation.wait(10 * SECOND));
    assert!(!simulation.clock_broke());
    simulation.stop();
    // the Rest of Bus plays the Bcm from 1 ms
    assert_eq!(outside.sent(), [(1, 0x200), (2, 0x120), (2, 0x121)]);
    let (_, notes) = told(&events);
    assert!(has(&notes, "lab: bus Body: cannot send: no room"), "{notes:?}");
    let state = outside.state.lock().unwrap();
    assert_eq!((state.step, state.steps, state.closed), (Some(MS), 4, 1));
}

/// Neither runs ahead: the ECUs stand while the outside is not done.
#[test]
fn the_simulation_waits_for_the_outside_and_says_so() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |_| Act::Done(Vec::new()));
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], &["Bcm"]) else {
        return;
    };
    let outside = Outside::new(|step, outside| {
        if step == 3 {
            outside.grant(false); // after this one
        }
        NextStep::Started
    });
    let (simulation, events) = start(&setup, &outside, lasting(10 * MS));
    let deadline = Instant::now() + 10 * SECOND;
    while simulation.waits_for().as_deref() != Some("lab") {
        assert!(Instant::now() < deadline);
        std::thread::sleep(5 * MS);
    }
    assert_eq!((simulation.simulation_time(), door.steps().len()), (Some(4 * MS), 4));
    outside.grant(true);
    assert!(simulation.wait(10 * SECOND));
    assert_eq!(simulation.waits_for(), None);
    simulation.stop();
    let (_, notes) = told(&events);
    let waits = "lab: the Simulation waits for the outside tools, at 0.004000 s: one has not finished its step";
    assert!(has(&notes, waits) && has(&notes, "lab: the Simulation goes on after "), "{notes:?}");
    // and stop() does not wait for it
    outside.grant(false);
    simulation.start().unwrap();
    simulation.stop();
    assert_eq!(simulation.state(), SimState::Stopped);
}

#[test]
fn the_outside_ends_or_breaks_the_run() {
    for (end, note) in [
        (NextStep::Ended, "lab: the outside ended the run, at 0.003000 s"),
        (NextStep::Broken("gone".into()), "lab: the run cannot go on, at 0.003000 s: gone"),
    ] {
        let tmp = TempDir::new();
        // its last Frame, in the last Step, is told
        let door = StepEcu::new(tmp.path(), "door", |s| {
            Act::Done(match s.until_ns {
                3_002_000 => vec![(0, 0x120, vec![0; 8], 2_502)],
                _ => Vec::new(),
            })
        });
        let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], &["Bcm"]) else {
            return;
        };
        let last = end.clone();
        let outside = Outside::new(move |step, _| if step < 3 { NextStep::Started } else { last.clone() });
        let (simulation, events) = start(&setup, &outside, SimulationTime::default());
        assert!(simulation.wait(10 * SECOND));
        assert_eq!(simulation.clock_broke(), end != NextStep::Ended);
        simulation.stop();
        let (trace, notes) = told(&events);
        assert!(has(&notes, note), "{notes:?}");
        assert_eq!(trace, [(2_500, Dir::Rx, 0x120)]);
    }
}

/// Standing still in the middle of a step does not ask for another one.
#[test]
fn a_run_until_and_a_duration_may_end_within_a_step() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |_| Act::Done(Vec::new()));
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], &["Bcm"]) else {
        return;
    };
    let outside = Outside::new(|_, _| NextStep::Started);
    let time = SimulationTime {
        step: 2 * MS,
        held: true,
        ..lasting(5 * MS)
    };
    let (simulation, _events) = start(&setup, &outside, time);
    let steps = || outside.state.lock().unwrap().steps;
    assert!(simulation.run_until(MS));
    assert_eq!(steps(), 1);
    assert!(simulation.run_until(2 * MS));
    assert_eq!(steps(), 2); // to know what was sent up to there
    assert!(!simulation.run_until(SECOND));
    assert_eq!(simulation.simulation_time(), Some(5 * MS));
    simulation.stop();
    let until: Vec<u64> = door.steps().iter().map(|s| s.until_ns).collect();
    assert_eq!(until, [1_002_000, 2_002_000, 4_002_000, 5_002_000]);
    assert_eq!(steps(), 3);
}

#[test]
fn the_rest_of_bus_plays_for_the_outside_alone() {
    let Some(openeac) = needs_openeac() else { return };
    let setup = SimulationSetup {
        connections: vec![shares("lab", &["Bcm"])],
        ..SimulationSetup::new(Vec::new()).with_network(body_star(&openeac), None)
    };
    let outside = Outside::new(|_, _| NextStep::Started);
    let (simulation, _events) = start(&setup, &outside, lasting(250 * MS));
    assert!(simulation.wait(10 * SECOND));
    simulation.stop();
    let sent = outside.sent();
    assert!(sent.len() > 2 && sent.iter().all(|(_, id)| *id != 0x200), "{sent:?}");
    assert_eq!(sent[0].0, 1);
}

#[test]
fn only_one_connection_with_a_clock_can_be_followed() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |_| Act::Done(Vec::new()));
    let Some(mut setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], &[]) else {
        return;
    };
    let kinds = Outside::new(|_, _| NextStep::Started).kinds();
    let refused = |setup: &SimulationSetup, kinds: &[Arc<dyn ConnectionKind>]| {
        let made = setup.create_in_simulation_time(SECOND, SimulationTime::default(), kinds);
        made.err().unwrap().to_string()
    };
    assert_eq!(
        refused(&setup, &[]),
        "connections[0]: this netsim has no outside connection of kind `lab`"
    );
    let two = r#"load("NETWORK", "bus", "network")
TWO = network(language = 1, contributor = "oem", buses = [bus(name = b, bitrate = 500000) for b in ["Body", "Rear"]], ecus = ["Door"], frames = [])
"#;
    let star = common::network_star(&needs_openeac().unwrap());
    let network = tmp.write("two.star", &two.replace("NETWORK", star.to_str().unwrap()));
    let mut second = shares("lab", &[]);
    second.buses[0].bus = "Rear".into();
    setup.connections.push(second);
    let setup = setup.with_network(network, None);
    let error = refused(&setup, &kinds);
    let one = "connections[1]: in simulation time there can be only one: the Simulation follows its clock";
    assert_eq!(error, one);
}

#[test]
fn it_ends_when_no_ecu_under_test_starts() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |_| Act::Done(Vec::new()));
    let manifest = door.manifest(tmp.path(), "door", "Door");
    let mut step: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
    step["step"]["command"] = serde_json::json!(["false"]);
    step["step"]["in"] = "none.in".into();
    step["step"]["out"] = "none.out".into();
    std::fs::write(&manifest, step.to_string()).unwrap();
    let Some(setup) = setup(&[manifest], &[]) else { return };
    let outside = Outside::new(|_, _| NextStep::Started);
    let (simulation, events) = start(&setup, &outside, lasting(250 * MS));
    assert!(simulation.wait(5 * SECOND));
    assert!(!simulation.run_until(MS));
    simulation.stop();
    let (_, notes) = told(&events);
    assert!(has(&notes, "door: "), "{notes:?}");
}
