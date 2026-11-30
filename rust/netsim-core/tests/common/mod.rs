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
