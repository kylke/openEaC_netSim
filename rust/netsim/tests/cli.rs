// SPDX-License-Identifier: Apache-2.0
//! The netsim-rs command, run as a process: what step 3 gives it (show, and
//! the checks before a Simulation runs). Ported from tests/test_cli.py.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::process::{Command, Output};

use common::{body_star, door_star, needs_openeac, write_manifest, TempDir};

fn netsim(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_netsim-rs")).args(args).output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).unwrap()
}

#[test]
fn show_text() {
    let Some(openeac) = needs_openeac() else { return };
    let o = netsim(&["show", "--network", door_star(&openeac).to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.starts_with("network DOOR  language 1  contributors: oem, door-supplier\n"));
    assert!(out.contains("  Door  oem  claimed by door-supplier\n"));
    assert!(out.contains("  Body 0x120 DoorStatus  8 bytes  sender Door  periodic 100 ms\n"));
    assert!(out.contains("  Body 0x121 DoorWindow  2 bytes  sender Door  on_change\n"));
    assert!(out.contains("-> Door (timeout 200 ms)"));
    assert!(out.contains("raw*0.01 km/h") && out.contains("values 0=closed 1=open") && out.contains("degC"));
    let lines: Vec<&str> = out.lines().collect();
    let status = lines
        .iter()
        .position(|l| *l == "  Body 0x120 DoorStatus  8 bytes  sender Door  periodic 100 ms")
        .unwrap();
    assert!(status < lines.iter().position(|l| l.contains("0x200")).unwrap());
}

#[test]
fn show_json() {
    let Some(openeac) = needs_openeac() else { return };
    let o = netsim(&[
        "show",
        "--network",
        body_star(&openeac).to_str().unwrap(),
        "--value",
        "BODY",
        "--format",
        "json",
    ]);
    assert_eq!(o.status.code(), Some(0));
    let out: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(out["name"], "BODY");
    assert_eq!(out["network"]["contributors"], serde_json::json!(["oem"]));
    let status = &out["network"]["frames"][0];
    assert_eq!(
        (&status["name"], &status["unset"], &status["origin"]),
        (&"DoorStatus".into(), &serde_json::json!(["length"]), &"oem".into())
    );
}

#[test]
fn a_network_that_does_not_load() {
    let tmp = TempDir::new();
    let broken = tmp.write("broken.star", "NET = network(\n");
    let o = netsim(&["show", "--network", broken.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("the network does not load"));
}

#[test]
fn show_needs_a_network() {
    let o = netsim(&["show"]);
    assert_eq!((o.status.code(), stderr(&o).as_str()), (Some(2), "netsim: show needs --network\n"));
}

#[test]
fn no_command_is_a_usage_error() {
    let o = netsim(&[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("netsim: error: the following arguments are required: COMMAND"));
}

#[test]
fn unknown_bus_and_ecu_are_usage_errors() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let body = body_star(&openeac);
    let chassis = write_manifest(tmp.path(), &[("Chassis", "/nowhere")], "Door", None, "chassis.ecu.json");
    let o = netsim(&[
        "trace",
        "--network",
        body.to_str().unwrap(),
        "--manifest",
        chassis.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("bus `Chassis` is not in network BODY"));
    let gateway = write_manifest(tmp.path(), &[("Body", "/nowhere")], "Gateway", None, "gateway.ecu.json");
    let o = netsim(&[
        "rest-of-bus",
        "--network",
        body.to_str().unwrap(),
        "--manifest",
        gateway.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("ECU `Gateway` is not in network BODY"));
}

#[test]
fn a_bad_manifest_is_a_usage_error() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let bad = tmp.write("bad.ecu.json", "{\"format\": \"netsim-ecu/9\"}");
    let o = netsim(&[
        "trace",
        "--network",
        body_star(&openeac).to_str().unwrap(),
        "--manifest",
        bad.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("format 'netsim-ecu/9' is not known"));
}

#[test]
fn an_ecu_under_test_twice() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &[("Body", "/nowhere")], "Door", None, "door.ecu.json");
    let door = door.to_str().unwrap();
    let o = netsim(&[
        "trace",
        "--network",
        body_star(&openeac).to_str().unwrap(),
        "--manifest",
        door,
        "--manifest",
        door,
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("ECU `Door` is under test twice"));
}

#[test]
fn value_needs_a_network() {
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &[("Body", "/nowhere")], "Door", None, "door.ecu.json");
    let o = netsim(&["trace", "--value", "BODY", "--manifest", door.to_str().unwrap()]);
    assert_eq!(
        (o.status.code(), stderr(&o).as_str()),
        (Some(2), "netsim: --value names a value of --network\n")
    );
}
