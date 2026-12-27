// SPDX-License-Identifier: Apache-2.0
//! Outside connections (adr/0006; docs/design/simulation.md, Outside
//! connections), with a fake kind that needs nothing outside the test.

mod common;

use std::path::Path;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use common::{door_star, frame_bytes, hello, needs_openeac, network_star, write_manifest, EcuSide, TempDir};
use netsim_core::connection::{ConnectionEvents, ConnectionKind, OutsideConnection, OutsideFrame, SetupConnection, SharedBus};
use netsim_core::simulation::{Event, SetupEcu, SimState, Simulation, SimulationSetup};
use netsim_core::trace::{Dir, Entry};

const SECOND: Duration = Duration::from_secs(1);

/// (bus, id, data, extended) of a Frame netsim sent outside.
type Sent = (String, u32, Vec<u8>, bool);

#[derive(Default)]
struct State {
    events: Option<ConnectionEvents>,
    sent: Vec<Sent>,
    opened: usize,
    closed: usize,
}

/// A kind of connection whose outside is the test.
#[derive(Default, Clone)]
struct Fake {
    state: Arc<Mutex<State>>,
    /// What `open` fails with, once `room` are open.
    refuses: Option<String>,
    room: usize,
    /// `send` and `open` wait while it is true.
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

    fn open(&self, _setup: &SetupConnection, events: ConnectionEvents) -> Result<Box<dyn OutsideConnection>, String> {
        self.wait();
        let mut state = self.state.lock().unwrap();
        if let Some(error) = self.refuses.as_ref().filter(|_| state.opened >= self.room) {
            return Err(error.clone());
        }
        state.events = Some(events);
        state.opened += 1;
        Ok(Box::new(self.clone()))
    }
}

impl OutsideConnection for Fake {
    fn send(&self, bus: &str, can_id: u32, data: &[u8], extended: bool) -> Result<(), String> {
        self.wait();
        self.state
            .lock()
            .unwrap()
            .sent
            .push((bus.to_string(), can_id, data.to_vec(), extended));
        Ok(())
    }

    fn close(&self) {
        self.state.lock().unwrap().closed += 1;
    }
}

impl Fake {
    fn wait(&self) {
        let (stuck, changed) = &*self.stuck;
        drop(changed.wait_while(stuck.lock().unwrap(), |s| *s).unwrap());
    }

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

/// Starts the Simulation while each fake ECU side sends its hello.
fn start(simulation: &Arc<Simulation>, sides: &[&EcuSide]) {
    let s = simulation.clone();
    let starting = std::thread::spawn(move || s.start());
    for side in sides {
        side.send(&hello(2, 0));
    }
    starting.join().unwrap().unwrap();
}

/// A setup with the Door under test (a fake ECU side), on the Door's network.
fn door(tmp: &TempDir, openeac: &Path, connections: Vec<SetupConnection>) -> (EcuSide, SimulationSetup) {
    let side = EcuSide::new(tmp.join("door.sock"));
    let manifest = write_manifest(tmp.path(), &[("Body", side.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let setup = SimulationSetup {
        connections,
        ..SimulationSetup::new(vec![SetupEcu::new(manifest, false)]).with_network(door_star(openeac), None)
    };
    (side, setup)
}

/// What the ECU under test and an outside tool playing the Bcm see of each
/// other, and the Rest of Bus leaving the Bcm out.
#[test]
fn frames_go_both_ways_and_the_ecu_played_outside_is_left_out() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (side, setup) = door(&tmp, &openeac, vec![shares(&[("Body", Some("CAN1"))], &["Bcm"])]);
    let simulation = Arc::new(setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap());
    let mut events = Events::new(&simulation);
    start(&simulation, &[&side]);
    assert_eq!(simulation.played_frames(), Some(vec![])); // the Bcm is played outside
    let notes = events.notes();
    assert!(notes.contains(&"fake: sharing bus Body as CAN1".to_string()), "{notes:?}");
    assert!(notes.contains(&"fake: played outside: Bcm".to_string()), "{notes:?}");

    side.send(&frame_bytes(0x120, &[1, 2, 3, 4, 5, 6, 7, 8], 100));
    until(|| fake.sent().len() == 1);
    assert_eq!(fake.sent(), [("Body".to_string(), 0x120, vec![1, 2, 3, 4, 5, 6, 7, 8], false)]);

    fake.receive("Body", can(0x200, &[2, 0, 0, 0]));
    until(|| !side.frames().is_empty());
    assert_eq!(side.frames(), [(0x200, vec![2, 0, 0, 0])]);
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
        text.starts_with("host ") && text.contains("  ext Body 0x200 BcmCommand  LockRequest=2"),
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
    let (side, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &[])]);
    let simulation = Arc::new(setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap());
    start(&simulation, &[&side]);
    until(|| fake.sent().iter().any(|f| f.1 == 0x200) && !side.frames().is_empty());
    simulation.stop();
}

/// Delivered and flagged: a real bus would carry them.
#[test]
fn frames_that_contradict_the_network_are_delivered_with_their_problem() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (side, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])]);
    let simulation = Arc::new(setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap());
    let mut events = Events::new(&simulation);
    start(&simulation, &[&side]);
    fake.receive("Body", can(0x555, &[0xab]));
    fake.receive("Body", can(0x200, &[1]));
    fake.receive("Body", can(0x121, &[1, 0])); // the Door's, which is not played outside
    until(|| side.frames().len() == 3);
    let problems: Vec<_> = events.outside().iter().map(|e| e.problem.clone().unwrap()).collect();
    assert_eq!(problems, ["unknown", "length 1, expected 4", "sent by Door in the network"]);
    simulation.stop();
}

