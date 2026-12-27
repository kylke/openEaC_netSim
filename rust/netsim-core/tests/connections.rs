// SPDX-License-Identifier: Apache-2.0
//! Outside connections (adr/0006; docs/design/simulation.md, Outside
//! connections), with a fake kind that needs nothing outside the test.

mod common;

use std::path::Path;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use common::{door_star, needs_openeac, network_star, Act, FakeStep, StepEcu, TempDir};
use netsim_core::connection::{ConnectionEvents, ConnectionKind, NextStep, OutsideConnection, OutsideFrame, SetupConnection, SharedBus};
use netsim_core::simulation::{EcuState, Event, SetupEcu, SimState, Simulation, SimulationSetup, SimulationTime};
use netsim_core::trace::{Dir, Entry};

const SECOND: Duration = Duration::from_secs(1);
const MS: Duration = Duration::from_millis(1);

/// (bus, id, data, extended) of a Frame netsim sent outside.
type Sent = (String, u32, Vec<u8>, bool);

#[derive(Default)]
struct State {
    events: Option<ConnectionEvents>,
    sent: Vec<Sent>,
    opened: usize,
    closed: usize,
}

/// A kind of connection whose outside is the test, and always done with its step.
#[derive(Default, Clone)]
struct Fake {
    state: Arc<Mutex<State>>,
    /// What `open` fails with.
    refuses: Option<String>,
    /// `open` waits while it is true.
    stuck: Arc<(Mutex<bool>, Condvar)>,
}

impl ConnectionKind for Fake {
    fn name(&self) -> &str {
        "fake"
    }

    fn check(&self, setup: &SetupConnection) -> Result<(), String> {
        match setup.settings.keys().find(|k| *k != "speed") {
            Some(key) => Err(format!("unknown key `{key}`")),
            None => Ok(()),
        }
    }

    fn open(&self, _setup: &SetupConnection, events: ConnectionEvents, _step: Duration) -> Result<Box<dyn OutsideConnection>, String> {
        let (stuck, changed) = &*self.stuck;
        drop(changed.wait_while(stuck.lock().unwrap(), |s| *s).unwrap());
        if let Some(error) = &self.refuses {
            return Err(error.clone());
        }
        let mut state = self.state.lock().unwrap();
        state.events = Some(events);
        state.opened += 1;
        Ok(Box::new(self.clone()))
    }
}

impl OutsideConnection for Fake {
    fn send(&self, bus: &str, can_id: u32, data: &[u8], extended: bool) -> Result<(), String> {
        let sent = (bus.to_string(), can_id, data.to_vec(), extended);
        self.state.lock().unwrap().sent.push(sent);
        Ok(())
    }

    fn next_step(&self, _go_on: &mut dyn FnMut() -> bool) -> NextStep {
        NextStep::Started
    }

    fn close(&self) {
        self.state.lock().unwrap().closed += 1;
    }
}

impl Fake {
    fn stick(&self, stuck: bool) {
        *self.stuck.0.lock().unwrap() = stuck;
        self.stuck.1.notify_all();
    }

    fn sent(&self) -> Vec<Sent> {
        self.state.lock().unwrap().sent.clone()
    }

    /// A Frame arrives from outside.
    fn receive(&self, bus: &str, frame: OutsideFrame) {
        let events = self.state.lock().unwrap().events.clone().expect("an open connection");
        events.received(bus, &frame);
    }

    fn kinds(&self) -> Vec<Arc<dyn ConnectionKind>> {
        vec![Arc::new(self.clone())]
    }
}

fn can(can_id: u32, data: &[u8]) -> OutsideFrame<'_> {
    OutsideFrame {
        can_id,
        extended: false,
        remote: false,
        fd: false,
        data,
        time_ns: 0,
    }
}

