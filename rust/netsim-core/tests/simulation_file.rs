// SPDX-License-Identifier: Apache-2.0
//! Simulation files (spec/simulation-file.md), and how a Simulation's network
//! is chosen; running a Simulation is tested in simulation.rs.

mod common;

use common::{body_star, change_json, door_star, needs_openeac, write_manifest, TempDir};
use netsim_core::simulation::{SetupEcu, SimulationSetup};
use serde_json::{json, Value};

#[test]
fn the_network_comes_from_the_manifests_when_they_agree() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = door_star(&openeac);
    let a = write_manifest(tmp.path(), &["Body"], "Door", Some((&door, Some("DOOR"))), "a.ecu.json");
    let b = write_manifest(tmp.path(), &["Body"], "Bcm", Some((&door, Some("DOOR"))), "b.ecu.json");
    change_json(&b, json!({"application": "bcm"}));
    let setup = SimulationSetup::new(vec![SetupEcu::new(&a, false), SetupEcu::new(&b, false)]);
    assert_eq!(setup.check().unwrap().network.name, "DOOR");
}

#[test]
fn manifests_naming_different_networks_need_the_simulations() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let a = write_manifest(tmp.path(), &["Body"], "Door", Some((&door_star(&openeac), None)), "a.ecu.json");
    let b = write_manifest(tmp.path(), &["Body"], "Bcm", Some((&body_star(&openeac), None)), "b.ecu.json");
    change_json(&b, json!({"application": "bcm"}));
    let setup = SimulationSetup::new(vec![SetupEcu::new(&a, false), SetupEcu::new(&b, false)]);
    let error = setup.check().unwrap_err().to_string();
    assert_eq!(
        error,
        "the ECU Manifests name different networks (body.star, door.star): give the Simulation's"
    );
    assert_eq!(setup.with_network(body_star(&openeac), None).check().unwrap().network.name, "BODY");
}

#[test]
fn no_network_at_all() {
    let tmp = TempDir::new();
    let a = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    let error = SimulationSetup::new(vec![SetupEcu::new(&a, false)])
        .check()
        .unwrap_err()
        .to_string();
    assert!(error.contains("no network"), "{error}");
}

#[test]
fn a_network_file_that_is_missing() {
    let tmp = TempDir::new();
    let none = tmp.join("none.star");
    let a = write_manifest(tmp.path(), &["Body"], "Door", Some((&none, None)), "door.ecu.json");
    let error = SimulationSetup::new(vec![SetupEcu::new(&a, false)])
        .check()
        .unwrap_err()
        .to_string();
    assert!(error.contains("none.star: No such file"), "{error}");
}

#[test]
fn an_ecu_under_test_twice() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    let setup =
        SimulationSetup::new(vec![SetupEcu::new(&door, false), SetupEcu::new(&door, false)]).with_network(body_star(&openeac), None);
    assert_eq!(setup.check().unwrap_err().to_string(), "ECU `Door` is under test twice");
}

#[test]
fn a_simulation_file_round_trips_with_relative_paths() {
    let tmp = TempDir::new();
    std::fs::create_dir(tmp.join("ecus")).unwrap();
    let manifest = write_manifest(&tmp.join("ecus"), &["Body"], "Door", None, "door.ecu.json");
    let setup = SimulationSetup {
        rest_of_bus: false,
        ..SimulationSetup::new(vec![SetupEcu::new(&manifest, true)]).with_network(tmp.join("net/body.star"), Some("BODY"))
    };
    let path = tmp.join("door.sim.json");
    setup.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let saved: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        saved,
        json!({
            "format": "netsim-simulation/1",
            "network": {"file": "net/body.star", "value": "BODY"},
            "ecus": [{"manifest": "ecus/door.ecu.json", "attach": true}],
            "rest_of_bus": false,
        })
    );
    // Written as Python's json.dump(..., indent=2) writes it, in this order.
    assert_eq!(
        text,
        "{\n  \"format\": \"netsim-simulation/1\",\n  \"network\": {\n    \"file\": \"net/body.star\",\n    \"value\": \"BODY\"\n  },\n  \"ecus\": [\n    {\n      \"manifest\": \"ecus/door.ecu.json\",\n      \"attach\": true\n    }\n  ],\n  \"rest_of_bus\": false\n}\n"
    );
    assert_eq!(SimulationSetup::load(&path).unwrap(), setup);
}