/// Dropped, with a note for the first and the count at the end.
#[test]
fn frames_a_bus_channel_cannot_carry_are_dropped_and_counted() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (side, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])]);
    let simulation = Arc::new(setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap());
    let mut events = Events::new(&simulation);
    start(&simulation, &[&side]);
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
    until(|| !side.frames().is_empty());
    assert_eq!(side.frames(), [(0x200, vec![7, 0, 0, 0])]);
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
    let (side, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])]);
    let simulation = setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap();
    let mut events = Events::new(&simulation);
    assert_eq!(simulation.start().unwrap_err().to_string(), "fake: nobody there");
    assert_eq!(simulation.state(), SimState::Stopped);
    assert!(simulation.wait(Duration::ZERO));
    assert!(events.notes().contains(&"fake: nobody there".to_string()));
    assert!(!side.connected(Duration::ZERO)); // no ECU under test was started
}

/// The Door on the first of three buses.
fn three_buses(tmp: &TempDir, openeac: &Path, connections: Vec<SetupConnection>) -> (EcuSide, SimulationSetup) {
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
    let (side, setup) = door(tmp, openeac, connections);
    (side, setup.with_network(network, None))
}

/// An ECU played outside is silent on the buses its connection does not share:
/// a note says so for each that is played.
#[test]
fn an_ecu_played_outside_is_silent_on_a_bus_not_shared() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (side, setup) = three_buses(&tmp, &openeac, vec![shares(&[("Chassis", None)], &["Bcm"])]);
    let simulation = Arc::new(setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap());
    let mut events = Events::new(&simulation);
    start(&simulation, &[&side]);
    let notes = events.notes();
    let silent: Vec<_> = notes.iter().filter(|n| n.contains("is not played on")).collect();
    assert_eq!(silent, ["fake: Bcm is not played on bus Body, which fake does not share"]);
    simulation.stop();
}

/// The second of two cannot open: the first is closed again.
#[test]
fn the_connections_already_open_are_closed_when_one_cannot_open() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake {
        refuses: Some("nobody there".into()),
        room: 1,
        ..Fake::default()
    };
    let both = vec![shares(&[("Body", None)], &[]), shares(&[("Chassis", None)], &[])];
    let (_side, setup) = three_buses(&tmp, &openeac, both);
    let simulation = setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap();
    assert_eq!(simulation.start().unwrap_err().to_string(), "fake: nobody there");
    let state = fake.state.lock().unwrap();
    assert_eq!((state.opened, state.closed), (1, 1));
}

