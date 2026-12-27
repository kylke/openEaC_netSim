// SPDX-License-Identifier: Apache-2.0
//! ECU Manifests (spec/ecu-manifest.md): what is read, what is refused.

mod common;

use std::path::{Path, PathBuf};

use common::{door_star, needs_openeac, TempDir};
use netsim_core::manifest;
use netsim_core::network;
use netsim_core::paths::normpath;
use serde_json::{json, Value};

fn door() -> Value {
    json!({
        "format": "netsim-ecu/2",
        "application": "door",
        "ecu": "Door",
        "network": {"file": "../networks/door.star", "value": "DOOR"},
        "command": ["./door-run", "--fast"],
        "channels": [{"bus": "Body", "kind": "can", "controller": 0}],
        "step": {"in": "door.step.in", "out": "/pipes/out"},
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
        (channel.bus.as_str(), channel.kind.as_str(), channel.controller),
        ("Body", "can", 0)
    );
    let pipes = (tmp.join("door.step.in"), PathBuf::from("/pipes/out")); // an absolute one stays
    assert_eq!((m.step.input.clone(), m.step.output.clone()), pipes);
    assert!(m.process().is_some());
}

#[test]
fn a_program_without_a_slash_is_found_on_path() {
    let tmp = TempDir::new();
    let m = manifest::load(&write(tmp.path(), &with(json!({"command": ["qemu-system-arm", "./door.elf"]})))).unwrap();
    assert_eq!(m.command, Some(vec!["qemu-system-arm".into(), "./door.elf".into()]));
}

#[test]
fn without_a_command_and_a_network_it_can_only_be_attached_to() {
    let tmp = TempDir::new();
    let m = manifest::load(&write(tmp.path(), &only(&["format", "application", "ecu", "channels", "step"]))).unwrap();
    assert!(m.process().is_none() && m.command.is_none() && m.network_file.is_none() && m.network_value.is_none());
}

#[test]
fn refused() {
    let can = |bus: &str, controller: Value| json!({"bus": bus, "kind": "can", "controller": controller});
    let cases = [
        (json!({"format": "netsim-ecu/3"}), "format 'netsim-ecu/3' is not known"),
        (json!({"colour": "red"}), "unknown key 'colour'"),
        (json!({"application": ""}), "application must be a non-empty string"),
        (json!({"ecu": ""}), "ecu must be a non-empty string"),
        (json!({"command": []}), "command must be a non-empty list of strings"),
        (json!({"command": "./door-run"}), "command must be a non-empty list of strings"),
        (
            json!({"command": ["./door-run", ""]}),
            "command must be a non-empty list of strings",
        ),
        (json!({"command": ["./door-run", 1]}), "command must be a non-empty list of strings"),
        (json!({"network": "../networks/door.star"}), "network must be an object"),
        (json!({"network": {"value": "DOOR"}}), "network.file must be a non-empty string"),
        (
            json!({"network": {"file": "x.star", "value": ""}}),
            "network.value must be a non-empty string",
        ),
        (
            json!({"network": {"file": "x.star", "values": "DOOR"}}),
            "unknown network key 'values'",
        ),
        (json!({"channels": []}), "channels must be a non-empty list"),
        (json!({"channels": ["Body"]}), "channels[0] must be an object"),
        (
            json!({"channels": [{"bus": "Body", "kind": "ethernet", "controller": 0}]}),
            "channel kind 'ethernet' is not known",
        ),
        (
            json!({"channels": [{"bus": "Body", "kind": "can", "controller": 0, "socket": "s"}]}),
            "unknown channels[0] key 'socket'",
        ),
        (
            json!({"channels": [can("Body", json!(0)), can("Body", json!(1))]}),
            "bus `Body` has two channels",
        ),
        (
            json!({"channels": [can("A", json!(2)), can("B", json!(2))]}),
            "controller 2 has two channels",
        ),
        (json!({"step": null}), "step must be an object with in and out"),
        (json!({"step": 1}), "step must be an object with in and out"),
        (json!({"step": {"in": "i"}}), "step.out must be a non-empty string"),
        (json!({"step": {"in": "i", "out": "o", "speed": 1}}), "unknown step key 'speed'"),
    ];
    let controllers = [json!(null), json!(-1), json!(0.5), json!(32), json!("0")].map(|c| {
        (
            json!({"channels": [can("A", json!(0)), can("B", c)]}),
            "channels[1].controller must be an integer from 0 to 31",
        )
    });
    for (change, message) in cases.into_iter().chain(controllers) {
        let tmp = TempDir::new();
        let path = write(tmp.path(), &with(change.clone()));
        let error = manifest::load(&path).unwrap_err().to_string();
        assert!(error.contains(message), "{change}: {error}");
        assert!(error.starts_with(&format!("{}: ", path.display())), "{error}");
    }
}

/// One written for an earlier netsim says what to do, whatever else it holds.
#[test]
fn the_earlier_format() {
    let tmp = TempDir::new();
    let path = tmp.write("door.ecu.json", &json!({"format": "netsim-ecu/1", "colour": "red"}).to_string());
    let expected = "format 'netsim-ecu/1' is of an earlier netsim, which this one no longer reads: write it as 'netsim-ecu/2' \
                    (spec/ecu-manifest.md, From netsim-ecu/1)";
    assert_eq!(
        manifest::load(&path).unwrap_err().to_string(),
        format!("{}: {expected}", path.display())
    );
}

/// The file must be a JSON object, and its format is checked before anything else.
#[test]
fn an_object_whose_format_is_checked_first() {
    let tmp = TempDir::new();
    let path = tmp.write("door.ecu.json", "[]");
    assert!(manifest::load(&path).unwrap_err().to_string().contains("must be a JSON object"));
    let path = tmp.write("other.ecu.json", &json!({"format": "netsim-ecu/3", "colour": "red"}).to_string());
    let error = manifest::load(&path).unwrap_err().to_string();
    assert!(error.contains("format 'netsim-ecu/3' is not known"), "{error}");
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
        &with(json!({"channels": [{"bus": "Chassis", "kind": "can", "controller": 0}]})),
    ))
    .unwrap();
    assert!(chassis
        .check(&network)
        .unwrap_err()
        .to_string()
        .contains("bus `Chassis` is not in network DOOR (it has Body)"));
}
