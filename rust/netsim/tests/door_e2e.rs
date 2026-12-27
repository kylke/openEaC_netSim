// SPDX-License-Identifier: Apache-2.0
//! End to end against openEaC's Door ECU Application, built at
//! testbed/build/mps2-an386/apps/door/. Its door-run script starts QEMU inside
//! openEaC's dev container (tools/dev), with the repository mounted: its Bus
//! Channel socket appears at the same place on the host. Skipped without the
//! build, podman, or the container image (never built from here: it is large).

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{change_json, door_star, needs_openeac, write_manifest, TempDir};
use netsim_core::codec::decode;
use netsim_core::ecu::Ecu;
use netsim_core::network;
use netsim_core::rest_of_bus::RestOfBus;

const PERIOD_US: i64 = 100_000;
const TOLERANCE_US: i64 = 1_000; // task scheduling in the ECU, not host jitter: times are ECU times

struct Door {
    openeac: PathBuf,
    socket: PathBuf,
    /// door-run, relative to openEaC's root (where tools/dev runs it).
    run: String,
}

impl Door {
    fn command(&self) -> Vec<String> {
        vec![self.openeac.join("tools/dev").display().to_string(), self.run.clone()]
    }
}

/// One Door at a time: the tests share its socket and its container.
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
        eprintln!("skipped: {reason}");
        return None;
    }
    Some(Door {
        socket: dir.join("door.can0.sock"),
        run: "testbed/build/mps2-an386/apps/door/door-run".into(),
        openeac,
    })
}

/// The manifest's command runs from its folder (outside openEaC: tools/dev
/// then runs it from openEaC's root, in the container).
#[test]
fn netsim_starts_the_door_from_its_manifest_and_plays_the_bcm() {
    let _one = ONE_DOOR.lock().unwrap_or_else(|e| e.into_inner());
    let Some(door) = door() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(
        tmp.path(),
        &[("Body", door.socket.to_str().unwrap())],
        "Door",
        Some((&door_star(&door.openeac), None)),
        "door.ecu.json",
    );
    change_json(&manifest, serde_json::json!({ "command": door.command() }));
    let mut netsim = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args([
            "rest-of-bus",
            "--host-time",
            "--manifest",
            manifest.to_str().unwrap(),
            "--format",
            "jsonl",
            "--connect-timeout",
            "60",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let err = Arc::new(Mutex::new(Vec::<String>::new()));
    let (e, stderr) = (err.clone(), netsim.stderr.take().unwrap());
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            e.lock().unwrap().push(line);
        }
    });
    let mut stdout = netsim.stdout.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + Duration::from_secs(90);
    while !err.lock().unwrap().iter().any(|l| l.starts_with("door| LockRequest")) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(1500)); // more than the 200 ms timeout, many times over
    Command::new("kill").args(["-TERM", &netsim.id().to_string()]).status().unwrap();
    let status = netsim.wait().unwrap();
    let out = out.join().unwrap();
    reader.join().unwrap();
    let err = err.lock().unwrap().clone();
    let log = err.join("\n");
    assert_eq!(status.code(), Some(0), "{log}");
    assert!(
        err.iter()
            .any(|l| l == "netsim: door: Bus Channel Body: controller 0, protocol version 2"),
        "{log}"
    );
    let entries: Vec<serde_json::Value> = out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let status: Vec<&serde_json::Value> = entries.iter().filter(|e| e["dir"] == "rx" && e["name"] == "DoorStatus").collect();
    assert!(status.len() >= 10, "{log}");
    assert_eq!(
        status[0]["signals"],
        serde_json::json!({"DoorOpen": 0, "DoorLocked": 1, "DoorAngle": 0x123, "DoorTemp": 21})
    );
    let periods: Vec<i64> = status
        .windows(2)
        .map(|w| w[1]["time_us"].as_i64().unwrap() - w[0]["time_us"].as_i64().unwrap())
        .collect();
    assert!(periods.iter().all(|p| (p - PERIOD_US).abs() <= TOLERANCE_US), "{periods:?}");
    assert!(entries.iter().filter(|e| e["dir"] == "rx").all(|e| e["problem"].is_null()));
    assert!(entries.iter().any(|e| e["dir"] == "tx" && e["name"] == "BcmCommand"));
    let lock: Vec<&String> = err.iter().filter(|l| l.starts_with("door| LockRequest")).collect();
    assert!(!lock.is_empty(), "{log}");
    assert!(!lock[..lock.len() - 1].iter().any(|l| *l == "door| LockRequest lost"), "{log}"); // the last may follow netsim's stop
    assert!(!door.socket.exists());
}

fn next_status(ecu: &Ecu) -> netsim_core::channel::Frame {
    let channel = ecu.channel("Body").unwrap();
    loop {
        let frame = channel.receive(Duration::from_secs(2)).expect("a DoorStatus within 2 s");
        if frame.can_id == 0x120 {
            return frame;
        }
    }
}

#[test]
fn the_library_runs_the_door_and_plays_the_bcm() {
    let _one = ONE_DOOR.lock().unwrap_or_else(|e| e.into_inner());
    let Some(door) = door() else { return };
    let network = Arc::new(network::load(&door_star(&door.openeac), None).unwrap());
    let ecu = Ecu::new(door.command(), [("Body", &door.socket)])
        .connect_timeout(Duration::from_secs(60))
        .cwd(&door.openeac)
        .start()
        .unwrap();
    let bcm = RestOfBus::new(network.clone(), ["Door"], ecu.channels()).start().unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ecu.wait_console("^LockRequest 0$", Duration::from_secs(10)).unwrap();
        ecu.drain_console();
        bcm.set(&[("LockRequest", 2)]).unwrap();
        ecu.wait_console("^LockRequest 2$", Duration::from_secs(5)).unwrap();
        next_status(&ecu); // possibly built before the request
        let status = network.frame("DoorStatus").unwrap();
        let locked = decode(status, next_status(&ecu).data())
            .into_iter()
            .find(|(n, _)| *n == "DoorLocked")
            .unwrap()
            .1;
        assert_eq!(locked, 0);
        bcm.silence("Bcm");
        ecu.wait_console("^LockRequest lost$", Duration::from_secs(2)).unwrap();
    }));
    bcm.stop();
    ecu.stop();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

/// Two runs of 2 s of simulation time, in the container: the same Trace.
#[test]
fn the_door_runs_in_simulation_time() {
    let _one = ONE_DOOR.lock().unwrap_or_else(|e| e.into_inner());
    let Some(door) = door() else { return };
    let tmp = TempDir::new();
    let manifest = write_manifest(
        tmp.path(),
        &[("Body", door.socket.to_str().unwrap())],
        "Door",
        Some((&door_star(&door.openeac), None)),
        "door.ecu.json",
    );
    let folder = door.socket.parent().unwrap();
    let mut command = door.command();
    command.push("--step".into());
    change_json(
        &manifest,
        serde_json::json!({
            "channels": [{"bus": "Body", "kind": "can", "controller": 0, "socket": door.socket}],
            "step": {"command": command, "in": folder.join("door.step.in"), "out": folder.join("door.step.out")},
        }),
    );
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
    assert_eq!(run(), out);
}
