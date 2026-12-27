// SPDX-License-Identifier: Apache-2.0
//! The `silkit` connection against the real SIL Kit: its registry, and an
//! outside tool written in C against its headers (peer/peer.c). They need SIL
//! Kit unpacked at NETSIM_SILKIT_DIR (docs/development.md) and a C compiler;
//! without NETSIM_SILKIT_DIR they pass with a note, unless
//! NETSIM_REQUIRE_SILKIT is set.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use common::{door_star, needs_openeac, Act, StepEcu, TempDir, EXTENDED};
use netsim_core::connection::{ConnectionKind, SetupConnection, SharedBus};
use netsim_core::simulation::{Event, Pace, SetupEcu, Simulation, SimulationSetup, SimulationTime};
use netsim_core::trace::Dir;
use netsim_silkit::SilKit;
use serde_json::json;

const SECOND: Duration = Duration::from_secs(1);

fn needs_silkit() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NETSIM_SILKIT_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if std::env::var_os("NETSIM_REQUIRE_SILKIT").is_some_and(|v| !v.is_empty()) {
        panic!("NETSIM_REQUIRE_SILKIT is set, but NETSIM_SILKIT_DIR is not");
    }
    eprintln!("skipped: SIL Kit's folder is not given (set NETSIM_SILKIT_DIR)");
    None
}

/// SIL Kit's sockets are inherited by the programs a process starts: while one
/// of another test runs, the registry does not see that a netsim of this test
/// has left. A test that joins again under the same name runs alone.
static JOINED: RwLock<()> = RwLock::new(());

fn with_others() -> RwLockReadGuard<'static, ()> {
    JOINED.read().unwrap_or_else(|e| e.into_inner())
}

fn alone() -> RwLockWriteGuard<'static, ()> {
    JOINED.write().unwrap_or_else(|e| e.into_inner())
}

fn library(silkit: &Path) -> PathBuf {
    silkit.join("lib/libSilKit.so")
}

fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + 10 * SECOND;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A program of the test, killed when dropped.
struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A port nobody listens on.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// SIL Kit's registry, listening; and its URI.
fn registry(silkit: &Path) -> (Program, String) {
    let port = free_port();
    let uri = format!("silkit://127.0.0.1:{port}");
    let child = Command::new(silkit.join("bin/sil-kit-registry"))
        .args(["--listen-uri", &uri])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("sil-kit-registry");
    let program = Program(child);
    until("the registry listens", || TcpStream::connect(("127.0.0.1", port)).is_ok());
    (program, uri)
}

/// The compiled peer, once for all the tests.
fn peer_program(silkit: &Path) -> &'static Path {
    static PEER: OnceLock<PathBuf> = OnceLock::new();
    compiled(&PEER, silkit, "peer")
}

/// The compiled tool that follows the shared clock.
fn clocked_program(silkit: &Path) -> &'static Path {
    static CLOCKED: OnceLock<PathBuf> = OnceLock::new();
    compiled(&CLOCKED, silkit, "clocked")
}

fn compiled(once: &'static OnceLock<PathBuf>, silkit: &Path, name: &str) -> &'static Path {
    once.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("silkit-{name}-{}", std::process::id()));
        let lib = silkit.join("lib");
        let done = Command::new("cc")
            .arg("-Wall")
            .arg("-I")
            .arg(silkit.join("include"))
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/peer/{name}.c")))
            .arg("-o")
            .arg(&out)
            .arg("-L")
            .arg(&lib)
            .arg("-lSilKit")
            .arg(format!("-Wl,-rpath,{}", lib.display()))
            .status()
            .expect("a C compiler (cc)");
        assert!(done.success(), "{name}.c does not compile");
        out
    })
}

/// An outside tool: what it receives, and what it is told to send.
struct Peer {
    program: Program,
    received: Arc<Mutex<Vec<String>>>,
}

