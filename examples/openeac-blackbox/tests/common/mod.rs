// SPDX-License-Identifier: Apache-2.0
//! Black-box Tests of this repository's ECU Applications, played by the Network
//! Simulator (netsim-core, the tools/netsim submodule). ctest
//! (blackbox/CMakeLists.txt) sets EAC_TESTBED_DIR (the testbed/ sources) and
//! EAC_APPS_DIR (the built Applications).
#![allow(dead_code)]

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use netsim_core::channel::Frame;
use netsim_core::ecu::Ecu;
use netsim_core::manifest;
use netsim_core::network::{self, Network};
use netsim_core::paths::{abspath, normpath};
use netsim_core::simulation::{Event, Simulation, SimulationTime, Subscription};
use regex::Regex;

/// apps/door/config.star: buses = {"Body": "CAN0"}; CAN0 is id 0 in target.star.
/// The Door's hand-written ECU Manifests repeat it (manifests.rs).
pub const DOOR_BUSES: [(&str, u64); 1] = [("Body", 0)];

/// Host time, as CONSOLE: only a guard against a hang (in one `run_until`, or
/// at the start), never a test of timing.
pub const HANG: Duration = Duration::from_secs(10);
/// How long `wait_console` waits, unless a test says otherwise.
pub const CONSOLE: Duration = Duration::from_secs(2);

pub fn sim_dir() -> PathBuf {
    match std::env::var_os("EAC_TESTBED_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join(".."),
    }
}

pub fn apps_dir() -> PathBuf {
    match std::env::var_os("EAC_APPS_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => sim_dir().join("build/mps2-an386/apps"),
    }
}

/// os.path.realpath: symbolic links resolved, also for a path that does not exist (yet).
pub fn realpath(path: &Path) -> PathBuf {
    let path = normpath(&abspath(path));
    let mut missing = Vec::new();
    let mut existing = path.as_path();
    loop {
        if let Ok(real) = existing.canonicalize() {
            return missing.iter().rev().fold(real, |p, name| p.join(name));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_owned());
                existing = parent;
            }
            _ => return path,
        }
    }
}

fn network(path: &str, value: &str, cell: &'static OnceLock<Arc<Network>>) -> Arc<Network> {
    cell.get_or_init(|| {
        let file = sim_dir().join(path);
        Arc::new(network::load(&file, Some(value)).unwrap_or_else(|e| panic!("{e}")))
    })
    .clone()
}

/// The OEM's Network Description.
pub fn body() -> Arc<Network> {
    static BODY: OnceLock<Arc<Network>> = OnceLock::new();
    network("networks/oem/body.star", "BODY", &BODY)
}

/// The body network as the Door's supplier extends it: what the Door implements.
pub fn door_network() -> Arc<Network> {
    static DOOR: OnceLock<Arc<Network>> = OnceLock::new();
    network("networks/door-supplier/door.star", "DOOR", &DOOR)
}

/// An ECU Application of this repository; buses: bus name -> CAN controller
/// id (its implements(buses), through the Target Description).
pub fn ecu_application(name: &str, buses: &[(&str, u64)]) -> Ecu {
    let directory = apps_dir().join(name);
    let channels = buses.iter().map(|(bus, controller)| (*bus, directory.join(format!("{name}.can{controller}.sock"))));
    Ecu::new([directory.join(format!("{name}-run")).display().to_string()], channels)
        .start()
        .unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// What the Door writes on its console when the stack reports a problem
/// (Door.c, Door_DetError, ErrorHook, ShutdownHook).
fn trouble() -> Regex {
    Regex::new(r"^(Det error|OS error|OS shutdown)").unwrap()
}

/// No test may make the Door's stack report an error to Det or the OS.
fn check_console(console: &[String]) {
    let trouble = trouble();
    let reported: Vec<&String> = console.iter().filter(|l| trouble.is_match(l)).collect();
    assert!(reported.is_empty(), "{console:?}");
}

/// One Door at a time: tests run in parallel, and Doors would share their
/// pipes and their socket.
fn one_door() -> MutexGuard<'static, ()> {
    static ONE_DOOR: Mutex<()> = Mutex::new(());
    ONE_DOOR.lock().unwrap_or_else(|e| e.into_inner()) // a failed test's Door is gone
}

