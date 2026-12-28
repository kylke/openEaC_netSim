// SPDX-License-Identifier: Apache-2.0
//! End to end against openEaC's Door ECU Application, built at
//! testbed/build/mps2-an386/apps/door/. Its door-run script starts QEMU inside
//! openEaC's dev container (tools/dev), with the repository mounted: its step
//! pipes appear at the same place on the host. Skipped without the
//! build, podman, or the container image (never built from here: it is large),
//! unless NETSIM_REQUIRE_DOOR is set.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use common::{change_json, door_star, needs_openeac, write_manifest, TempDir};
use netsim_core::codec::decode;
use netsim_core::simulation::{Event, SetupEcu, SimulationSetup, SimulationTime};

const PERIOD_US: i64 = 100_000;
const TOLERANCE_US: i64 = 1_000; // task scheduling in the ECU, not host jitter: times are ECU times

struct Door {
    openeac: PathBuf,
    /// Where it was built, and its step pipes are.
    folder: PathBuf,
    /// door-run, relative to openEaC's root (where tools/dev runs it).
    run: String,
}

impl Door {
    /// Its ECU Manifest, outside openEaC: tools/dev then runs the command from
    /// openEaC's root, in the container.
    fn manifest(&self, folder: &Path) -> PathBuf {
        let network = door_star(&self.openeac);
        let manifest = write_manifest(folder, &["Body"], "Door", Some((&network, None)), "door.ecu.json");
        change_json(
            &manifest,
            serde_json::json!({
                "command": [self.openeac.join("tools/dev"), self.run],
                "step": {"in": self.folder.join("door.step.in"), "out": self.folder.join("door.step.out")},
            }),
        );
        manifest
    }
}

/// One Door at a time: the tests share its pipes and its container.
static ONE_DOOR: Mutex<()> = Mutex::new(());

/// The Door, or `None` (with a note) when it cannot run here.
fn door() -> Option<Door> {
    let openeac = needs_openeac()?;
    let dir = openeac.join("testbed/build/mps2-an386/apps/door");
    let why_not = || -> Option<String> {
        if !dir.join("door.elf").exists() {
            return Some(format!("the Door ECU is not built ({})", dir.display()));
        }
        if Command::new("podman").arg("--version").stdout(Stdio::null()).status().is_err() {
            return Some("podman is not installed".into());
        }
        let out = Command::new("sha256sum")
            .arg(openeac.join("tools/container/Containerfile"))
            .output()
            .ok()?;
        let tag = String::from_utf8_lossy(&out.stdout)[..12].to_string();
        let exists = Command::new("podman")
            .args(["image", "exists", &format!("localhost/openeac-dev:{tag}")])
            .status()
            .ok()?;
        if !exists.success() {
            return Some(format!(
                "openEaC's dev container image is not built (localhost/openeac-dev:{tag}; run openEaC/tools/dev once)"
            ));
        }
        None
    };
    if let Some(reason) = why_not() {
        if std::env::var_os("NETSIM_REQUIRE_DOOR").is_some_and(|v| !v.is_empty()) {
            panic!("NETSIM_REQUIRE_DOOR is set, but {reason}");
        }
        eprintln!("skipped: {reason}");
        return None;
    }
    Some(Door {
        run: "testbed/build/mps2-an386/apps/door/door-run".into(),
        folder: dir,
        openeac,
    })
}

/// Two runs of 2 s of simulation time: what the Door and the Bcm that netsim
/// plays say to each other, and the same Trace each time.
#[test]
fn netsim_runs_the_door_from_its_manifest_and_plays_the_bcm() {
    let _one = ONE_DOOR.lock().unwrap_or_else(|e| e.into_inner());
    let Some(door) = door() else { return };
    let tmp = TempDir::new();
    let manifest = door.manifest(tmp.path());
    let run = || {
        let o = Command::new(env!("CARGO_BIN_EXE_netsim"))
            .args(["rest-of-bus", "--manifest", manifest.to_str().unwrap(), "--connect-timeout", "60"])
            .args(["--format", "jsonl", "--duration", "2"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&o.stderr).to_string();
        assert_eq!(o.status.code(), Some(0), "{err}");
        assert!(err.contains("door| LockRequest 0") && !err.contains("LockRequest lost"), "{err}");
        String::from_utf8(o.stdout).unwrap()
    };
    let out = run();
    let entries: Vec<serde_json::Value> = out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(entries.iter().all(|e| e["problem"].is_null()), "{out}");
    let times = |name: &str| -> Vec<i64> {
        let sent = entries.iter().filter(|e| e["name"] == name);
        sent.map(|e| e["sim_us"].as_i64().unwrap()).collect()
    };
    assert_eq!(times("BcmCommand"), (0..40).map(|k| 1_000 + 50_000 * k).collect::<Vec<_>>());
    let status = times("DoorStatus");
    assert_eq!(status.len(), 20, "{status:?}");
    assert!(
        status.windows(2).all(|w| (w[1] - w[0] - PERIOD_US).abs() <= TOLERANCE_US),
        "{status:?}"
    );
    let first = entries.iter().find(|e| e["name"] == "DoorStatus").unwrap();
    assert_eq!(
        first["signals"],
        serde_json::json!({"DoorOpen": 0, "DoorLocked": 1, "DoorAngle": 0x123, "DoorTemp": 21})
    );
    assert_eq!(run(), out);
}

#[test]
fn the_library_runs_the_door_and_plays_the_bcm() {
    let _one = ONE_DOOR.lock().unwrap_or_else(|e| e.into_inner());
    let Some(door) = door() else { return };
    let tmp = TempDir::new();
    let time = SimulationTime {
        held: true,
        ..SimulationTime::default()
    };
    let simulation = SimulationSetup::new(vec![SetupEcu::new(door.manifest(tmp.path()), false)])
        .create_with(Duration::from_secs(60), time, &[])
        .unwrap();
    let events = simulation.subscribe(1 << 16).events;
    simulation.start().unwrap();
    // Until that time: what the Door's console said, and its last DoorStatus's DoorLocked.
    let run_until = |ms: u64| {
        assert!(simulation.run_until(Duration::from_millis(ms)));
        let (mut console, mut locked) = (Vec::new(), None);
        for event in events.try_iter() {
            match &*event {
                Event::Console { line, .. } => console.push(line.clone()),
                Event::Trace(t) => {
                    if let Some(status) = t.network_frame().filter(|f| f.name == "DoorStatus") {
                        let signals = decode(status, t.frame.data());
                        locked = signals.into_iter().find(|(n, _)| *n == "DoorLocked").map(|(_, v)| v);
                    }
                }
                _ => {}
            }
        }
        (console, locked)
    };
    let said = |console: &[String], line: &str| console.iter().any(|l| l == line);
    let (console, locked) = run_until(100);
    assert!(said(&console, "LockRequest 0") && locked == Some(1), "{console:?} {locked:?}");
    simulation.set(&[("LockRequest", 2)]).unwrap();
    let (console, locked) = run_until(400);
    assert!(said(&console, "LockRequest 2") && locked == Some(0), "{console:?} {locked:?}");
    simulation.silence("Bcm");
    let (console, _) = run_until(700);
    assert!(said(&console, "LockRequest lost"), "{console:?}");
    simulation.stop();
}