impl Peer {
    fn new(silkit: &Path, registry: &str, name: &str, bus: &str) -> Peer {
        let mut child = Command::new(peer_program(silkit))
            .args([registry, name, bus])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let received = Arc::new(Mutex::new(Vec::new()));
        let r = received.clone();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                r.lock().unwrap().push(line);
            }
        });
        let peer = Peer {
            program: Program(child),
            received,
        };
        until("the peer is ready", || !peer.received.lock().unwrap().is_empty());
        peer
    }

    /// What it received, without its "ready".
    fn received(&self) -> Vec<String> {
        self.received.lock().unwrap()[1..].to_vec()
    }

    fn send(&mut self, line: &str) {
        writeln!(self.program.0.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    /// Leaves in an orderly way.
    fn leave(mut self) {
        drop(self.program.0.stdin.take());
        assert!(self.program.0.wait().unwrap().success());
    }
}

struct Events(mpsc::Receiver<Arc<Event>>, Vec<Arc<Event>>);

impl Events {
    fn of(simulation: &Simulation) -> Events {
        Events(simulation.subscribe(1 << 16).events, Vec::new())
    }

    fn notes(&mut self) -> Vec<String> {
        self.1.extend(self.0.try_iter());
        let notes = self.1.iter().filter_map(|e| match &**e {
            Event::Note { text, .. } => Some(text.clone()),
            _ => None,
        });
        notes.collect()
    }

    fn wait_note(&mut self, text: &str) {
        until(text, || self.notes().iter().any(|n| n.contains(text)));
    }

    /// (id, extended, problem) of the Frames from outside.
    fn outside(&mut self) -> Vec<(u32, bool, Option<String>)> {
        self.1.extend(self.0.try_iter());
        let entries = self.1.iter().filter_map(|e| match &**e {
            Event::Trace(t) if t.dir == Dir::Ext => Some((t.frame.can_id, t.frame.extended, t.problem.clone())),
            _ => None,
        });
        entries.collect()
    }
}

fn connection(settings: serde_json::Value) -> SetupConnection {
    SetupConnection {
        kind: "silkit".into(),
        buses: vec![SharedBus {
            bus: "Body".into(),
            name: Some("CAN1".into()),
        }],
        ecus: vec!["Bcm".into()],
        settings: settings.as_object().unwrap().clone(),
    }
}

/// The Door under test (a fake ECU) that sends its status in every 10th Step,
/// and the Bcm played outside; at real time, as the tools here have no clock.
fn door(tmp: &TempDir, openeac: &Path, library: Option<&Path>, settings: serde_json::Value) -> (StepEcu, Simulation) {
    let time = SimulationTime {
        pace: Pace::RealTime,
        ..SimulationTime::default()
    };
    door_in(tmp, openeac, library, settings, time)
}

fn door_in(
    tmp: &TempDir,
    openeac: &Path,
    library: Option<&Path>,
    settings: serde_json::Value,
    time: SimulationTime,
) -> (StepEcu, Simulation) {
    static MADE: AtomicUsize = AtomicUsize::new(0);
    let door = StepEcu::new(tmp.path(), &format!("door{}", MADE.fetch_add(1, Ordering::Relaxed)), |s| {
        let us = s.until_ns / 1000;
        let sends = us % 10_000 == 2; // it joined at 2 us of its clock
        let frame = (0, 0x120, vec![2, 1, 0, 0, 0, 0, 0, 0], us as u32 - 500);
        Act::Done(if sends { vec![frame] } else { Vec::new() })
    });
    let setup = SimulationSetup {
        connections: vec![connection(settings)],
        ..SimulationSetup::new(vec![SetupEcu::new(door.manifest(tmp.path(), "door", "Door"), false)]).with_network(door_star(openeac), None)
    };
    let kinds: [Arc<dyn ConnectionKind>; 1] = [Arc::new(SilKit::new(library))];
    let simulation = setup.create_with(5 * SECOND, time, &kinds).unwrap();
    (door, simulation)
}

/// (id, data) of every Frame an ECU got.
fn got(door: &StepEcu) -> Vec<(u32, Vec<u8>)> {
    let frames = door.steps().into_iter().flat_map(|s| s.got);
    frames.map(|(_, id, data)| (id, data)).collect()
}

#[test]
fn an_outside_tool_plays_the_bcm() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = with_others();
    let tmp = TempDir::new();
    let (_registry, uri) = registry(&silkit);
    let _controller = controller(&silkit, &uri, &["netsim"]);
    let (door, simulation) = door(&tmp, &openeac, Some(&library(&silkit)), json!({"registry": uri}));
    let mut events = Events::of(&simulation);
    simulation.start().unwrap();
    events.wait_note(&format!("joined {uri} as netsim"));
    let mut bcm = Peer::new(&silkit, &uri, "Bcm", "CAN1");
    events.wait_note("silkit: Bcm joined SIL Kit");

    // To the outside. SIL Kit joins the two controllers some time after the
    // peer is ready, so the first Frames may be missed.
    until("the Bcm receives", || !bcm.received().is_empty());
    assert_eq!(bcm.received()[0], "120 0 0201000000000000");

    // From the outside: standard, extended, without data; then what netsim does not simulate.
    bcm.send("200 0 02000000");
    bcm.send("18daf110 200 0102");
    bcm.send("201 0 -");
    until("the Door receives", || got(&door).len() == 3);
    let mut frames = got(&door);
    frames.sort(); // those that reach netsim in the same Step go by their ids
    assert_eq!(
        frames,
        [(0x200, vec![2, 0, 0, 0]), (0x201, vec![]), (0x18daf110 | EXTENDED, vec![1, 2])]
    );
    bcm.send("200 1000 02000000"); // CAN FD
    bcm.send("200 10 -"); // remote
    events.wait_note("silkit: bus Body: dropped a CAN FD frame");
    events.wait_note("silkit: bus Body: dropped a remote frame");
    let unknown = Some("unknown".to_string());
    let mut outside = events.outside();
    outside.sort();
    assert_eq!(
        outside,
        [(0x200, false, None), (0x201, false, unknown.clone()), (0x18daf110, true, unknown)]
    );
    assert_eq!(got(&door).len(), 3); // nothing from the Rest of Bus: the Bcm is played outside

    bcm.leave();
    events.wait_note("silkit: Bcm left SIL Kit");
    std::thread::sleep(Duration::from_millis(50)); // the Door sends to nobody: no error
    simulation.stop();
    assert!(!events.notes().iter().any(|n| n.contains("cannot send")), "{:?}", events.notes());
}

