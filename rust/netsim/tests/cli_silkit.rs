// SPDX-License-Identifier: Apache-2.0
//! The --silkit options (docs/user/cli.md). What crosses a SIL Kit bus is
//! tested in netsim-silkit/tests/silkit.rs: these need no SIL Kit.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::{door_star, needs_openeac, write_manifest, TempDir};
use serde_json::json;

fn rest_of_bus(tmp: &TempDir, openeac: &Path, options: &[&str]) -> Output {
    let door = write_manifest(tmp.path(), &[("Body", "none.sock")], "Door", None, "door.ecu.json");
    Command::new(env!("CARGO_BIN_EXE_netsim"))
        .arg("rest-of-bus")
        .arg("--network")
        .arg(door_star(openeac))
        .arg("--manifest")
        .arg(door)
        .args(["--host-time", "--connect-timeout", "0.1"])
        .args(options)
        .output()
        .unwrap()
}

/// The options make the Simulation file's connection; without the library, no
/// ECU is started and the status is 1.
#[test]
fn the_options_are_saved_and_a_missing_library_stops_the_run() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let file = tmp.join("door.sim.json");
    let options = [
        "--silkit-bus",
        "Body=CAN1",
        "--silkit-ecu",
        "Bcm",
        "--silkit-registry",
        "silkit://host:1234",
        "--silkit-name",
        "lab",
        "--silkit-library",
        "/nowhere/libSilKit.so",
        "--save",
        file.to_str().unwrap(),
    ];
    let failed_to_load = |o: &Output| {
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{err}");
        assert!(
            err.contains("netsim: silkit: cannot load the SIL Kit library: /nowhere/libSilKit.so"),
            "{err}"
        );
        assert!(!err.contains("attaching"), "{err}"); // the Door was not reached for
    };
    failed_to_load(&rest_of_bus(&tmp, &openeac, &options));
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        saved["connections"],
        json!([{"kind": "silkit", "buses": [{"bus": "Body", "name": "CAN1"}], "ecus": ["Bcm"], "registry": "silkit://host:1234", "name": "lab"}])
    );
    let run = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .arg("run")
        .arg(&file)
        .args(["--host-time", "--silkit-library", "/nowhere/libSilKit.so"])
        .output()
        .unwrap();
    failed_to_load(&run);
}

/// --manifest may be left out when a bus is shared; the network must then be given.
#[test]
fn no_ecu_under_test() {
    let Some(openeac) = needs_openeac() else { return };
    let run = |options: &[&str]| {
        let mut netsim = Command::new(env!("CARGO_BIN_EXE_netsim"));
        netsim.args(["rest-of-bus", "--silkit-library", "/nowhere/libSilKit.so"]);
        let o = netsim.args(options).output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stderr).into_owned())
    };
    let door = door_star(&openeac);
    let (status, err) = run(&["--silkit-bus", "Body", "--network", door.to_str().unwrap()]);
    assert_eq!(status, Some(1), "{err}"); // as far as the library
    assert!(err.contains("cannot load the SIL Kit library"), "{err}");
    let (status, err) = run(&["--silkit-bus", "Body"]);
    assert_eq!(status, Some(2), "{err}");
    assert!(err.contains("no network"), "{err}");
    let (status, err) = run(&["--network", door.to_str().unwrap()]);
    assert_eq!(status, Some(2), "{err}");
    assert!(err.contains("--manifest"), "{err}");
}

#[test]
fn usage_errors() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    for (options, message) in [
        (vec!["--silkit-ecu", "Bcm"], "--silkit-bus"),
        (vec!["--silkit-bus", "Body="], "give BUS, or BUS=NAME"),
        (
            vec!["--silkit-bus", "Bdy"],
            "connections[0]: bus `Bdy` is not in network DOOR (it has Body)",
        ),
        (vec!["--silkit-bus", "Body", "--silkit-name", ""], "name must be a non-empty string"),
    ] {
        let o = rest_of_bus(&tmp, &openeac, &options);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{options:?}: {err}");
        assert!(err.contains(message), "{options:?}: {err}");
    }
}