#[test]
fn only_format_and_ecus_are_required() {
    let tmp = TempDir::new();
    let path = tmp.write(
        "door.sim.json",
        &json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "door.ecu.json"}]}).to_string(),
    );
    assert_eq!(
        SimulationSetup::load(&path).unwrap(),
        SimulationSetup::new(vec![SetupEcu::new(tmp.join("door.ecu.json"), false)])
    );
}

#[test]
fn refused() {
    let cases = [
        (
            json!({"format": "netsim-simulation/2", "ecus": []}),
            "format 'netsim-simulation/2' is not known",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": []}),
            "ecus must be a non-empty list",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "speed": 2}),
            "unknown key 'speed'",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a", "atach": true}]}),
            "unknown ecus[0] key 'atach'",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a", "attach": "yes"}]}),
            "attach must be true or false",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{}]}),
            "must be an object with a manifest",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "network": {"value": "X"}}),
            "network must be an object with a file",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "rest_of_bus": 1}),
            "rest_of_bus must be true or false",
        ),
    ];
    for (data, message) in cases {
        let tmp = TempDir::new();
        let path = tmp.write("bad.sim.json", &data.to_string());
        let error = SimulationSetup::load(&path).unwrap_err().to_string();
        assert!(error.contains(message), "{data}: {error}");
    }
}

#[test]
fn a_path_sharing_only_the_root_is_saved_absolute() {
    let tmp = TempDir::new();
    let setup = SimulationSetup::new(vec![SetupEcu::new("/opt/ecus/door.ecu.json", false)]);
    let path = tmp.join("door.sim.json");
    setup.save(&path).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["ecus"][0]["manifest"], "/opt/ecus/door.ecu.json");
    assert_eq!(SimulationSetup::load(&path).unwrap(), setup);
}

/// What `refused` does not reach of spec/simulation-file.md: the network's own
/// fields, a file that is not an object, and the format checked first.
#[test]
fn refused_too() {
    let cases: Vec<(String, &str)> = vec![
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "network": {"file": "n.star", "value": ""}}).to_string(),
            "network.value must be a non-empty string",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "network": {"file": "n.star", "value": 1}}).to_string(),
            "network.value must be a non-empty string",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "network": {"file": "n.star", "value": null}}).to_string(),
            "network.value must be a non-empty string",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "network": {"file": ""}}).to_string(),
            "network must be an object with a file",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "network": {"file": "n.star", "name": "X"}}).to_string(),
            "unknown network key 'name'",
        ),
        (
            json!({"format": "netsim-simulation/1", "ecus": [{"manifest": ""}]}).to_string(),
            "ecus[0] must be an object with a manifest",
        ),
        (json!(["netsim-simulation/1"]).to_string(), "must be a JSON object"),
        // the format first: an unknown key of a format netsim does not know is not reported
        (
            json!({"format": "netsim-simulation/2", "speed": 2, "ecus": []}).to_string(),
            "format 'netsim-simulation/2' is not known",
        ),
        ("{".to_string(), "not JSON"),
    ];
    for (data, message) in cases {
        let tmp = TempDir::new();
        let path = tmp.write("bad.sim.json", &data);
        let error = SimulationSetup::load(&path).unwrap_err().to_string();
        assert!(error.contains(message), "{data}: {error}");
        assert!(error.starts_with(&path.display().to_string()), "{error}");
    }
}

/// spec/simulation-file.md, Writing: `network` only when the Simulation has
/// its own, `value` only when there is one; `attach` and `rest_of_bus` always.
#[test]
fn a_writer_leaves_out_only_the_network_and_its_value() {
    let tmp = TempDir::new();
    let path = tmp.join("door.sim.json");
    let setup = SimulationSetup::new(vec![SetupEcu::new(tmp.join("door.ecu.json"), false)]);
    setup.save(&path).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved,
        json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "door.ecu.json", "attach": false}], "rest_of_bus": true})
    );
    let setup = setup.with_network(tmp.join("body.star"), None);
    setup.save(&path).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["network"], json!({"file": "body.star"}));
    assert_eq!(SimulationSetup::load(&path).unwrap(), setup);
}