/// Without an ECU under test, netsim plays the network to the outside tools,
/// and again, under the same name, when the Simulation is started again.
#[test]
fn the_rest_of_bus_alone_for_an_outside_tool() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = alone();
    let (_registry, uri) = registry(&silkit);
    let setup = SimulationSetup {
        connections: vec![connection(json!({"registry": uri}))],
        ..SimulationSetup::new(Vec::new()).with_network(door_star(&openeac), None)
    };
    let kinds: [Arc<dyn ConnectionKind>; 1] = [Arc::new(SilKit::new(Some(&library(&silkit))))];
    let time = SimulationTime {
        pace: Pace::RealTime,
        ..SimulationTime::default()
    };
    let simulation = setup.create_with(SECOND, time, &kinds).unwrap();
    let bcm = Peer::new(&silkit, &uri, "Bcm", "CAN1");
    for _ in 0..3 {
        let before = bcm.received().len();
        let _controller = controller(&silkit, &uri, &["netsim"]);
        simulation.start().unwrap();
        until("the Bcm receives the Door's Frames", || {
            let received = bcm.received();
            received[before..].iter().filter(|f| f.starts_with("120 ")).count() >= 2
        });
        simulation.stop();
    }
}

/// A tool that is killed is noted, one may take its place, and the registry is
/// needed only to join.
#[test]
fn tools_and_the_registry_may_end_while_the_simulation_runs() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = with_others();
    let tmp = TempDir::new();
    let (registry, uri) = registry(&silkit);
    let _controller = controller(&silkit, &uri, &["bus"]);
    let (door, simulation) = door(&tmp, &openeac, Some(&library(&silkit)), json!({"registry": uri, "name": "bus"}));
    let mut events = Events::of(&simulation);
    simulation.start().unwrap();
    let first = Peer::new(&silkit, &uri, "Bcm", "CAN1");
    events.wait_note("silkit: Bcm joined SIL Kit");
    drop(first); // killed
    events.wait_note("silkit: Bcm left SIL Kit");
    let mut second = Peer::new(&silkit, &uri, "Bcm", "CAN1");
    until("the second Bcm receives", || !second.received().is_empty());
    drop(registry);
    std::thread::sleep(Duration::from_millis(100));
    second.send("200 0 01000000");
    until("the Door receives", || got(&door).len() == 1);
    simulation.stop();
}

