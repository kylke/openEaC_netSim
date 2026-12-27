// SPDX-License-Identifier: Apache-2.0
//! What netsim prints, whole: `show` of openEaC's networks, the Trace of edge
//! cases, the error messages. Compared with tests/expected/, first recorded
//! from the Python netsim (the parity check's goldens, PERF_REWRITE_PLAN.md
//! step 7). A change of output that is meant: change the docs that say it,
//! then `NETSIM_UPDATE_EXPECTED=1 cargo test --test outputs`, and review the
//! difference of tests/expected/ in the same change.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{body_star, door_star, hello, needs_openeac, write_manifest, EcuSide, TempDir};
use netsim_core::channel::{cobs_encode, frame_record};
use serde_json::{json, Value};

fn expected_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/expected")
        .join(format!("{name}.json"))
}

/// Compares with tests/expected/<name>.json, or writes it (NETSIM_UPDATE_EXPECTED).
fn check(name: &str, got: Value) {
    let path = expected_path(name);
    if std::env::var_os("NETSIM_UPDATE_EXPECTED").is_some_and(|v| !v.is_empty()) {
        std::fs::write(&path, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
        return;
    }
    let want: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        want,
        got,
        "{name}: netsim's output differs from {} (if meant: NETSIM_UPDATE_EXPECTED=1)",
        path.display()
    );
}

/// Paths that depend on the machine, as the expected files write them.
fn normalize(text: &str, tmp: &Path, openeac: &Path) -> String {
    text.replace(&tmp.display().to_string(), "<tmp>")
        .replace(&openeac.display().to_string(), "<openEaC>")
}

/// {exit, stdout (lines, or JSON objects without host_us), stderr (sorted lines)}.
fn result(o: &Output, tmp: &Path, openeac: &Path, jsonl: bool) -> Value {
    let out = normalize(&String::from_utf8_lossy(&o.stdout), tmp, openeac);
    let stdout: Vec<Value> = if jsonl {
        out.lines()
            .map(|l| {
                let mut entry: Value = serde_json::from_str(l).unwrap();
                entry.as_object_mut().unwrap().remove("host_us");
                entry
            })
            .collect()
    } else {
        out.lines().map(|l| json!(l)).collect()
    };
    let err = normalize(&String::from_utf8_lossy(&o.stderr), tmp, openeac);
    let mut stderr: Vec<&str> = err.lines().collect();
    stderr.sort();
    json!({"exit": o.status.code(), "stdout": stdout, "stderr": stderr})
}

fn netsim(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn show() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    for (name, network) in [("body", body_star(&openeac)), ("door", door_star(&openeac))] {
        for format in ["text", "json"] {
            let o = netsim(&["show", "--network", path(&network), "--format", format], tmp.path());
            check(&format!("show-{name}-{format}"), result(&o, tmp.path(), &openeac, false));
        }
    }
}

/// A frame record on the wire, a 29-bit identifier too.
fn frame(can_id: u32, data: &[u8], time_us: u32, extended: bool) -> Vec<u8> {
    let mut record = Vec::new();
    frame_record(can_id, data, extended, time_us, &mut record);
    let mut wire = Vec::new();
    cobs_encode(&record, &mut wire);
    wire
}

/// The Trace of what the Door sends that a network may not expect: an
/// unknown identifier, a Frame too short or too long, another ECU's Frame, the
/// last ECU time, a 29-bit identifier.
#[test]
fn trace_edge_cases() {
    let Some(openeac) = needs_openeac() else { return };
    let records = [
        frame(0x120, &[0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0], 100_000, false),
        frame(0x121, &[0x00, 0x02], 1_000_000, false),
        frame(0x555, &[0xab], 1_000_001, false),
        frame(0x120, &[0x01], 1_000_002, false),
        frame(0x200, &[0x02, 0x34, 0x12, 0x01, 0, 0, 0, 0], 1_000_003, false), // the Bcm's Frame, sent by the Door
        frame(0x120, &[0xff; 8], u32::MAX, false),
        frame(0x1ABCDEF, &[0; 8], 5, true),
    ]
    .concat();
    for format in ["text", "jsonl"] {
        let tmp = TempDir::new();
        let side = EcuSide::new(tmp.join("Door.sock"));
        let manifest = write_manifest(tmp.path(), &[("Body", path(&side.path))], "Door", None, "door.ecu.json");
        let child = Command::new(env!("CARGO_BIN_EXE_netsim"))
            .args([
                "trace",
                "--host-time",
                "--network",
                path(&body_star(&openeac)),
                "--manifest",
                path(&manifest),
                "--format",
                format,
            ])
            .current_dir(tmp.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        side.send(&hello(2, 0));
        side.send(&records);
        std::thread::sleep(Duration::from_millis(300));
        side.close();
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid = child.id();
        let (done, output) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(child.wait_with_output().unwrap()));
        let o = output.recv_timeout(deadline - Instant::now()).unwrap_or_else(|_| {
            let _ = Command::new("kill").args(["-KILL", &pid.to_string()]).status();
            panic!("netsim trace did not exit")
        });
        check(&format!("trace-body-{format}"), result(&o, tmp.path(), &openeac, format == "jsonl"));
    }
}

/// The usage, manifest and network errors, word for word.
#[test]
fn errors() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let bad = tmp.write(
        "bad.ecu.json",
        r#"{"format": "netsim-ecu/1", "application": "x", "ecu": "Door", "chanels": []}"#,
    );
    let ghost = write_manifest(tmp.path(), &[("Body", "x.sock")], "Ghost", None, "ghost.ecu.json");
    let body = body_star(&openeac);
    let nowhere = tmp.join("nowhere.star");
    let cases: [(&str, Vec<&str>); 4] = [
        ("missing network", vec!["show", "--network", path(&nowhere)]),
        ("bad manifest", vec!["trace", "--network", path(&body), "--manifest", path(&bad)]),
        ("unknown ECU", vec!["trace", "--network", path(&body), "--manifest", path(&ghost)]),
        ("no command", vec![]),
    ];
    let got: serde_json::Map<String, Value> = cases
        .into_iter()
        .map(|(name, args)| (name.to_string(), result(&netsim(&args, tmp.path()), tmp.path(), &openeac, false)))
        .collect();
    check("errors", Value::Object(got));
}
