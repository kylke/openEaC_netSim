// SPDX-License-Identifier: Apache-2.0
//! The Simulation core: its router per bus, the states of its ECUs under
//! test and its events (ported from tests/test_simulation.py; the Simulation
//! file's tests are in simulation_file.rs).

mod common;

use std::io::Write;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use common::{body_star, change_json, door_star, frame_bytes, hello, needs_openeac, write_manifest, EcuSide, TempDir};
use netsim_core::channel::{BusChannel, ConnectOptions, Hello};
use netsim_core::ecu::Ecu;
use netsim_core::network;
use netsim_core::rest_of_bus::{FrameSink, RestOfBus};
use netsim_core::simulation::{EcuState, Event, Failure, FramesSentBy, SetupEcu, SimState, Simulation, SimulationSetup};
use netsim_core::trace::Dir;

const SECOND: Duration = Duration::from_secs(1);

fn until(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// (dir, ecu, Frame name, problem, can_id, host_us) of a Trace entry.
type Traced = (Dir, Option<String>, Option<String>, Option<String>, u32, i64);

/// Every event of a Simulation. Read from its channel each time they are
/// looked at: an event emitted before is there (emit has sent it), as with
/// Python's listeners, which ran on the emitting thread.
struct Events {
    events: mpsc::Receiver<Arc<Event>>,
    seen: Mutex<Vec<Arc<Event>>>,
}

impl Events {
    fn new(simulation: &Simulation) -> Events {
        Events {
            events: simulation.subscribe(1 << 20).events,
            seen: Mutex::new(Vec::new()),
        }
    }

    fn all(&self) -> Vec<Arc<Event>> {
        let mut seen = self.seen.lock().unwrap();
        seen.extend(self.events.try_iter());
        seen.clone()
    }

    fn trace(&self) -> Vec<Traced> {
        self.all()
            .iter()
            .filter_map(|e| match &**e {
                Event::Trace(t) => Some((
                    t.dir,
                    t.ecu.as_deref().map(str::to_string),
                    t.network_frame().map(|f| f.name.clone()),
                    t.problem.clone(),
                    t.frame.can_id,
                    t.host_us,
                )),
                _ => None,
            })
            .collect()
    }

    fn notes(&self) -> Vec<String> {
        self.all()
            .iter()
            .filter_map(|e| match &**e {
                Event::Note { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn has_note(&self, note: &str) -> bool {
        self.notes().iter().any(|n| n == note)
    }
}

/// Starts the Simulation while each fake ECU side sends its hello once connected.
fn start(simulation: &Arc<Simulation>, sides: &[&EcuSide]) {
    let (done, finished) = mpsc::channel();
    let s = simulation.clone();
    std::thread::spawn(move || {
        s.start().unwrap();
        let _ = done.send(());
    });
    for side in sides {
        side.send(&hello(2, 0));
    }
    finished.recv_timeout(10 * SECOND).expect("start() returned");
}

fn states(simulation: &Simulation) -> Vec<EcuState> {
    simulation.ecus().iter().map(|e| e.state).collect()
}

fn with_command(manifest: &Path, command: &[&str]) {
    change_json(manifest, serde_json::json!({ "command": command }));
}

/// The Door and the Bcm, both under test (fake ECU sides), on the Door's network.
fn door_and_bcm(tmp: &TempDir, rest_of_bus: bool) -> (EcuSide, EcuSide, Arc<Simulation>) {
    let openeac = needs_openeac().unwrap();
    let (door, bcm) = (EcuSide::new(tmp.join("door.sock")), EcuSide::new(tmp.join("bcm.sock")));
    let a = write_manifest(tmp.path(), &[("Body", door.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let b = write_manifest(tmp.path(), &[("Body", bcm.path.to_str().unwrap())], "Bcm", None, "bcm.ecu.json");
    change_json(&b, serde_json::json!({"application": "bcm"}));
    let setup = SimulationSetup {
        rest_of_bus,
        ..SimulationSetup::new(vec![SetupEcu::new(&a, false), SetupEcu::new(&b, false)]).with_network(door_star(&openeac), None)
    };
    (door, bcm, Arc::new(setup.create(5 * SECOND).unwrap()))
}

#[test]
fn the_router_forwards_between_ecus_under_test() {
    if needs_openeac().is_none() {
        return;
    }
    let tmp = TempDir::new();
    let (door, bcm, simulation) = door_and_bcm(&tmp, true);
    let events = Events::new(&simulation);
    start(&simulation, &[&door, &bcm]);
    assert_eq!(states(&simulation), [EcuState::Running, EcuState::Running]);
    assert_eq!(simulation.played_frames(), Some(vec![])); // every ECU of DOOR is under test
    door.send(&frame_bytes(0x120, &[0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0], 100));
    bcm.send(&frame_bytes(0x200, &[0x02, 0x34, 0x12, 0x00], 200));
    until(5 * SECOND, || !bcm.frames().is_empty() && !door.frames().is_empty());
    assert_eq!(bcm.frames(), [(0x120, vec![0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0])]); // to the other one only
    assert_eq!(door.frames(), [(0x200, vec![0x02, 0x34, 0x12, 0x00])]);
    until(5 * SECOND, || events.trace().len() == 2);
    let mut rx = events.trace();
    rx.sort_by_key(|e| e.4);
    let rx: Vec<_> = rx.into_iter().map(|e| (e.0, e.1, e.2, e.3)).collect();
    assert_eq!(
        rx,
        [
            (Dir::Rx, Some("Door".into()), Some("DoorStatus".into()), None),
            (Dir::Rx, Some("Bcm".into()), Some("BcmCommand".into()), None),
        ]
    );
    simulation.stop();
    assert_eq!(simulation.state(), SimState::Stopped);
    assert_eq!(states(&simulation), [EcuState::Stopped, EcuState::Stopped]);
}

/// The Door and a second ECU under test (also on Body, playing nothing the
/// network sends): the Bcm's Frames reach both, and the Trace once.
#[test]
fn the_rest_of_bus_goes_to_every_ecu_under_test_on_its_bus_and_once_to_the_trace() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let (door, other) = (EcuSide::new(tmp.join("door.sock")), EcuSide::new(tmp.join("other.sock")));
    let a = write_manifest(tmp.path(), &[("Body", door.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let b = write_manifest(
        tmp.path(),
        &[("Body", other.path.to_str().unwrap())],
        "Door",
        None,
        "other.ecu.json",
    );
    let twice = SimulationSetup::new(vec![SetupEcu::new(&a, false), SetupEcu::new(&b, false)]).with_network(door_star(&openeac), None);
    let error = twice.create(5 * SECOND).err().unwrap().to_string();
    assert!(error.contains("ECU `Door` is under test twice"), "{error}");
    let simulation = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&a, false)])
            .with_network(door_star(&openeac), None)
            .create(5 * SECOND)
            .unwrap(),
    );
    let events = Events::new(&simulation);
    start(&simulation, &[&door]);
    until(5 * SECOND, || door.frames().len() >= 2);
    simulation.stop();
    let tx: Vec<_> = events.trace().into_iter().filter(|e| e.0 == Dir::Tx).collect();
    assert_eq!(tx.len(), door.frames().len());
    assert!(tx.iter().all(|e| e.2.as_deref() == Some("BcmCommand") && e.1.is_none()));
    drop(other);
}

#[test]
fn one_ecu_under_test_ending_leaves_the_others_running() {
    if needs_openeac().is_none() {
        return;
    }
    let tmp = TempDir::new();
    let (door, bcm, simulation) = door_and_bcm(&tmp, false);
    let events = Events::new(&simulation);
    start(&simulation, &[&door, &bcm]);
    bcm.close();
    until(5 * SECOND, || simulation.ecus()[1].state == EcuState::Closed);
    assert_eq!(simulation.ecus()[0].state, EcuState::Running);
    assert!(!simulation.wait(Duration::from_millis(100))); // the Door still runs
    door.send(&frame_bytes(0x120, &[0; 8], 0)); // forwarded to nobody: no error
    until(5 * SECOND, || !events.trace().is_empty());
    door.close();
    assert!(simulation.wait(5 * SECOND));
    simulation.stop();
    let states: Vec<(String, EcuState)> = events
        .all()
        .iter()
        .filter_map(|e| match &**e {
            Event::Ecu(info) => Some((info.application.clone(), info.state)),
            _ => None,
        })
        .collect();
    assert!(states.contains(&("bcm".into(), EcuState::Closed)) && states.contains(&("door".into(), EcuState::Closed)));
    assert!(
        events.has_note("bcm: Bus Channel Body closed: its Frames are no longer sent"),
        "{:?}",
        events.notes()
    ); // no Rest of Bus to name
    assert!(events.has_note("door: Bus Channel Body closed"), "{:?}", events.notes());
    // the last one: nothing more to say
}

/// Its Frames stop, as on a real bus where it died: the Rest of Bus does not
/// take it over (#10), and a note and its state say so.
#[test]
fn an_ecu_under_test_that_ends_mid_run_falls_silent() {
    if needs_openeac().is_none() {
        return;
    }
    let tmp = TempDir::new();
    let (door, bcm, simulation) = door_and_bcm(&tmp, true);
    let events = Events::new(&simulation);
    start(&simulation, &[&door, &bcm]);
    let sent_by = |s: &Simulation| s.ecus().iter().map(|e| (e.frames_sent_by, e.ended_mid_run)).collect::<Vec<_>>();
    assert_eq!(
        sent_by(&simulation),
        [(Some(FramesSentBy::Ecu), false), (Some(FramesSentBy::Ecu), false)]
    );
    bcm.close();
    until(5 * SECOND, || simulation.ecus()[1].state == EcuState::Closed);
    // nobody takes its Frames over: the Rest of Bus still leaves the Bcm out
    assert_eq!(simulation.played_frames(), Some(vec![]));
    let sent = door.frames().len();
    std::thread::sleep(Duration::from_millis(300)); // a BcmCommand would be due every 50 ms
    assert_eq!(door.frames().len(), sent);
    assert_eq!(sent_by(&simulation), [(Some(FramesSentBy::Ecu), false), (None, true)]);
    assert!(events.has_note(
        "bcm: Bus Channel Body closed: its Frames are no longer sent (the Rest of Bus does not take over an ECU under test that ends)"
    ));
    simulation.stop();
    assert!(simulation.ecus().iter().all(|e| e.frames_sent_by.is_none())); // stopped: nothing sends
}

#[test]
fn an_ecu_that_exits_before_serving_its_socket_fails_at_once() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &[("Body", "door.sock")], "Door", None, "door.ecu.json");
    with_command(&manifest, &["sh", "-c", "echo 'no socket for you'; exit 4"]);
    let simulation = SimulationSetup::new(vec![SetupEcu::new(&manifest, false)])
        .with_network(door_star(&openeac), None)
        .create(30 * SECOND)
        .unwrap();
    let events = Events::new(&simulation);
    let started = Instant::now();
    simulation.start().unwrap();
    assert!(started.elapsed() < 5 * SECOND); // not the 30 s connect timeout
    let door = &simulation.ecus()[0];
    assert_eq!((door.state, door.failure), (EcuState::Failed, Some(Failure::Start)));
    let reason = door.reason.clone().unwrap();
    assert!(
        reason.contains("cannot connect to its Bus Channels") && reason.contains("ended before serving its socket"),
        "{reason}"
    );
    assert!(simulation.wait(SECOND));
    simulation.stop();
    until(SECOND, || {
        events
            .all()
            .iter()
            .any(|e| matches!(&**e, Event::Console { line, .. } if line == "no socket for you"))
    });
}

#[test]
fn stop_aborts_a_start_waiting_for_a_socket() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let never = tmp.join("never.sock");
    let manifest = write_manifest(tmp.path(), &[("Body", never.to_str().unwrap())], "Door", None, "door.ecu.json");
    let simulation = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&manifest, true)])
            .with_network(door_star(&openeac), None)
            .create(30 * SECOND)
            .unwrap(),
    );
    let (done, finished) = mpsc::channel();
    let s = simulation.clone();
    std::thread::spawn(move || {
        let _ = s.start();
        let _ = done.send(());
    });
    until(5 * SECOND, || simulation.ecus()[0].state == EcuState::Starting);
    let started = Instant::now();
    simulation.stop();
    finished.recv_timeout(5 * SECOND).expect("start() gave up");
    assert!(started.elapsed() < 5 * SECOND);
    assert_eq!(simulation.state(), SimState::Stopped);
}