#[test]
fn a_registry_that_is_not_there_and_a_name_that_is_taken() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = with_others();
    let tmp = TempDir::new();
    let nobody = format!("silkit://127.0.0.1:{}", free_port());
    let (ecu, simulation) = door(&tmp, &openeac, Some(&library(&silkit)), json!({"registry": nobody}));
    let error = simulation.start().unwrap_err().to_string();
    assert!(error.starts_with("silkit: ") && error.contains("egistry"), "{error}");
    assert!(ecu.steps().is_empty());

    let (_registry, uri) = registry(&silkit);
    let _taken = Peer::new(&silkit, &uri, "netsim", "CAN1");
    let (_door, simulation) = door(&tmp, &openeac, Some(&library(&silkit)), json!({"registry": uri}));
    let error = simulation.start().unwrap_err().to_string();
    assert!(error.starts_with("silkit: "), "{error}");
    eprintln!("{error}");
}

#[test]
fn a_library_that_is_missing_or_not_sil_kit() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    for (file, message) in [
        (
            "/nowhere/libSilKit.so",
            "silkit: cannot load the SIL Kit library: /nowhere/libSilKit.so: ",
        ),
        (
            "libc.so.6",
            "silkit: libc.so.6 is not a SIL Kit 5 library: it has no SilKit_Version_Major",
        ),
    ] {
        let (_door, simulation) = door(&tmp, &openeac, Some(Path::new(file)), json!({}));
        let error = simulation.start().unwrap_err().to_string();
        assert!(error.starts_with(message), "{error}");
    }
}

#[test]
fn settings_are_checked_without_sil_kit() {
    let kind = SilKit::new(None);
    assert_eq!(kind.check(&connection(json!({}))), Ok(()));
    assert_eq!(kind.check(&connection(json!({"registry": "silkit://host:1", "name": "x"}))), Ok(()));
    for (settings, message) in [
        (
            json!({"registri": "x"}),
            "unknown key `registri` (a silkit connection has registry and name)",
        ),
        (json!({"registry": 8500}), "registry must be a non-empty string"),
        (json!({"name": ""}), "name must be a non-empty string"),
        (json!({"name": "a\u{0}b"}), "name holds a NUL character"),
    ] {
        assert_eq!(kind.check(&connection(settings)).unwrap_err(), message);
    }
}

// SIL Kit's virtual time leads (adr/0007)

/// SIL Kit's own program that says who starts together.
fn controller(silkit: &Path, registry: &str, names: &[&str]) -> Program {
    let child = Command::new(silkit.join("bin/sil-kit-system-controller"))
        .args(["--connect-uri", registry])
        .args(names)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("sil-kit-system-controller");
    Program(child)
}

/// A tool that follows the shared clock; it stops the run after `steps`, if not 0.
fn clocked(silkit: &Path, registry: &str, name: &str, step_us: u32, steps: u32, id: &str) -> Program {
    clocked_with(silkit, registry, name, step_us, steps, id, None)
}

