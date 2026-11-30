// SPDX-License-Identifier: Apache-2.0
//! Black-box Tests of this repository's ECU Applications, played by the Network
//! Simulator (netsim-core, the tools/netsim submodule). ctest
//! (blackbox/CMakeLists.txt) sets EAC_TESTBED_DIR (the testbed/ sources) and
//! EAC_APPS_DIR (the built Applications). Ported from conftest.py.
#![allow(dead_code)]

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use netsim_core::ecu::Ecu;
use netsim_core::network::{self, Network};
use netsim_core::paths::{abspath, normpath};
use netsim_core::rest_of_bus::RestOfBus;
use regex::Regex;

/// apps/door/config.star: buses = {"Body": "CAN0"}; CAN0 is id 0 in target.star.
/// The Door's hand-written ECU Manifests repeat it (manifests.rs).
pub const DOOR_BUSES: [(&str, u64); 1] = [("Body", 0)];

/// Host time: only a guard against a hang, never a test of timing.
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

/// The Door, running. No test may make its stack report an error to Det or
/// the OS: checked when it is dropped, then the Door stops. One Door at a
/// time (tests run in parallel; the Doors would share their socket).
pub struct Door(Ecu, #[allow(dead_code)] MutexGuard<'static, ()>);

impl Deref for Door {
    type Target = Ecu;
    fn deref(&self) -> &Ecu {
        &self.0
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        let console = self.0.console();
        self.0.stop();
        if !std::thread::panicking() {
            let trouble = trouble();
            let reported: Vec<&String> = console.iter().filter(|l| trouble.is_match(l)).collect();
            assert!(reported.is_empty(), "{console:?}");
        }
    }
}

pub fn door() -> Door {
    static ONE_DOOR: Mutex<()> = Mutex::new(());
    let guard = ONE_DOOR.lock().unwrap_or_else(|e| e.into_inner()); // a failed test's Door is gone
    Door(ecu_application("door", &DOOR_BUSES), guard)
}

/// The Bcm, the rest of the body network around the Door; stopped when dropped.
/// Declare it after the Door, so that it stops first.
pub fn bcm(door: &Door) -> RestOfBus {
    RestOfBus::new(door_network(), ["Door"], door.channels()).start().unwrap()
}