/// spec/simulation-file.md, Outside connections: what every kind has is read,
/// what only its kind knows is kept for it, and all of it is saved again.
#[test]
fn connections_round_trip_with_their_kinds_settings() {
    let tmp = TempDir::new();
    let connections = json!([
        {"kind": "silkit", "buses": [{"bus": "Body", "name": "CAN1"}, {"bus": "Chassis"}], "ecus": ["Bcm"], "name": "lab", "registry": "silkit://localhost:8500"},
        {"kind": "other", "buses": [{"bus": "Rear"}]},
    ]);
    let file = json!({
        "format": "netsim-simulation/1",
        "ecus": [{"manifest": "door.ecu.json", "attach": false}],
        "connections": connections,
        "rest_of_bus": true,
    });
    let path = tmp.write("door.sim.json", &file.to_string());
    let setup = SimulationSetup::load(&path).unwrap();
    let c = &setup.connections[0];
    assert_eq!((c.kind.as_str(), c.ecus.as_slice()), ("silkit", ["Bcm".to_string()].as_slice()));
    assert_eq!(
        c.buses.iter().map(|b| (b.bus.as_str(), b.outside_name())).collect::<Vec<_>>(),
        [("Body", "CAN1"), ("Chassis", "Chassis")]
    );
    assert_eq!(c.settings.get("registry"), Some(&json!("silkit://localhost:8500")));
    let again = tmp.join("again.sim.json");
    setup.save(&again).unwrap();
    let text = std::fs::read_to_string(&again).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), file);
    let at = |key: &str| text.find(key).unwrap_or_else(|| panic!("{key} in {text}"));
    assert!(at("\"ecus\"") < at("\"connections\"") && at("\"connections\"") < at("\"rest_of_bus\""));
    assert!(at("[\n        \"Bcm\"") < at("\"lab\"")); // the kind's settings come last
    assert!(at("\"kind\"") < at("\"buses\"") && at("\"bus\"") < at("\"name\"") && at("\"buses\"") < at("\"registry\""));
    assert_eq!(SimulationSetup::load(&again).unwrap(), setup);
}

/// A number is written as it was read, whatever its size, and a setting named
/// as a field of every connection (a caller's: no file has one) is left out.
#[test]
fn a_settings_numbers_keep_their_digits() {
    let tmp = TempDir::new();
    let numbers = "[0, -0, 0.10, 1.5, 1e-5, 1e+400, 1.00000000000000000001, 99999999999999999999999999999999999999999999999999]";
    let text = format!(
        r#"{{"format": "netsim-simulation/1", "ecus": [], "connections": [{{"kind": "k", "buses": [{{"bus": "Body"}}], "n": {numbers}}}]}}"#
    );
    let mut setup = SimulationSetup::load(&tmp.write("a.sim.json", &text)).unwrap();
    let path = tmp.join("b.sim.json");
    setup.save(&path).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    let flat: String = saved.split_whitespace().collect();
    assert!(flat.contains(&format!("\"n\":{}", numbers.replace(' ', ""))), "{saved}");
    assert_eq!(SimulationSetup::load(&path).unwrap(), setup);

    setup.connections[0].settings.insert("kind".into(), json!("other"));
    setup.save(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
}

/// Without an ECU under test: `ecus` may then be empty or left out, and a
/// writer writes it.
#[test]
fn a_file_with_connections_needs_no_ecu() {
    let tmp = TempDir::new();
    let connections = json!([{"kind": "silkit", "buses": [{"bus": "Body"}]}]);
    let without = json!({"format": "netsim-simulation/1", "connections": connections});
    let empty = json!({"format": "netsim-simulation/1", "ecus": [], "connections": connections});
    let setup = SimulationSetup::load(&tmp.write("a.sim.json", &without.to_string())).unwrap();
    assert!(setup.ecus.is_empty());
    assert_eq!(SimulationSetup::load(&tmp.write("b.sim.json", &empty.to_string())).unwrap(), setup);
    let path = tmp.join("c.sim.json");
    setup.save(&path).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["ecus"], json!([]));
    let bad = json!({"format": "netsim-simulation/1", "ecus": {}, "connections": connections});
    let error = SimulationSetup::load(&tmp.write("d.sim.json", &bad.to_string())).unwrap_err();
    assert!(error.to_string().contains("ecus must be a non-empty list"), "{error}");
}