#[test]
fn a_simulation_can_start_again() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = EcuSide::new(tmp.join("door.sock"));
    let manifest = write_manifest(tmp.path(), &[("Body", door.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let simulation = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&manifest, false)])
            .with_network(door_star(&openeac), None)
            .create(5 * SECOND)
            .unwrap(),
    );
    start(&simulation, &[&door]);
    let error = simulation.start().unwrap_err().to_string();
    assert!(error.contains("is running"), "{error}");
    simulation.stop();
    drop(door); // closes it and removes its socket
    let again = EcuSide::new(tmp.join("door.sock")); // the ECU started anew, on the same socket
    start(&simulation, &[&again]);
    assert_eq!(simulation.state(), SimState::Running);
    assert_eq!(simulation.ecus()[0].state, EcuState::Running);
    simulation.stop();
}

#[test]
fn the_info_of_a_simulation() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &[("Body", "door.sock")], "Door", None, "door.ecu.json");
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

// What the Simulation needs from the parts below it

struct Nowhere;

impl FrameSink for Nowhere {
    fn send(&self, _: u32, _: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_rest_of_bus_leaves_out_every_ecu_under_test() {
    let Some(openeac) = needs_openeac() else { return };
    let door = Arc::new(network::load(&door_star(&openeac), Some("DOOR")).unwrap());
    let sink = || [("Body", Arc::new(Nowhere) as Arc<dyn FrameSink>)];
    let senders: Vec<String> = RestOfBus::new(door.clone(), ["Door"], sink())
        .frames()
        .iter()
        .map(|f| f.sender.clone())
        .collect();
    assert!(!senders.is_empty() && senders.iter().all(|s| s == "Bcm"));
    assert!(RestOfBus::new(door, ["Door", "Bcm"], sink()).frames().is_empty());
}

#[test]
fn a_listening_channel_keeps_no_frames() {
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    let options = ConnectOptions {
        on_received: Some(Arc::new(move |f: &netsim_core::channel::Frame| s.lock().unwrap().push(f.can_id))),
        queue_received: false,
        ..ConnectOptions::default()
    };
    let channel = BusChannel::connect(&side.path, options).unwrap();
    side.send(&[hello(2, 0), frame_bytes(0x120, &[1], 0)].concat());
    until(5 * SECOND, || !seen.lock().unwrap().is_empty());
    assert!(channel.receive(Duration::from_millis(50)).is_none());
    channel.close();
}

#[test]
fn connecting_gives_up_when_the_ecu_side_is_gone() {
    let tmp = TempDir::new();
    let started = Instant::now();
    let options = ConnectOptions {
        connect_timeout: 30 * SECOND,
        alive: Some(Arc::new(|| false)),
        ..ConnectOptions::default()
    };
    let error = BusChannel::connect(tmp.join("none.sock"), options).err().unwrap().to_string();
    assert!(error.contains("ended before serving its socket"), "{error}");
    assert!(started.elapsed() < SECOND);
}

// What the review of #7 found

/// The Bcm accepts its connection, sends its hello, then does not read
/// (paused in a debugger) until `resume` is sent: the Door sends 30,000 Frames.
fn a_bcm_that_does_not_read(tmp: &TempDir) -> (Arc<Simulation>, Events, mpsc::Sender<()>, EcuSide) {
    let openeac = needs_openeac().unwrap();
    let door = EcuSide::new(tmp.join("door.sock"));
    let stalled = tmp.join("bcm.sock");
    let server = UnixListener::bind(&stalled).unwrap();
    let (resume, resumed) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let (mut client, _) = server.accept().unwrap();
        client.write_all(&hello(2, 0)).unwrap();
        if resumed.recv().is_ok() {
            let _ = std::io::copy(&mut client, &mut std::io::sink()); // reads again
        }
    });
    let d = write_manifest(tmp.path(), &[("Body", door.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let b = write_manifest(tmp.path(), &[("Body", stalled.to_str().unwrap())], "Bcm", None, "bcm.ecu.json");
    change_json(&b, serde_json::json!({"application": "bcm"}));
    let simulation = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&d, false), SetupEcu::new(&b, false)])
            .with_network(door_star(&openeac), None)
            .create(5 * SECOND)
            .unwrap(),
    );
    let events = Events::new(&simulation);
    start(&simulation, &[&door]);
    // Enough Frames to fill the socket's buffer and the writer's queue (the
    // writer batches its writes, so this takes more Frames than in Python).
    // Sent in chunks well below WRITE_QUEUE, each once the last is routed:
    // sent at once, they could fill the queue before the socket is full, and
    // that first, short episode would end ("reading again") although the Bcm
    // never read.
    const FRAMES: u32 = 30_000;
    const CHUNK: u32 = 250;
    let rx = || events.trace().iter().filter(|e| e.0 == Dir::Rx).count();
    for first in (0..FRAMES).step_by(CHUNK as usize) {
        let mut wire = Vec::new();
        for i in first..first + CHUNK {
            wire.extend(frame_bytes(0x120, &[0; 8], i));
        }
        door.send(&wire);
        until(20 * SECOND, || rx() == (first + CHUNK) as usize);
    }
    until(5 * SECOND, || {
        events.has_note("bcm: Bus Channel Body: not reading: Frames to it are dropped")
    });
    (simulation, events, resume, door)
}

