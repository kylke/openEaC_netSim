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
use std::process::{Command, Output};

use common::{body_star, door_star, needs_openeac, write_manifest, Act, StepEcu, TempDir, EXTENDED};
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

/// {exit, stdout (lines, or JSON objects), stderr (sorted lines, without the speed of the run)}.
fn result(o: &Output, tmp: &Path, openeac: &Path, jsonl: bool) -> Value {
    let out = normalize(&String::from_utf8_lossy(&o.stdout), tmp, openeac);
    let stdout: Vec<Value> = if jsonl {
        out.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    } else {
        out.lines().map(|l| json!(l)).collect()
    };
    let err = normalize(&String::from_utf8_lossy(&o.stderr), tmp, openeac);
    let mut stderr: Vec<&str> = err.lines().filter(|l| !l.contains(" of simulation time in ")).collect();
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

/// The Trace of what the Door sends that a network may not expect: an
/// unknown identifier, a Frame too short or too long, another ECU's Frame, a
/// 29-bit identifier.
#[test]
fn trace_edge_cases() {
    let Some(openeac) = needs_openeac() else { return };
    for format in ["text", "jsonl"] {
        let tmp = TempDir::new();
        let door = StepEcu::new(tmp.path(), "door", |s| {
            Act::Done(match s.until_ns {
                1_002_000 => vec![(0, 0x120, vec![0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0], 102)],
                2_002_000 => vec![
                    (0, 0x121, vec![0x00, 0x02], 1_102),
                    (0, 0x555, vec![0xab], 1_202),
                    (0, 0x120, vec![0x01], 1_302),
                    (0, 0x200, vec![0x02, 0x34, 0x12, 0x01, 0, 0, 0, 0], 1_402), // the Bcm's Frame, sent by the Door
                    (0, 0x120, vec![0xff; 8], 1_502),
                    (0, 0x1ABCDEF | EXTENDED, vec![0; 8], 1_602),
                ],
                _ => return Act::End(Vec::new()),
            })
        });
        let manifest = door.manifest(tmp.path(), "door", "Door");
        let network = body_star(&openeac);
        let args = [
            "trace",
            "--network",
            path(&network),
            "--manifest",
            path(&manifest),
            "--format",
            format,
        ];
        let o = netsim(&args, tmp.path());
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
        r#"{"format": "netsim-ecu/2", "application": "x", "ecu": "Door", "chanels": []}"#,
    );
    let ghost = write_manifest(tmp.path(), &["Body"], "Ghost", None, "ghost.ecu.json");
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
