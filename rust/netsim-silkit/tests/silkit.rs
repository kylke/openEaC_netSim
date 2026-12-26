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
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use common::{door_star, frame_bytes, hello, needs_openeac, write_manifest, EcuSide, TempDir};
use netsim_core::connection::{ConnectionKind, SetupConnection, SharedBus};
use netsim_core::simulation::{Event, SetupEcu, Simulation, SimulationSetup};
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
    PEER.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("silkit-peer-{}", std::process::id()));
        let lib = silkit.join("lib");
        let done = Command::new("cc")
            .arg("-Wall")
            .arg("-I")
            .arg(silkit.join("include"))
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/peer/peer.c"))
            .arg("-o")
            .arg(&out)
            .arg("-L")
            .arg(&lib)
            .arg("-lSilKit")
            .arg(format!("-Wl,-rpath,{}", lib.display()))
            .status()
            .expect("a C compiler (cc)");
        assert!(done.success(), "peer.c does not compile");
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

/// The Door under test (a fake ECU side), and the Bcm played outside.
fn door(tmp: &TempDir, openeac: &Path, library: Option<&Path>, settings: serde_json::Value) -> (EcuSide, Arc<Simulation>) {
    let side = EcuSide::new(tmp.join("door.sock"));
    let manifest = write_manifest(tmp.path(), &[("Body", side.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let setup = SimulationSetup {
        connections: vec![connection(settings)],
        ..SimulationSetup::new(vec![SetupEcu::new(manifest, false)]).with_network(door_star(openeac), None)
    };
    let kinds: [Arc<dyn ConnectionKind>; 1] = [Arc::new(SilKit::new(library))];
    (side, Arc::new(setup.create_with(5 * SECOND, &kinds).unwrap()))
}

fn start(simulation: &Arc<Simulation>, side: &EcuSide) {
    let s = simulation.clone();
    let starting = std::thread::spawn(move || s.start());
    side.send(&hello(2, 0));
    starting.join().unwrap().unwrap();
}

#[test]
fn an_outside_tool_plays_the_bcm() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let tmp = TempDir::new();
    let (_registry, uri) = registry(&silkit);
    let (side, simulation) = door(&tmp, &openeac, Some(&library(&silkit)), json!({"registry": uri}));
    let mut events = Events::of(&simulation);
    start(&simulation, &side);
    events.wait_note(&format!("joined {uri} as netsim"));
    let mut bcm = Peer::new(&silkit, &uri, "Bcm", "CAN1");
    events.wait_note("silkit: Bcm joined SIL Kit");

    // To the outside. SIL Kit joins the two controllers some time after the
    // peer is ready, so the first Frames may be missed.
    until("the Bcm receives", || {
        side.send(&frame_bytes(0x120, &[2, 1, 0x23, 0x15, 0, 0, 0, 0], 100));
        std::thread::sleep(Duration::from_millis(20));
        !bcm.received().is_empty()
    });
    assert_eq!(bcm.received()[0], "120 0 0201231500000000");

    // From the outside: standard, extended, without data; then what a Bus Channel cannot carry.
    bcm.send("200 0 02000000");
    bcm.send("18daf110 200 0102");
    bcm.send("201 0 -");
    until("the Door receives", || side.frames().len() == 3);
    assert_eq!(
        side.frames(),
        [(0x200, vec![2, 0, 0, 0]), (0x18daf110, vec![1, 2]), (0x201, vec![])]
    );
    bcm.send("200 1000 02000000"); // CAN FD
    bcm.send("200 10 -"); // remote
    events.wait_note("silkit: bus Body: dropped a CAN FD frame");
    events.wait_note("silkit: bus Body: dropped a remote frame");
    let unknown = Some("unknown".to_string());
    assert_eq!(
        events.outside(),
        [(0x200, false, None), (0x18daf110, true, unknown.clone()), (0x201, false, unknown)]
    );
    assert_eq!(side.frames().len(), 3); // nothing from the Rest of Bus: the Bcm is played outside

    bcm.leave();
    events.wait_note("silkit: Bcm left SIL Kit");
    side.send(&frame_bytes(0x120, &[0; 8], 200)); // to nobody: no error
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
    let (_registry, uri) = registry(&silkit);
    let setup = SimulationSetup {
        connections: vec![connection(json!({"registry": uri}))],
        ..SimulationSetup::new(Vec::new()).with_network(door_star(&openeac), None)
    };
    let kinds: [Arc<dyn ConnectionKind>; 1] = [Arc::new(SilKit::new(Some(&library(&silkit))))];
    let simulation = setup.create_with(SECOND, &kinds).unwrap();
    let bcm = Peer::new(&silkit, &uri, "Bcm", "CAN1");
    for _ in 0..3 {
        let before = bcm.received().len();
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
    let tmp = TempDir::new();
    let (registry, uri) = registry(&silkit);
    let (side, simulation) = door(&tmp, &openeac, Some(&library(&silkit)), json!({"registry": uri, "name": "bus"}));
    let mut events = Events::of(&simulation);
    start(&simulation, &side);
    let first = Peer::new(&silkit, &uri, "Bcm", "CAN1");
    events.wait_note("silkit: Bcm joined SIL Kit");
    drop(first); // killed
    events.wait_note("silkit: Bcm left SIL Kit");
    let mut second = Peer::new(&silkit, &uri, "Bcm", "CAN1");
    until("the second Bcm receives", || {
        side.send(&frame_bytes(0x120, &[0; 8], 100));
        std::thread::sleep(Duration::from_millis(20));
        !second.received().is_empty()
    });
    drop(registry);
    std::thread::sleep(Duration::from_millis(100));
    second.send("200 0 01000000");
    until("the Door receives", || side.frames().len() == 1);
    simulation.stop();
}

#[test]
fn a_registry_that_is_not_there_and_a_name_that_is_taken() {
    let (Some(silkit), Some(openeac)) = (needs_silkit(), needs_openeac()) else {
        return;
    };
    let tmp = TempDir::new();
    let nobody = format!("silkit://127.0.0.1:{}", free_port());
    let (side, simulation) = door(&tmp, &openeac, Some(&library(&silkit)), json!({"registry": nobody}));
    let error = simulation.start().unwrap_err().to_string();
    assert!(error.starts_with("silkit: ") && error.contains("egistry"), "{error}");
    assert!(!side.connected(Duration::ZERO));
    drop(side);

    let (_registry, uri) = registry(&silkit);
    let _taken = Peer::new(&silkit, &uri, "netsim", "CAN1");
    let (_side, simulation) = door(&tmp, &openeac, Some(&library(&silkit)), json!({"registry": uri}));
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
        let (_side, simulation) = door(&tmp, &openeac, Some(Path::new(file)), json!({}));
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