fn shares(buses: &[(&str, Option<&str>)], ecus: &[&str]) -> SetupConnection {
    SetupConnection {
        kind: "fake".into(),
        buses: buses
            .iter()
            .map(|(bus, name)| SharedBus {
                bus: bus.to_string(),
                name: name.map(str::to_string),
            })
            .collect(),
        ecus: ecus.iter().map(|e| e.to_string()).collect(),
        settings: Default::default(),
    }
}

fn until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + 5 * SECOND;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Events(mpsc::Receiver<Arc<Event>>, Vec<Arc<Event>>);

impl Events {
    fn new(simulation: &Simulation) -> Events {
        Events(simulation.subscribe(1 << 16).events, Vec::new())
    }

    fn all(&mut self) -> &[Arc<Event>] {
        self.1.extend(self.0.try_iter());
        &self.1
    }

    fn notes(&mut self) -> Vec<String> {
        let notes = self.all().iter().filter_map(|e| match &**e {
            Event::Note { text, .. } => Some(text.clone()),
            _ => None,
        });
        notes.collect()
    }

    fn outside(&mut self) -> Vec<Entry> {
        let entries = self.all().iter().filter_map(|e| match &**e {
            Event::Trace(entry) if entry.dir == Dir::Ext => Some(entry.clone()),
            _ => None,
        });
        entries.collect()
    }
}

fn quiet(_: &FakeStep) -> Act {
    Act::Done(Vec::new())
}

/// The Simulation, which stands still until `run_until`, and its events.
fn held(setup: &SimulationSetup, fake: &Fake) -> (Arc<Simulation>, Events) {
    let time = SimulationTime {
        held: true,
        ..SimulationTime::default()
    };
    let simulation = Arc::new(setup.create_with(5 * SECOND, time, &fake.kinds()).unwrap());
    let events = Events::new(&simulation);
    (simulation, events)
}

/// A setup with the Door under test (a fake ECU), on the Door's network.
fn door(
    tmp: &TempDir,
    openeac: &Path,
    connections: Vec<SetupConnection>,
    act: impl FnMut(&FakeStep) -> Act + Send + 'static,
) -> (StepEcu, SimulationSetup) {
    let door = StepEcu::new(tmp.path(), "door", act);
    let setup = SimulationSetup {
        connections,
        ..SimulationSetup::new(vec![SetupEcu::new(door.manifest(tmp.path(), "door", "Door"), false)]).with_network(door_star(openeac), None)
    };
    (door, setup)
}

/// What an ECU got so far: (its id, its data).
fn got(ecu: &StepEcu) -> Vec<(u32, Vec<u8>)> {
    let frames = ecu.steps().into_iter().flat_map(|s| s.got);
    frames.map(|(_, id, data)| (id, data)).collect()
}

/// What the ECU under test and an outside tool playing the Bcm see of each
/// other, and the Rest of Bus leaving the Bcm out.
#[test]
fn frames_go_both_ways_and_the_ecu_played_outside_is_left_out() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let shared = vec![shares(&[("Body", Some("CAN1"))], &["Bcm"])];
    let (door, setup) = door(&tmp, &openeac, shared, |s| {
        Act::Done(match s.until_ns {
            1_002_000 => vec![(0, 0x120, vec![1, 2, 3, 4, 5, 6, 7, 8], 102)],
            _ => Vec::new(),
        })
    });
    let (simulation, mut events) = held(&setup, &fake);
    simulation.start().unwrap();
    assert_eq!(simulation.played_frames(), Some(vec![])); // the Bcm is played outside
    let notes = events.notes();
    assert!(notes.contains(&"fake: sharing bus Body as CAN1".to_string()), "{notes:?}");
    assert!(notes.contains(&"fake: played outside: Bcm".to_string()), "{notes:?}");

    assert!(simulation.run_until(3 * MS));
    assert_eq!(fake.sent(), [("Body".to_string(), 0x120, vec![1, 2, 3, 4, 5, 6, 7, 8], false)]);

    fake.receive("Body", can(0x200, &[2, 0, 0, 0]));
    assert!(simulation.run_until(5 * MS));
    assert_eq!(got(&door), [(0x200, vec![2, 0, 0, 0])]);
    let entries = events.outside();
    assert_eq!(entries.len(), 1);
    let e = &entries[0];
    assert_eq!((e.problem.clone(), e.ecu.clone(), e.time_us()), (None, None, None));
    assert!(
        e.to_json().starts_with("{\"dir\": \"ext\", \"bus\": \"Body\", \"ecu\": null"),
        "{}",
        e.to_json()
    );
    let text = e.text();
    assert!(
        text.starts_with("sim ") && text.contains("  ext Body 0x200 BcmCommand  LockRequest=2"),
        "{text}"
    );
    assert_eq!(fake.sent().len(), 1); // what came from outside does not go back there
    simulation.stop();
    assert_eq!(fake.state.lock().unwrap().closed, 1);
}