/// The same with an option of clocked.c.
fn clocked_with(silkit: &Path, registry: &str, name: &str, step_us: u32, steps: u32, id: &str, option: Option<&str>) -> Program {
    let child = Command::new(clocked_program(silkit))
        .args([registry, name, "CAN1", &step_us.to_string(), &steps.to_string(), id])
        .args(option)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    Program(child)
}

/// What a clocked tool printed, once the run has ended.
fn printed(mut tool: Program) -> Vec<String> {
    let lines = BufReader::new(tool.0.stdout.take().unwrap()).lines();
    let lines = lines.map_while(Result::ok).collect();
    assert!(tool.0.wait().unwrap().success());
    lines
}

fn stepped_door(tmp: &TempDir, openeac: &Path, silkit: &Path, registry: &str, time: SimulationTime) -> (StepEcu, Simulation) {
    door_in(tmp, openeac, Some(&library(silkit)), json!({"registry": registry}), time)
}

fn lasting(duration: Duration) -> SimulationTime {
    SimulationTime {
        duration: Some(duration),
        ..SimulationTime::default()
    }
}

/// (simulation time, id) of every Frame of the Trace.
fn trace(events: &mut Events) -> Vec<(u64, u32)> {
    events.1.extend(events.0.try_iter());
    let entries = events.1.iter().filter_map(|e| match &**e {
        Event::Trace(t) => Some((t.sim_us, t.frame.can_id)),
        _ => None,
    });
    entries.collect()
}

/// Two tools of other step sizes than netsim's: nobody runs ahead, no Frame is
/// lost, and every run is the same.
#[test]
fn tools_that_follow_the_shared_clock_run_together_with_the_ecus() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = with_others();
    let mut runs = Vec::new();
    for _ in 0..3 {
        let tmp = TempDir::new();
        let (_registry, uri) = registry(&silkit);
        let controller = controller(&silkit, &uri, &["netsim", "Bcm", "Engine"]);
        let (door, simulation) = stepped_door(&tmp, &openeac, &silkit, &uri, lasting(Duration::from_millis(200)));
        let mut events = Events::of(&simulation);
        let bcm = clocked(&silkit, &uri, "Bcm", 1_000, 0, "200");
        let engine = clocked(&silkit, &uri, "Engine", 2_500, 0, "300");
        simulation.start().unwrap();
        assert!(simulation.wait(20 * SECOND), "{:?}", events.notes());
        let steps = door.steps();
        simulation.stop(); // which stops the tools too
        assert!(!simulation.clock_broke(), "{:?}", events.notes());

        // Every one of the Bcm's Frames, one in each Step but the first.
        let got: Vec<u32> = steps
            .iter()
            .flat_map(|s| s.got.iter().filter(|f| f.1 == 0x200))
            .map(|f| u32::from_le_bytes(f.2[..4].try_into().unwrap()))
            .collect();
        assert_eq!(got, (0..199).collect::<Vec<_>>());
        let trace = trace(&mut events);
        let of = |id| trace.iter().filter(move |t| t.1 == id).map(|t| t.0).collect::<Vec<u64>>();
        assert_eq!(of(0x200), (0..200).map(|ms| ms * 1_000).collect::<Vec<_>>());
        assert_eq!(of(0x300), (0..80).map(|n| n * 2_500).collect::<Vec<_>>());
        assert_eq!(of(0x120), (1..=20).map(|n| n * 10_000 - 500).collect::<Vec<_>>());

        // The Door's Frames, at the start of the Step after; the last may come too late.
        for tool in [bcm, engine] {
            let lines = printed(tool);
            assert!(!lines.contains(&"late".to_string()));
            let door: Vec<&String> = lines.iter().filter(|l| l.ends_with(" 120")).collect();
            let expected: Vec<String> = (1..=20).map(|n| format!("{} 120", n * 10_000)).collect();
            assert!(door.len() >= 19 && door.iter().zip(&expected).all(|(a, b)| **a == *b), "{door:?}");
        }
        // SIL Kit knows that netsim ended in order.
        let log = printed(controller).join("\n");
        assert!(!log.contains("without gracefully") && !log.contains("error state"), "{log}");
        runs.push((trace, steps));
    }
    assert!(runs.iter().all(|r| *r == runs[0]));
}

