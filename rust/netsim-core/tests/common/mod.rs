// SPDX-License-Identifier: Apache-2.0
//! What the tests share, as tests/conftest.py: where openEaC is, its example
//! networks, temporary folders, and ECU Manifests written for a test.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// openEaC: OPENEAC_DIR; else around this repository when it is openEaC's
/// tools/netsim submodule; else ../openEaC (as tests/conftest.py finds it).
pub fn openeac_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("OPENEAC_DIR") {
        return PathBuf::from(dir);
    }
    let around = root().join("../..");
    if around.join("domains/communication/network.star").exists() {
        return around;
    }
    root().join("../openEaC")
}

/// openEaC's folder, or `None` (with a note) when it is not there. Rust has
/// no skip: a test that needs openEaC returns. With NETSIM_REQUIRE_OPENEAC
/// set, a missing openEaC fails the test.
pub fn needs_openeac() -> Option<PathBuf> {
    let dir = openeac_dir();
    if dir.join("domains/communication/network.star").exists() {
        return Some(dir.canonicalize().unwrap());
    }
    if std::env::var_os("NETSIM_REQUIRE_OPENEAC").is_some_and(|v| !v.is_empty()) {
        panic!("NETSIM_REQUIRE_OPENEAC is set, but openEaC is not at {}", dir.display());
    }
    eprintln!("skipped: openEaC is not at {} (set OPENEAC_DIR)", dir.display());
    None
}

pub fn network_star(openeac: &Path) -> PathBuf {
    openeac.join("domains/communication/network.star")
}

pub fn body_star(openeac: &Path) -> PathBuf {
    openeac.join("testbed/networks/oem/body.star")
}

pub fn door_star(openeac: &Path) -> PathBuf {
    openeac.join("testbed/networks/door-supplier/door.star")
}

/// A folder of its own for a test, removed when dropped (pytest's tmp_path).
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "netsim-test-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path.canonicalize().unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, p: impl AsRef<Path>) -> PathBuf {
        self.0.join(p)
    }

    pub fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes an ECU Manifest (conftest's write_manifest); channels: bus -> socket.
pub fn write_manifest(folder: &Path, channels: &[(&str, &str)], ecu: &str, network: Option<(&Path, Option<&str>)>, name: &str) -> PathBuf {
    let mut data = serde_json::json!({
        "format": "netsim-ecu/1",
        "application": "door",
        "ecu": ecu,
        "channels": channels.iter().map(|(bus, socket)| serde_json::json!({"bus": bus, "kind": "can", "socket": socket})).collect::<Vec<_>>(),
    });
    if let Some((file, value)) = network {
        let mut n = serde_json::json!({"file": file.display().to_string()});
        if let Some(v) = value {
            n["value"] = v.into();
        }
        data["network"] = n;
    }
    let path = folder.join(name);
    std::fs::write(&path, data.to_string()).unwrap();
    path
}

/// Changes fields of a JSON file (test_simulation's _rename).
pub fn change_json(path: &Path, fields: serde_json::Value) {
    let mut data: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (k, v) in fields.as_object().unwrap() {
        data[k] = v.clone();
    }
    std::fs::write(path, data.to_string()).unwrap();
}

// --- conftest's FakeEcuSide ---------------------------------------------------

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use netsim_core::channel::{cobs_decode, cobs_encode, frame_record, parse_record, Record};

/// A hello record on the wire.
pub fn hello(version: u8, controller: u8) -> Vec<u8> {
    let mut out = Vec::new();
    cobs_encode(&[0x00, version, controller], &mut out);
    out
}

/// A frame record on the wire.
pub fn frame_bytes(can_id: u32, data: &[u8], time_us: u32) -> Vec<u8> {
    let mut record = Vec::new();
    frame_record(can_id, data, false, time_us, &mut record);
    let mut out = Vec::new();
    cobs_encode(&record, &mut out);
    out
}

#[derive(Default)]
struct SideState {
    client: Option<UnixStream>,
    received: Vec<u8>,
    /// The client closed its end (or the side was closed).
    done: bool,
}

/// The ECU side of a Bus Channel, as the emulator serves it: a Unix socket
/// server for one client. `send` writes to the client; `received` holds what
/// the client wrote.
pub struct EcuSide {
    pub path: PathBuf,
    state: Arc<(Mutex<SideState>, Condvar)>,
}

impl EcuSide {
    pub fn new(path: PathBuf) -> EcuSide {
        let listener = UnixListener::bind(&path).unwrap();
        let state = Arc::new((Mutex::new(SideState::default()), Condvar::new()));
        let s = state.clone();
        std::thread::spawn(move || {
            let Ok((mut client, _)) = listener.accept() else { return };
            s.0.lock().unwrap().client = Some(client.try_clone().unwrap());
            s.1.notify_all();
            let mut chunk = [0u8; 4096];
            loop {
                match client.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => s.0.lock().unwrap().received.extend_from_slice(&chunk[..n]),
                }
                s.1.notify_all();
            }
            s.0.lock().unwrap().done = true;
            s.1.notify_all();
        });
        EcuSide { path, state }
    }

    /// Waits for the client to connect.
    pub fn connected(&self, timeout: Duration) -> bool {
        let (lock, cv) = &*self.state;
        let state = cv
            .wait_timeout_while(lock.lock().unwrap(), timeout, |s| s.client.is_none())
            .unwrap()
            .0;
        state.client.is_some()
    }

    pub fn send(&self, data: &[u8]) {
        assert!(self.connected(Duration::from_secs(5)), "no client connected");
        let state = self.state.0.lock().unwrap();
        state.client.as_ref().unwrap().write_all(data).unwrap();
    }

    /// Waits for the client to close its end; true when it did.
    pub fn wait_done(&self, timeout: Duration) -> bool {
        let (lock, cv) = &*self.state;
        cv.wait_timeout_while(lock.lock().unwrap(), timeout, |s| !s.done).unwrap().0.done
    }

    pub fn received(&self) -> Vec<u8> {
        self.state.0.lock().unwrap().received.clone()
    }

    fn records(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for run in self.received().split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let mut record = Vec::new();
            if cobs_decode(run, &mut record).is_ok() {
                out.push(record);
            }
        }
        out
    }

    /// How many hello requests the client sent.
    pub fn hello_requests(&self) -> usize {
        self.records().iter().filter(|r| r.as_slice() == [0x02]).count()
    }

    /// The frame records the client sent, as (can_id, data).
    pub fn frames(&self) -> Vec<(u32, Vec<u8>)> {
        self.records()
            .iter()
            .filter_map(|r| match parse_record(r, std::time::Instant::now()) {
                Some(Record::Frame(f)) => Some((f.can_id, f.data().to_vec())),
                _ => None,
            })
            .collect()
    }

    /// Shuts the connection down both ways.
    pub fn close(&self) {
        if let Some(client) = &self.state.0.lock().unwrap().client {
            let _ = client.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl Drop for EcuSide {
    fn drop(&mut self) {
        self.close();
        let _ = std::fs::remove_file(&self.path);
    }
}