/// The Rest of Bus reaches the outside as it reaches the ECUs under test.
#[test]
fn the_rest_of_bus_goes_outside_too() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (door, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &[])], quiet);
    let (simulation, _events) = held(&setup, &fake);
    simulation.start().unwrap();
    assert!(simulation.run_until(60 * MS));
    let ids = |frames: Vec<u32>| assert_eq!(frames, [0x200, 0x200]);
    ids(fake.sent().iter().map(|f| f.1).collect());
    ids(got(&door).iter().map(|f| f.0).collect());
    simulation.stop();
}

/// Delivered and flagged: a real bus would carry them.
#[test]
fn frames_that_contradict_the_network_are_delivered_with_their_problem() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (door, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])], quiet);
    let (simulation, mut events) = held(&setup, &fake);
    simulation.start().unwrap();
    fake.receive("Body", can(0x555, &[0xab]));
    fake.receive("Body", can(0x200, &[1]));
    fake.receive("Body", can(0x121, &[1, 0])); // the Door's, which is not played outside
    assert!(simulation.run_until(3 * MS));
    assert_eq!(got(&door).len(), 3);
    let problems: Vec<_> = events.outside().iter().map(|e| e.problem.clone().unwrap()).collect();
    // sent at the same time: by their ids
    assert_eq!(problems, ["sent by Door in the network", "length 1, expected 4", "unknown"]);
    simulation.stop();
}

/// Dropped, with a note for the first and the count at the end.
#[test]
fn what_is_no_classic_can_data_frame_is_dropped_and_counted() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (door, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])], quiet);
    let (simulation, mut events) = held(&setup, &fake);
    simulation.start().unwrap();
    for _ in 0..3 {
        fake.receive(
            "Body",
            OutsideFrame {
                fd: true,
                ..can(0x200, &[0; 4])
            },
        );
    }
    fake.receive("Body", can(0x200, &[0; 9])); // longer than classic CAN: the same
    fake.receive(
        "Body",
        OutsideFrame {
            remote: true,
            ..can(0x200, &[])
        },
    );
    fake.receive("Body", can(0x800, &[])); // an 11-bit id has none so high
    fake.receive("Body", can(0x200, &[7, 0, 0, 0]));
    assert!(simulation.run_until(3 * MS));
    assert_eq!(got(&door), [(0x200, vec![7, 0, 0, 0])]);
    simulation.stop();
    assert_eq!(events.outside().len(), 1);
    let notes = events.notes();
    let of = |text: &str| notes.iter().filter(|n| n.contains(text)).count();
    assert_eq!(of("fake: bus Body: dropped a CAN FD frame"), 1, "{notes:?}"); // once, not four times
    assert_eq!(of("fake: bus Body: 4 dropped: a CAN FD frame"), 1, "{notes:?}");
    assert_eq!(of("fake: bus Body: 1 dropped: a remote frame"), 1, "{notes:?}");
    assert_eq!(of("fake: bus Body: 1 dropped: a Frame whose id is out of range"), 1, "{notes:?}");
}