#[test]
fn a_tool_that_stops_the_run_ends_the_simulation() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = with_others();
    let tmp = TempDir::new();
    let (_registry, uri) = registry(&silkit);
    let _controller = controller(&silkit, &uri, &["netsim", "Bcm"]);
    let (_door, simulation) = stepped_door(&tmp, &openeac, &silkit, &uri, SimulationTime::default());
    let mut events = Events::of(&simulation);
    let bcm = clocked(&silkit, &uri, "Bcm", 1_000, 50, "200");
    simulation.start().unwrap();
    assert!(simulation.wait(20 * SECOND), "{:?}", events.notes());
    let time = simulation.simulation_time();
    assert!((48..=50).contains(&time.as_millis()), "{time:?}");
    simulation.stop();
    events.wait_note("silkit: the outside ended the run, at 0.0");
    assert!(!simulation.clock_broke());
    assert_eq!(printed(bcm).last().unwrap(), "ended after 50 steps");
}

/// A tool that stands still holds them all. When one is lost, SIL Kit grants
/// nobody a step any more: the run ends, and says why.
#[test]
fn the_simulation_waits_for_a_tool_and_ends_when_it_is_killed() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = with_others();
    let tmp = TempDir::new();
    let (_registry, uri) = registry(&silkit);
    let _controller = controller(&silkit, &uri, &["netsim", "Bcm"]);
    let (_door, simulation) = stepped_door(&tmp, &openeac, &silkit, &uri, SimulationTime::default());
    let mut events = Events::of(&simulation);
    let bcm = clocked(&silkit, &uri, "Bcm", 1_000, 0, "200");
    simulation.start().unwrap();
    let now = || simulation.simulation_time();
    until("it runs", || now() > Duration::from_millis(20));

    let signal = |signal: &str| {
        let done = Command::new("kill").args([signal, &bcm.0.id().to_string()]).status().unwrap();
        assert!(done.success());
    };
    signal("-STOP");
    until("it waits", || simulation.waits_for().as_deref() == Some("silkit"));
    let stands = now();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(now(), stands);
    signal("-CONT");
    until("it goes on", || now() > stands + Duration::from_millis(20));
    drop(bcm); // killed
    events.wait_note("silkit: Bcm left SIL Kit");
    assert!(simulation.wait(5 * SECOND), "{:?}", events.notes());
    assert!(simulation.clock_broke());
    events.wait_note("s: Bcm was lost or reported an error");
    let since = Instant::now();
    simulation.stop();
    assert!(since.elapsed() < SECOND);
}

#[test]
fn the_start_waits_for_the_system_controller_and_says_so() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = alone();
    let tmp = TempDir::new();
    let (_registry, uri) = registry(&silkit);
    let (_door, simulation) = stepped_door(&tmp, &openeac, &silkit, &uri, lasting(Duration::from_millis(20)));
    let mut events = Events::of(&simulation);
    let bcm = clocked(&silkit, &uri, "Bcm", 1_000, 0, "200");
    simulation.start().unwrap();
    events.wait_note(&format!("as in: sil-kit-system-controller --connect-uri {uri} netsim Bcm"));
    until("it says so", || simulation.waits_for().as_deref() == Some("silkit"));
    assert_eq!(simulation.simulation_time(), Duration::ZERO);
    let _controller = controller(&silkit, &uri, &["netsim", "Bcm"]);
    assert!(simulation.wait(20 * SECOND));
    simulation.stop();
    printed(bcm); // it has left SIL Kit: a start meanwhile would wait for its answer
                  // stopping while it waits, and starting again at once
    for _ in 0..3 {
        let since = Instant::now();
        simulation.start().unwrap();
        simulation.stop();
        assert!(since.elapsed() < 2 * SECOND);
    }
}