/// Stopped while the first of two opens: the second is not opened, and no ECU
/// under test is started.
#[test]
fn a_stop_while_a_connection_opens_opens_no_other() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    fake.stick(true);
    let both = vec![shares(&[("Body", None)], &[]), shares(&[("Chassis", None)], &[])];
    let (side, setup) = three_buses(&tmp, &openeac, both);
    let simulation = Arc::new(setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap());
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
    assert!(!side.connected(Duration::ZERO));
}

/// A tool that does not keep up delays nobody, and its lost Frames are said.
#[test]
fn an_outside_that_does_not_take_frames_delays_only_itself() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (side, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])]);
    let simulation = Arc::new(setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap());
    let mut events = Events::new(&simulation);
    start(&simulation, &[&side]);
    fake.stick(true);
    for i in 0..1200 {
        side.send(&frame_bytes(0x120, &[0; 8], i));
    }
    until(|| {
        events
            .notes()
            .iter()
            .any(|n| n == "fake: bus Body: not reading: Frames to it are dropped")
    });
    fake.receive("Body", can(0x200, &[0; 4])); // the other way still works
    until(|| !side.frames().is_empty());
    fake.stick(false);
    until(|| events.notes().iter().any(|n| n.starts_with("fake: bus Body: reading again: ")));
    simulation.stop();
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
    let simulation = setup
        .with_network(door_star(&openeac), None)
        .create_in_host_time(SECOND, &fake.kinds())
        .unwrap();
    let mut events = Events::new(&simulation);
    simulation.start().unwrap();
    assert_eq!(simulation.state(), SimState::Running);
    until(|| fake.sent().iter().filter(|f| f.1 == 0x120).count() >= 2); // the Door is played
    assert!(fake.sent().iter().all(|f| f.1 != 0x200)); // the Bcm is not
    fake.receive("Body", can(0x200, &[1, 0, 0, 0]));
    until(|| events.outside().len() == 1);
    assert!(!simulation.wait(Duration::from_millis(200)));
    simulation.stop();
    assert!(simulation.wait(Duration::ZERO));
}

/// It opens again when the Simulation starts again.
#[test]
fn a_simulation_started_again_connects_again() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let fake = Fake::default();
    let (side, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])]);
    let simulation = Arc::new(setup.create_in_host_time(SECOND / 5, &fake.kinds()).unwrap());
    start(&simulation, &[&side]);
    simulation.stop();
    let _ = simulation.start(); // the fake ECU side serves one client: only the connection matters
    simulation.stop();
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
    let (side, setup) = three_buses(&tmp, &openeac, vec![shares(&[("Chassis", None)], &[])]);
    let simulation = Arc::new(setup.create_in_host_time(5 * SECOND, &fake.kinds()).unwrap());
    let mut events = Events::new(&simulation);
    start(&simulation, &[&side]);
    until(|| !fake.sent().is_empty());
    assert!(fake.sent().iter().all(|f| f.0 == "Chassis"));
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
        let (_side, setup) = door(&tmp, &openeac, connections);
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
    let (_side, setup) = door(&tmp, &openeac, vec![connection]);
    assert_eq!(
        setup.create_in_host_time(SECOND, &[]).err().unwrap().to_string(),
        "connections[0]: this netsim has no outside connection of kind `fake`"
    );
    assert_eq!(
        setup
            .create_in_host_time(SECOND, &Fake::default().kinds())
            .err()
            .unwrap()
            .to_string(),
        "connections[0]: unknown key `sped`"
    );
}

/// This kind has no clock that a Simulation in simulation time could follow.
#[test]
fn a_kind_without_a_clock_is_refused_in_simulation_time() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let (_side, setup) = door(&tmp, &openeac, vec![shares(&[("Body", None)], &["Bcm"])]);
    let made = setup.create_with(SECOND, Default::default(), &Fake::default().kinds());
    assert_eq!(
        made.err().unwrap().to_string(),
        "connections[0]: buses cannot be shared through fake in simulation time"
    );
}