fn dropped_to_bcm(simulation: &Simulation) -> u64 {
    let bcm = &simulation.ecus()[1];
    assert_eq!(bcm.dropped.len(), 1);
    assert_eq!(bcm.dropped[0].0, "Body");
    bcm.dropped[0].1
}

/// The note that starts with `prefix`, and the count of Frames it says were dropped.
fn dropped_note(events: &Events, prefix: &str) -> Option<(String, u64)> {
    let note = events.notes().into_iter().find(|n| n.starts_with(prefix))?;
    let count = note[prefix.len()..].split(' ').next()?.parse().ok()?;
    Some((note, count))
}

/// The Door's Frames still reach the Trace; the Frames dropped to the Bcm are
/// counted, and the note says how many once it reads again.
#[test]
fn an_ecu_that_does_not_read_delays_only_itself() {
    if needs_openeac().is_none() {
        return;
    }
    let tmp = TempDir::new();
    let (simulation, events, resume, _door) = a_bcm_that_does_not_read(&tmp);
    let dropped = dropped_to_bcm(&simulation);
    assert!(dropped > 0);
    // within a second, an `ecu` event gives the count
    until(2 * SECOND, || {
        events
            .all()
            .iter()
            .any(|e| matches!(&**e, Event::Ecu(i) if i.application == "bcm" && i.dropped[0].1 > 0))
    });
    resume.send(()).unwrap();
    let prefix = "bcm: Bus Channel Body: reading again: ";
    until(10 * SECOND, || dropped_note(&events, prefix).is_some());
    let (note, count) = dropped_note(&events, prefix).unwrap();
    assert_eq!(count, dropped_to_bcm(&simulation), "{note}");
    assert!(note.ends_with(" s") && note.contains(" Frames dropped over "), "{note}");
    simulation.stop();
}