#[test]
fn a_connection_that_cannot_open_stops_the_simulation_from_starting() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake {
        refuses: Some("nobody there".into()),
        ..Fake::default()
    };
    let (door, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])], quiet);
    let (simulation, mut events) = held(&setup, &fake);
    assert_eq!(simulation.start().unwrap_err().to_string(), "fake: nobody there");
    assert_eq!(simulation.state(), SimState::Stopped);
    assert!(simulation.wait(Duration::ZERO));
    assert!(events.notes().contains(&"fake: nobody there".to_string()));
    assert_eq!((simulation.ecus()[0].state, door.steps().len()), (EcuState::Stopped, 0));
    // not started
}

/// The Door on the first of three buses.
fn three_buses(tmp: &TempDir, openeac: &Path, connections: Vec<SetupConnection>) -> (StepEcu, SimulationSetup) {
    let network = tmp.write(
        "three.star",
        &format!(
            r#"load("{}", "bus", "frame", "network", "signal")
THREE = network(
    language = 1,
    contributor = "oem",
    buses = [bus(name = b, bitrate = 500000) for b in ["Body", "Chassis", "Rear"]],
    ecus = ["Door", "Bcm"],
    frames = [
        frame(name = b + "Speed", bus = b, id = 0x100, sender = "Bcm", length = 1, send = "periodic", period_ms = 10, signals = [
            signal(name = "Speed" + b, start_bit = 0, bits = 8, receivers = ["Door"]),
        ])
        for b in ["Body", "Chassis", "Rear"]
    ],
)
"#,
            network_star(openeac).display()
        ),
    );
    let (door, setup) = door(tmp, openeac, connections, quiet);
    (door, setup.with_network(network, None))
}

/// An ECU played outside is silent on the buses its connection does not share:
/// a note says so for each that is played.
#[test]
fn an_ecu_played_outside_is_silent_on_a_bus_not_shared() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (_door, setup) = three_buses(&tmp, &openeac, vec![shares(&[("Chassis", None)], &["Bcm"])]);
    let (simulation, mut events) = held(&setup, &fake);
    simulation.start().unwrap();
    let notes = events.notes();
    let silent: Vec<_> = notes.iter().filter(|n| n.contains("is not played on")).collect();
    assert_eq!(silent, ["fake: Bcm is not played on bus Body, which fake does not share"]);
    simulation.stop();
}

/// Stopped while its connection opens: no ECU under test is started.
#[test]
fn a_stop_while_a_connection_opens_starts_no_ecu() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    fake.stick(true);
    let (_door, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &[])], quiet);
    let (simulation, mut events) = held(&setup, &fake);
    let starting = simulation.clone();
    let start = std::thread::spawn(move || starting.start().unwrap());
    until(|| simulation.state() == SimState::Starting);
    simulation.abort();
    fake.stick(false);
    start.join().unwrap();
    simulation.stop();
    let state = fake.state.lock().unwrap();
    assert!(state.opened <= 1, "{}", state.opened); // none, when stopped before it
    assert_eq!(state.opened, state.closed);
    let running = |e: &Arc<Event>| matches!(&**e, Event::Ecu(e) if e.state == EcuState::Running);
    assert!(!events.all().iter().any(running));
}

/// The Rest of Bus and the outside alone (adr/0006): nothing ends it but stop().
#[test]
fn a_simulation_without_an_ecu_under_test_runs_until_stopped() {
    let Some(openeac) = needs_openeac() else { return };
    let fake = Fake::default();
    let mut setup = SimulationSetup::new(Vec::new());
    let error = setup.check().err().unwrap().to_string();
    assert_eq!(error, "a Simulation needs at least one ECU under test, or an outside connection");
    setup.connections = vec![shares(&[("Body", None)], &["Bcm"])];
    let error = setup.check().err().unwrap().to_string();
    assert_eq!(error, "no network: give one, or ECU Manifests that name one");
    let (simulation, mut events) = held(&setup.with_network(door_star(&openeac), None), &fake);
    simulation.start().unwrap();
    assert_eq!(simulation.state(), SimState::Running);
    assert!(simulation.run_until(150 * MS));
    assert_eq!(fake.sent().iter().filter(|f| f.1 == 0x120).count(), 2); // the Door is played
    assert!(fake.sent().iter().all(|f| f.1 != 0x200)); // the Bcm is not
    fake.receive("Body", can(0x200, &[1, 0, 0, 0]));
    assert!(simulation.run_until(152 * MS));
    assert_eq!(events.outside().len(), 1);
    assert!(!simulation.wait(Duration::from_millis(50)));
    simulation.stop();
    assert!(simulation.wait(Duration::ZERO));
}