#[test]
fn refused_connections() {
    let cases = [
        (json!({}), "connections must be a list"),
        (json!([1]), "connections[0] must be an object with a kind"),
        (
            json!([{"buses": [{"bus": "Body"}]}]),
            "connections[0] must be an object with a kind",
        ),
        (json!([{"kind": "x"}]), "connections[0].buses must be a non-empty list"),
        (json!([{"kind": "x", "buses": []}]), "connections[0].buses must be a non-empty list"),
        (
            json!([{"kind": "x", "buses": ["Body"]}]),
            "connections[0].buses[0] must be an object with a bus",
        ),
        (
            json!([{"kind": "x", "buses": [{"bus": "Body", "nme": "a"}]}]),
            "connections[0]: unknown buses[0] key 'nme'",
        ),
        (
            json!([{"kind": "x", "buses": [{"bus": "Body", "name": ""}]}]),
            "connections[0].buses[0].name must be a non-empty string",
        ),
        (
            json!([{"kind": "x", "buses": [{"bus": "Body"}], "ecus": ["Bcm", 1]}]),
            "connections[0].ecus must be a list of ECU names",
        ),
    ];
    for (connections, message) in cases {
        let tmp = TempDir::new();
        let data = json!({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "connections": connections});
        let path = tmp.write("bad.sim.json", &data.to_string());
        let error = SimulationSetup::load(&path).unwrap_err().to_string();
        assert!(error.contains(message), "{data}: {error}");
    }
}

// The network of the ECU Manifests: "They must all name the same file and value,
// and at least one must name one" (docs/user/cli.md)

#[test]
fn a_manifest_that_names_no_network_leaves_it_to_the_others() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = door_star(&openeac);
    let a = write_manifest(tmp.path(), &["Body"], "Door", None, "a.ecu.json");
    let b = write_manifest(tmp.path(), &["Body"], "Bcm", Some((&door, Some("DOOR"))), "b.ecu.json");
    change_json(&b, json!({"application": "bcm"}));
    let setup = SimulationSetup::new(vec![SetupEcu::new(&a, false), SetupEcu::new(&b, false)]);
    assert_eq!(setup.check().unwrap().network.name, "DOOR");
}

#[test]
fn the_same_file_with_another_value_is_another_network() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let body = body_star(&openeac);
    let a = write_manifest(tmp.path(), &["Body"], "Door", Some((&body, Some("BODY"))), "a.ecu.json");
    let b = write_manifest(tmp.path(), &["Body"], "Bcm", Some((&body, None)), "b.ecu.json");
    change_json(&b, json!({"application": "bcm"}));
    let setup = SimulationSetup::new(vec![SetupEcu::new(&a, false), SetupEcu::new(&b, false)]);
    assert_eq!(
        setup.check().unwrap_err().to_string(),
        "the ECU Manifests name different networks (body.star, body.star BODY): give the Simulation's"
    );
}

// The text of a saved file (spec/simulation-file.md, Writing), as Python's
// `json.dump(data, f, indent=2)` writes it

#[test]
fn a_saved_file_with_two_ecus_and_a_network_is_python_json() {
    let tmp = TempDir::new();
    let setup = SimulationSetup::new(vec![
        SetupEcu::new(tmp.join("door.ecu.json"), false),
        SetupEcu::new(tmp.join("bcm/bcm.ecu.json"), true),
    ])
    .with_network(tmp.join("net/body.star"), Some("BODY"));
    let file = tmp.join("door.sim.json");
    setup.save(&file).unwrap();
    // As CPython 3 writes it: json.dump({...}, f, indent=2)
    let expected = r#"{
  "format": "netsim-simulation/1",
  "network": {
    "file": "net/body.star",
    "value": "BODY"
  },
  "ecus": [
    {
      "manifest": "door.ecu.json",
      "attach": false
    },
    {
      "manifest": "bcm/bcm.ecu.json",
      "attach": true
    }
  ],
  "rest_of_bus": true
}"#;
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text.trim_end_matches('\n'), expected, "{text}");
}