/// Stopped while the Bcm still does not read: the note says what it lost.
#[test]
fn an_ecu_stopped_while_not_reading_is_told_what_it_lost() {
    if needs_openeac().is_none() {
        return;
    }
    let tmp = TempDir::new();
    let (simulation, events, _resume, _door) = a_bcm_that_does_not_read(&tmp);
    simulation.stop();
    let (note, count) = dropped_note(&events, "bcm: Bus Channel Body: stopped while not reading: ").unwrap();
    assert_eq!(count, dropped_to_bcm(&simulation), "{note}");
    assert!(count > 0);
}

/// Every second while the Rest of Bus runs, its timing: on an idle host,
/// nothing skipped and little late.
#[test]
fn the_rest_of_bus_reports_its_timing_every_second() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = EcuSide::new(tmp.join("door.sock"));
    let d = write_manifest(tmp.path(), &[("Body", door.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let simulation = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&d, false)])
            .with_network(body_star(&openeac), None)
            .create(5 * SECOND)
            .unwrap(),
    );
    let events = Events::new(&simulation);
    start(&simulation, &[&door]);
    assert_eq!(simulation.info().timing, None); // not before its first second
    let timing = || {
        events.all().iter().find_map(|e| match &**e {
            Event::Timing(t) => Some(*t),
            _ => None,
        })
    };
    until(3 * SECOND, || timing().is_some());
    let t = timing().unwrap();
    assert_eq!(t.skipped, 0);
    assert!(t.late < Duration::from_millis(500), "{t:?}");
    assert!(simulation.info().timing.is_some());
    assert!(simulation.info().to_json().contains("\"timing\": {\"late_ms\": "));
    assert_eq!(simulation.ecus()[0].dropped, [("Body".to_string(), 0)]);
    simulation.stop();
    assert_eq!(simulation.info().timing, None);
}