/// It opens again when the Simulation starts again.
#[test]
fn a_simulation_started_again_connects_again() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (_door, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])], quiet);
    let (simulation, _events) = held(&setup, &fake);
    for _ in 0..2 {
        simulation.start().unwrap();
        simulation.stop();
    }
    let state = fake.state.lock().unwrap();
    assert_eq!((state.opened, state.closed), (2, 2));
}

/// A bus with no ECU under test on it is played when it is shared; one that is
/// neither is not.
#[test]
fn a_shared_bus_is_played_without_an_ecu_under_test_on_it() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (_door, setup) = three_buses(&tmp, &openeac, vec![shares(&[("Chassis", None)], &[])]);
    let (simulation, mut events) = held(&setup, &fake);
    simulation.start().unwrap();
    assert!(simulation.run_until(20 * MS));
    assert!(!fake.sent().is_empty() && fake.sent().iter().all(|f| f.0 == "Chassis"));
    assert_eq!(simulation.played_frames().unwrap(), ["BodySpeed", "ChassisSpeed"]);
    let notes = events.notes();
    assert!(
        notes.iter().any(|n| n.starts_with("bus Rear has no ECU under test running")),
        "{notes:?}"
    );
    assert!(!notes.iter().any(|n| n.starts_with("bus Chassis has no")), "{notes:?}");
    simulation.stop();
}

#[test]
fn connections_that_contradict_the_network_or_each_other_are_refused() {
    let Some(openeac) = needs_openeac() else { return };
    let cases = [
        (vec![shares(&[], &[])], "connections[0]: it shares no bus"),
        (
            vec![shares(&[("Bdy", None)], &[])],
            "connections[0]: bus `Bdy` is not in network DOOR (it has Body)",
        ),
        (
            vec![shares(&[("Body", None)], &["Bmc"])],
            "connections[0]: ECU `Bmc` is not in network DOOR",
        ),
        (
            vec![shares(&[("Body", None)], &["Door"])],
            "connections[0]: ECU `Door` is under test: it cannot be played outside too",
        ),
        (
            vec![shares(&[("Body", None)], &["Bcm", "Bcm"])],
            "connections[0]: ECU `Bcm` is played outside twice",
        ),
        (
            vec![shares(&[("Body", None)], &[]), shares(&[("Body", Some("CAN1"))], &[])],
            "connections[1]: bus `Body` is shared twice",
        ),
    ];
    for (connections, message) in cases {
        let tmp = TempDir::new();
        let (_door, setup) = door(&tmp, &openeac, connections, quiet);
        let error = setup.check().err().unwrap().to_string();
        assert!(error.starts_with(message), "{error}");
    }
}

#[test]
fn a_kind_netsim_does_not_have_and_settings_its_kind_refuses() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let mut connection = shares(&[("Body", None)], &[]);
    connection.settings.insert("sped".into(), 1.into());
    let (_door, setup) = door(&tmp, &openeac, vec![connection], quiet);
    let refused = |kinds: &[Arc<dyn ConnectionKind>]| {
        let made = setup.create_with(SECOND, SimulationTime::default(), kinds);
        made.err().unwrap().to_string()
    };
    assert_eq!(refused(&[]), "connections[0]: this netsim has no outside connection of kind `fake`");
    assert_eq!(refused(&Fake::default().kinds()), "connections[0]: unknown key `sped`");
}
