// SPDX-License-Identifier: Apache-2.0
//! `--save` writes the Simulation as it was asked for (docs/user/cli.md):
//! `rest-of-bus` with the Rest of Bus, `trace` without it, each ECU's attach as
//! given. It saves once the manifests and network are checked, before the
//! ECUs are reached.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::process::Command;

use common::{door_star, needs_openeac, write_manifest, TempDir};

fn saved(command: &str, attach: bool) -> Option<serde_json::Value> {
    let openeac = needs_openeac()?;
    let tmp = TempDir::new();
    // No ECU side serves this socket: the run fails to connect, after saving.
    let door = write_manifest(tmp.path(), &[("Body", "none.sock")], "Door", None, "door.ecu.json");
    let file = tmp.join("door.sim.json");
    let path = |p: &std::path::Path| p.to_str().unwrap().to_string();
    let mut args = vec![
        command.to_string(),
        "--network".into(),
        path(&door_star(&openeac)),
        "--manifest".into(),
        path(&door),
    ];
    if attach {
        args.push("--attach".into());
    }
    args.extend([
        "--connect-timeout".into(),
        "0.1".into(),
        "--quiet".into(),
        "--host-time".into(),
        "--save".into(),
        path(&file),
    ]);
    let o = Command::new(env!("CARGO_BIN_EXE_netsim")).args(&args).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", String::from_utf8_lossy(&o.stderr));
    Some(serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap())
}

#[test]
fn rest_of_bus_saves_a_simulation_with_the_rest_of_bus() {
    let Some(file) = saved("rest-of-bus", true) else { return };
    assert_eq!(file["rest_of_bus"], true);
    assert_eq!(file["ecus"], serde_json::json!([{"manifest": "door.ecu.json", "attach": true}]));
}

#[test]
fn trace_saves_a_simulation_without_the_rest_of_bus() {
    let Some(file) = saved("trace", false) else { return };
    assert_eq!(file["rest_of_bus"], false);
    assert_eq!(file["ecus"], serde_json::json!([{"manifest": "door.ecu.json", "attach": false}]));
}