#[test]
fn an_ecu_under_test_that_cannot_start_is_played_by_the_rest_of_bus() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = EcuSide::new(tmp.join("door.sock"));
    let d = write_manifest(tmp.path(), &[("Body", door.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let b = write_manifest(tmp.path(), &[("Body", "bcm.sock")], "Bcm", None, "bcm.ecu.json");
    change_json(&b, serde_json::json!({"application": "bcm", "command": ["./missing-run"]}));
    let simulation = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&d, false), SetupEcu::new(&b, false)])
            .with_network(door_star(&openeac), None)
            .create(5 * SECOND)
            .unwrap(),
    );
    let events = Events::new(&simulation);
    start(&simulation, &[&door]);
    assert_eq!(states(&simulation), [EcuState::Running, EcuState::Failed]);
    until(5 * SECOND, || !door.frames().is_empty());
    assert!(door.frames().iter().all(|(id, _)| *id == 0x200)); // the Bcm's BcmCommand
    assert!(
        events.has_note("bcm: not running: the Rest of Bus plays ECU Bcm"),
        "{:?}",
        events.notes()
    );
    assert_eq!(simulation.ecus()[1].frames_sent_by, Some(FramesSentBy::RestOfBus));
    simulation.stop();
    assert!(events.trace().iter().all(|e| e.5 >= 0)); // one start for the Trace's host time
}