/// The Door in simulation time (adr/0013). It stands still, and only runs in
/// `run_until`: a test takes no longer than the computer needs, and gives the
/// same result every time. Its console is checked when it is dropped.
pub struct Door {
    simulation: Simulation,
    events: Subscription,
    console: Vec<String>,
    _one: MutexGuard<'static, ()>,
}

/// What came out of the Door in one `run_until`.
pub struct Seen {
    /// The Frames it sent, each with its simulation time in us.
    pub frames: Vec<(u64, Frame)>,
    pub console: Vec<String>,
}

impl Door {
    /// Runs until `ms` of simulation time, counted from the Door's start.
    pub fn run_until(&mut self, ms: u64) -> Seen {
        let simulation = &self.simulation;
        let reached = std::thread::scope(|scope| {
            let (done, watched) = std::sync::mpsc::channel::<()>();
            scope.spawn(move || {
                if watched.recv_timeout(HANG) == Err(RecvTimeoutError::Timeout) {
                    simulation.abort(); // the notes below say what it waited for
                }
            });
            let reached = simulation.run_until(Duration::from_millis(ms));
            drop(done);
            reached
        });
        let mut seen = Seen { frames: Vec::new(), console: Vec::new() };
        let mut notes = Vec::new();
        for event in self.events.events.try_iter() {
            match &*event {
                Event::Trace(t) if t.ecu.is_some() => seen.frames.push((t.sim_us.unwrap(), t.frame)),
                Event::Console { line, .. } => seen.console.push(line.clone()),
                Event::Note { text, .. } => notes.push(text.clone()),
                _ => {}
            }
        }
        self.console.extend(seen.console.iter().cloned());
        assert!(reached, "the Door did not get to {ms} ms: {notes:?}, console: {:?}", self.console);
        seen
    }
}

impl Deref for Door {
    type Target = Simulation;
    fn deref(&self) -> &Simulation {
        &self.simulation
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.simulation.stop();
        if !std::thread::panicking() {
            check_console(&self.console);
        }
    }
}

fn start_door(rest_of_bus: bool) -> Door {
    let one = one_door();
    let directory = apps_dir().join("door");
    // The manifest, but for where the Door was built and that it runs right here.
    let mut manifest = manifest::load(&sim_dir().join("apps/door/door.ecu.json")).unwrap_or_else(|e| panic!("{e}"));
    let step = manifest.step.as_mut().unwrap();
    // A Door that stands still sees no Ctrl-C: it must not outlive an
    // interrupted test, or it would hold its pipes against the next.
    let run = directory.join("door-run").display().to_string();
    step.command = Some(["setpriv", "--pdeathsig", "KILL", &run, "--step"].map(String::from).to_vec());
    step.input = directory.join("door.step.in");
    step.output = directory.join("door.step.out");
    let network = Network::clone(&door_network());
    let time = SimulationTime { held: true, ..SimulationTime::default() };
    let simulation = Simulation::in_simulation_time(network, vec![(manifest, false)], rest_of_bus, HANG, time).unwrap();
    // More than any test's events: nothing reads them while it runs.
    let events = simulation.subscribe(1 << 16);
    simulation.start().unwrap();
    Door { simulation, events, console: Vec::new(), _one: one }
}

/// The Door alone.
pub fn door() -> Door {
    start_door(false)
}

/// The Door with the Bcm, the rest of the body network, played around it.
pub fn door_and_bcm() -> Door {
    start_door(true)
}

/// The Door on its Bus Channel, in host time.
pub struct BusChannelDoor(Ecu, #[allow(dead_code)] MutexGuard<'static, ()>);

impl Deref for BusChannelDoor {
    type Target = Ecu;
    fn deref(&self) -> &Ecu {
        &self.0
    }
}

impl Drop for BusChannelDoor {
    fn drop(&mut self) {
        let console = self.0.console();
        self.0.stop();
        if !std::thread::panicking() {
            check_console(&console);
        }
    }
}

pub fn bus_channel_door() -> BusChannelDoor {
    let one = one_door();
    BusChannelDoor(ecu_application("door", &DOOR_BUSES), one)
}