/// A tool without the shared clock is let in, and named.
#[test]
fn a_tool_that_does_not_follow_the_clock_is_noted_and_loses_no_frame() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = with_others();
    let tmp = TempDir::new();
    let (_registry, uri) = registry(&silkit);
    let time = SimulationTime {
        pace: Pace::RealTime,
        ..SimulationTime::default()
    };
    let (door, simulation) = stepped_door(&tmp, &openeac, &silkit, &uri, time);
    let mut events = Events::of(&simulation);
    let mut bcm = Peer::new(&silkit, &uri, "Bcm", "CAN1");
    let _controller = controller(&silkit, &uri, &["netsim"]);
    simulation.start().unwrap();
    until("the Bcm receives", || bcm.received().iter().any(|f| f.starts_with("120 ")));
    for n in 0..100 {
        bcm.send(&format!("200 0 {n:02x}000000"));
    }
    events.wait_note("silkit: Bcm does not follow SIL Kit's shared clock");
    let got = || -> Vec<u8> {
        let steps = door.steps();
        steps.iter().flat_map(|s| s.got.iter().map(|f| f.2[0])).collect()
    };
    until("the Door has them all", || got().len() == 100);
    assert_eq!(got(), (0..100).collect::<Vec<u8>>());
    simulation.stop();
    let notes = events.notes();
    assert_eq!(notes.iter().filter(|n| n.contains("does not follow")).count(), 1, "{notes:?}");
}

/// Nothing starts any more then: netsim says why and does not wait for ever.
#[test]
fn the_run_ends_when_it_cannot_start() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = with_others();
    for (names, option, expected) in [
        (&["netsim", "Bcm"][..], Some("fails"), "Bcm was lost or reported an error"),
        (&["Bcm"], None, "SIL Kit does not let netsim take part"),
    ] {
        let tmp = TempDir::new();
        let (_registry, uri) = registry(&silkit);
        let (_door, simulation) = stepped_door(&tmp, &openeac, &silkit, &uri, lasting(Duration::from_millis(20)));
        let mut events = Events::of(&simulation);
        simulation.start().unwrap();
        let _bcm = clocked_with(&silkit, &uri, "Bcm", 1_000, 0, "200", option);
        let _controller = controller(&silkit, &uri, names);
        assert!(simulation.wait(10 * SECOND), "{:?}", events.notes());
        assert!(simulation.clock_broke());
        events.wait_note(expected);
        simulation.stop();
        assert_eq!(trace(&mut events), []); // nothing of a run it had no part in
    }
}

/// A tool may ask SIL Kit for steps of changing sizes. Those of netsim keep
/// theirs, so its time stays SIL Kit's.
#[test]
fn a_tool_with_steps_of_changing_sizes_does_not_change_netsims() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let _guard = with_others();
    let tmp = TempDir::new();
    let (_registry, uri) = registry(&silkit);
    let _controller = controller(&silkit, &uri, &["netsim", "Bcm"]);
    let (_door, simulation) = stepped_door(&tmp, &openeac, &silkit, &uri, lasting(Duration::from_millis(20)));
    let mut events = Events::of(&simulation);
    let _bcm = clocked_with(&silkit, &uri, "Bcm", 400, 0, "200", Some("dynamic"));
    simulation.start().unwrap();
    assert!(simulation.wait(20 * SECOND), "{:?}", events.notes());
    simulation.stop();
    assert!(!simulation.clock_broke(), "{:?}", events.notes());
    let times: Vec<u64> = trace(&mut events).iter().filter(|t| t.1 == 0x200).map(|t| t.0).collect();
    let last = *times.last().unwrap();
    assert!((19_000..=20_000).contains(&last), "{times:?}");
}