/// The Rest of Bus plays only buses with an ECU under test running.
#[test]
fn an_ecu_that_cannot_start_is_not_played_where_no_ecu_under_test_runs() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let b = write_manifest(tmp.path(), &[("Body", "bcm.sock")], "Bcm", None, "bcm.ecu.json");
    with_command(&b, &["./missing-run"]);
    let simulation = SimulationSetup::new(vec![SetupEcu::new(&b, false)])
        .with_network(door_star(&openeac), None)
        .create(5 * SECOND)
        .unwrap();
    let events = Events::new(&simulation);
    simulation.start().unwrap();
    let bcm = &simulation.ecus()[0];
    assert_eq!((bcm.state, bcm.frames_sent_by), (EcuState::Failed, None));
    until(SECOND, || {
        events.has_note("bus Body has no ECU under test running: its Frames are not played")
    });
    assert!(!events.notes().iter().any(|n| n.contains("the Rest of Bus plays")));
    simulation.stop();
}

/// Ecu (the Black-box Tests' API) keeps waiting connect_timeout for the
/// socket when the command exits at once, unless exits_with_ecu is given.
#[test]
fn an_ecu_whose_launcher_returns_at_once_is_still_waited_for() {
    let tmp = TempDir::new();
    let path = tmp.join("door.sock");
    let p = path.clone();
    let side = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        let side = EcuSide::new(p);
        side.send(&hello(2, 0));
        side
    });
    let ecu = Ecu::new(["true"], [("Body", &path)]).connect_timeout(5 * SECOND).start().unwrap();
    assert_eq!(ecu.channel("Body").unwrap().hello(), Some(Hello { version: 2, controller: 0 }));
    ecu.stop();
    drop(side.join().unwrap());
}

/// A subscriber that does not keep up loses events, then is told how many:
/// the Simulation never waits for it.
#[test]
fn a_subscriber_that_falls_behind_is_told_how_many_events_it_lost() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let never = tmp.join("never.sock");
    let manifest = write_manifest(tmp.path(), &[("Body", never.to_str().unwrap())], "Door", None, "door.ecu.json");
    let simulation = SimulationSetup::new(vec![SetupEcu::new(&manifest, true)])
        .with_network(door_star(&openeac), None)
        .create(Duration::from_millis(100))
        .unwrap();
    let subscription = simulation.subscribe(1); // room for one event
    simulation.start().unwrap(); // many events: the first is kept, the others lost
    assert!(matches!(
        *subscription.events.recv().unwrap(),
        Event::Simulation(SimState::Starting)
    ));
    simulation.stop(); // the next event finds room: first, how many were lost
    match &*subscription.events.recv().unwrap() {
        Event::Lagged(lost) => assert!(*lost >= 3, "{lost}"),
        other => panic!("{other:?}"),
    }
    simulation.unsubscribe(subscription.id);
    while subscription.events.recv().is_ok() {} // unsubscribed: the channel ends
}
