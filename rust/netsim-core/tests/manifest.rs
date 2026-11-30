// SPDX-License-Identifier: Apache-2.0
//! ECU Manifests (spec/ecu-manifest.md): what is read, what is refused.
//! Ported from tests/test_manifest.py.

mod common;

use std::path::{Path, PathBuf};

use common::{door_star, needs_openeac, TempDir};
use netsim_core::manifest;
use netsim_core::network;
use netsim_core::paths::normpath;
use serde_json::{json, Value};

fn door() -> Value {
    json!({
        "format": "netsim-ecu/1",
        "application": "door",
        "ecu": "Door",
        "network": {"file": "../networks/door.star", "value": "DOOR"},
        "command": ["./door-run", "--fast"],
        "channels": [{"bus": "Body", "kind": "can", "controller": 0, "socket": "door.can0.sock"}],
    })
}

/// DOOR | change, as Python's dict union.
fn with(change: Value) -> Value {
    let mut data = door();
    for (k, v) in change.as_object().unwrap() {
        data[k] = v.clone();
    }
    data
}

fn only(keys: &[&str]) -> Value {
    let data = door();
    Value::Object(keys.iter().map(|k| (k.to_string(), data[*k].clone())).collect())
}

fn write(folder: &Path, data: &Value) -> PathBuf {
    let path = folder.join("door.ecu.json");
    std::fs::write(&path, data.to_string()).unwrap();
    path
}

#[test]
fn paths_are_relative_to_the_manifest() {
    let tmp = TempDir::new();
    let m = manifest::load(&write(tmp.path(), &door())).unwrap();
    assert_eq!((m.application.as_str(), m.ecu.as_str()), ("door", "Door"));
    assert_eq!(m.directory(), tmp.path());
    // Only the program is a path.
    assert_eq!(m.command, Some(vec![tmp.join("door-run").display().to_string(), "--fast".into()]));
    assert_eq!(m.network_file, Some(normpath(&tmp.join("../networks/door.star"))));
    assert_eq!(m.network_value.as_deref(), Some("DOOR"));
    let [channel] = &m.channels[..] else { panic!() };
    assert_eq!(
        (channel.bus.as_str(), channel.kind.as_str(), channel.controller, &channel.socket),
        ("Body", "can", Some(0), &tmp.join("door.can0.sock"))
    );
}

#[test]
fn a_program_without_a_slash_is_found_on_path() {
    let tmp = TempDir::new();
    let m = manifest::load(&write(tmp.path(), &with(json!({"command": ["qemu-system-arm", "./door.elf"]})))).unwrap();
    assert_eq!(m.command, Some(vec!["qemu-system-arm".into(), "./door.elf".into()]));
}

#[test]
fn absolute_paths_stay() {
    let tmp = TempDir::new();
    let data = with(json!({"channels": [{"bus": "Body", "kind": "can", "socket": "/run/door.sock"}]}));
    assert_eq!(
        manifest::load(&write(tmp.path(), &data)).unwrap().channels[0].socket,
        PathBuf::from("/run/door.sock")
    );
}

#[test]
fn only_format_application_ecu_and_channels_are_required() {
    let tmp = TempDir::new();
    let m = manifest::load(&write(tmp.path(), &only(&["format", "application", "ecu", "channels"]))).unwrap();
    assert!(m.command.is_none() && m.network_file.is_none() && m.network_value.is_none());
}

#[test]
fn refused() {
    let cases = [
        (json!({"format": "netsim-ecu/2"}), "format 'netsim-ecu/2' is not known"),
        (json!({"colour": "red"}), "unknown key 'colour'"),
        (json!({"ecu": ""}), "ecu must be a non-empty string"),
        (json!({"command": []}), "command must be a non-empty list"),
        (json!({"command": "./door-run"}), "command must be a non-empty list"),
        (json!({"network": {"value": "DOOR"}}), "network.file must be"),
        (
            json!({"network": {"file": "x.star", "values": "DOOR"}}),
            "unknown network key 'values'",
        ),
        (json!({"channels": []}), "channels must be a non-empty list"),
        (
            json!({"channels": [{"bus": "Body", "kind": "ethernet", "socket": "s"}]}),
            "channel kind 'ethernet' is not known",
        ),
        (
            json!({"channels": [{"bus": "Body", "kind": "can", "socket": "a"}, {"bus": "Body", "kind": "can", "socket": "b"}]}),
            "bus `Body` has two",
        ),
        (
            json!({"channels": [{"bus": "Body", "kind": "can", "socket": "s", "controller": -1}]}),
            "controller must be",
        ),
        (json!({"channels": [{"bus": "Body", "kind": "can"}]}), "channels[0].socket must be"),
    ];
    for (change, message) in cases {
        let tmp = TempDir::new();
        let path = write(tmp.path(), &with(change.clone()));
        let error = manifest::load(&path).unwrap_err().to_string();
        assert!(error.contains(message), "{change}: {error}");
        assert!(error.starts_with(&format!("{}: ", path.display())), "{error}");
    }
}

#[test]
fn not_json() {
    let tmp = TempDir::new();
    let path = tmp.write("door.ecu.json", "{");
    assert!(manifest::load(&path).unwrap_err().to_string().contains("not JSON"));
}

#[test]
fn missing_file() {
    let tmp = TempDir::new();
    assert!(manifest::load(&tmp.join("none.ecu.json"))
        .unwrap_err()
        .to_string()
        .contains("No such file"));
}

#[test]
fn check_against_the_network() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let network = network::load(&door_star(&openeac), None).unwrap();
    manifest::load(&write(tmp.path(), &door())).unwrap().check(&network).unwrap();
    let gateway = manifest::load(&write(tmp.path(), &with(json!({"ecu": "Gateway"})))).unwrap();
    assert!(gateway
        .check(&network)
        .unwrap_err()
        .to_string()
        .contains("ECU `Gateway` is not in network DOOR"));
    let chassis = manifest::load(&write(
        tmp.path(),
        &with(json!({"channels": [{"bus": "Chassis", "kind": "can", "socket": "s"}]})),
    ))
    .unwrap();
    assert!(chassis
        .check(&network)
        .unwrap_err()
        .to_string()
        .contains("bus `Chassis` is not in network DOOR (it has Body)"));
}

#[test]
fn an_attach_only_manifest_has_no_process() {
    let tmp = TempDir::new();
    let m = manifest::load(&write(tmp.path(), &only(&["format", "application", "ecu", "channels"]))).unwrap();
    let error = m.ecu_process().err().unwrap().to_string();
    assert!(error.contains("can only be attached to"), "{error}");
}
