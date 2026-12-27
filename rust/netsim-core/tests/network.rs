// SPDX-License-Identifier: Apache-2.0
//! Networks read with the Config Generator's Starlark engine, from their
//! file's path; signal_bits against network.star's own; the starlark crate at
//! openEaC's version; the Network Language; looking up Frames.

mod common;

use common::{body_star, door_star, needs_openeac, network_star, TempDir};
use netsim_core::codec::{bits_of, physical, raw, signal_bits, Physical};
use netsim_core::network::{self, ByteOrder, Conversion, NetworkError, Number, SendMode};
use netsim_core::value::Value;

#[test]
fn body_is_plain_data() {
    let Some(openeac) = needs_openeac() else { return };
    let body = network::load(&body_star(&openeac), None).unwrap();
    assert_eq!(body.buses().iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Body"]);
    assert_eq!(body.ecus().iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Door", "Bcm"]);
    assert_eq!(
        body.sent_by("Door").map(|f| f.name.as_str()).collect::<Vec<_>>(),
        ["DoorStatus", "DoorWindow"]
    );
    assert_eq!(body.frame_of("LockRequest").unwrap().id, 0x200);
    let temp = body.signal("DoorTemp").unwrap();
    assert_eq!(
        (temp.start_bit, temp.bits, temp.byte_order, temp.signed, temp.init),
        (24, 8, ByteOrder::Little, true, -40)
    );
    assert_eq!(temp.receivers.iter().map(|r| r.ecu.as_str()).collect::<Vec<_>>(), ["Bcm"]);
    assert_eq!(
        temp.conversion,
        Some(Conversion::Linear {
            factor: Number::Int(1),
            offset: Number::Int(0),
            unit: "degC".into()
        })
    );
    assert_eq!(body.frame("BcmCommand").unwrap().pdu.send, SendMode::Mixed);
}

#[test]
fn the_door_supplier_extends_the_body_network() {
    let Some(openeac) = needs_openeac() else { return };
    let body = network::load(&body_star(&openeac), None).unwrap();
    let door = network::load(&door_star(&openeac), None).unwrap();
    assert_eq!(door.contributors, ["oem", "door-supplier"]);
    let lock = door
        .signal("LockRequest")
        .unwrap()
        .receivers
        .iter()
        .find(|r| r.ecu == "Door")
        .unwrap();
    assert_eq!(lock.timeout_ms, Some(200));
    // The value keeps who filled it.
    let frames = door.value().get("frames").unwrap().as_list().unwrap();
    let request = frames
        .iter()
        .find(|f| f.get("name").and_then(Value::as_str) == Some("BcmCommand"))
        .unwrap();
    let signal = request
        .get("pdu")
        .unwrap()
        .get("signals")
        .unwrap()
        .as_list()
        .unwrap()
        .iter()
        .find(|s| s.get("name").and_then(Value::as_str) == Some("LockRequest"))
        .unwrap();
    let filled = signal.get("receivers").unwrap().get("Door").unwrap().get("filled").unwrap();
    assert_eq!(
        filled,
        &Value::Dict(vec![(Value::Str("timeout_ms".into()), Value::Str("door-supplier".into()))])
    );
    let before = body
        .signal("LockRequest")
        .unwrap()
        .receivers
        .iter()
        .find(|r| r.ecu == "Door")
        .unwrap();
    assert_eq!(before.timeout_ms, None);
}

#[test]
fn a_broken_network_fails_at_its_line() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let broken = tmp.write(
        "broken.star",
        &format!(
            "load(\"{}\", \"bus\", \"frame\", \"network\", \"signal\")\n\
             NET = network(language = 1, contributor = \"oem\", buses = [bus(name = \"Body\")], ecus = [\"Door\"], frames = [\n    \
             frame(name = \"Status\", bus = \"Body\", id = 0x120, sender = \"Door\", period_ms = 10, signals = [\n        \
             signal(name = \"A\", start_bit = 0, bits = 4),\n        \
             signal(name = \"B\", start_bit = 2, bits = 4),\n    \
             ]),\n\
             ])\n",
            network_star(&openeac).display()
        ),
    );
    let error = network::load(&broken, Some("NET")).unwrap_err();
    let NetworkError::Starlark { message, .. } = &error else {
        panic!("{error:?}")
    };
    assert!(message.contains(&format!("{}:3, in <module>", broken.display())), "{message}");
    assert!(message.contains("signal `B`: overlaps signal `A` in frame `Status`"), "{message}");
    assert!(error.to_string().contains("the network does not load"));
}

/// A load cycle is an error at the load() that closes it, not a stack
/// overflow that aborts netsim (two files, and a file loading itself).
#[test]
fn a_load_cycle_is_an_error() {
    let tmp = TempDir::new();
    let a = tmp.write("a.star", "load(\"b.star\", \"Y\")\nX = 1\n");
    tmp.write("b.star", "load(\"a.star\", \"X\")\nY = 2\n");
    let error = network::load(&a, None).unwrap_err();
    let NetworkError::Starlark { message, .. } = &error else {
        panic!("{error:?}")
    };
    assert!(message.contains(&format!("load cycle through {}", a.display())), "{message}");
    assert!(message.contains(&format!("{}:1", tmp.join("b.star").display())), "{message}");
    let me = tmp.write("me.star", "load(\"me.star\", \"X\")\nX = 1\n");
    let error = network::load(&me, None).unwrap_err().to_string();
    assert!(error.contains(&format!("load cycle through {}", me.display())), "{error}");
}

#[test]
fn the_value_is_found_when_the_file_defines_one() {
    let Some(openeac) = needs_openeac() else { return };
    assert_eq!(network::load(&body_star(&openeac), None).unwrap().name, "BODY");
    let door = network::load(&door_star(&openeac), None).unwrap(); // BODY, loaded, is not one of its values
    assert_eq!(door.name, "DOOR");
    assert_eq!(door.contributors, ["oem", "door-supplier"]);
}

#[test]
fn a_file_with_two_networks_needs_a_value() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let two = tmp.write(
        "two.star",
        &format!("load(\"{}\", \"BODY\")\nA = BODY\nB = BODY\nC = 1\n", body_star(&openeac).display()),
    );
    assert!(network::load(&two, None)
        .unwrap_err()
        .to_string()
        .contains("several network values: A, B"));
    assert_eq!(network::load(&two, Some("B")).unwrap().name, "B");
    assert!(network::load(&two, Some("D")).unwrap_err().to_string().contains("no value `D`"));
    assert!(network::load(&two, Some("C"))
        .unwrap_err()
        .to_string()
        .contains("`C` is not a network"));
}

#[test]
fn a_file_without_a_network() {
    let tmp = TempDir::new();
    let empty = tmp.write("empty.star", "A = 1\n");
    assert!(network::load(&empty, None).unwrap_err().to_string().contains("no network value"));
}

#[test]
fn an_unknown_language_is_refused() {
    let tmp = TempDir::new();
    let later = tmp.write(
        "later.star",
        "NET = {\"language\": 2, \"contributors\": [\"oem\"], \"buses\": [], \"ecus\": [], \"frames\": []}\n",
    );
    assert_eq!(
        network::load(&later, None).unwrap_err().to_string(),
        "network language 2 is not supported (known: [1])"
    );
}

#[test]
fn a_missing_file_says_why() {
    let tmp = TempDir::new();
    let missing = tmp.join("none.star");
    assert_eq!(
        network::load(&missing, None).unwrap_err().to_string(),
        format!("{}: No such file or directory", missing.display())
    );
}

// The codec, on openEaC's networks

#[test]
fn the_codec_on_the_body_network() {
    let Some(openeac) = needs_openeac() else { return };
    let body = network::load(&body_star(&openeac), None).unwrap();
    let door_open = body.signal("DoorOpen").unwrap();
    assert_eq!(physical(door_open, 1).to_string(), "'open'");
    assert_eq!(raw(door_open, Physical::Named("closed")).unwrap(), 0);
    assert_eq!(physical(body.signal("DoorAngle").unwrap(), 7).to_string(), "7");
}

/// signal_bits copies network.star's (adr/0001): the same bits for every
/// Signal of openEaC's networks.
#[test]
fn signal_bits_is_network_stars() {
    let Some(openeac) = needs_openeac() else { return };
    for (path, name) in [(body_star(&openeac), "BODY"), (door_star(&openeac), "DOOR")] {
        let tmp = TempDir::new();
        let probe = tmp.write(
            "probe.star",
            &format!(
                "load(\"{}\", \"signal_bits\")\nload(\"{}\", \"{name}\")\nBITS = {{s[\"name\"]: signal_bits(s) for f in {name}[\"frames\"] for s in f[\"pdu\"][\"signals\"]}}\n",
                network_star(&openeac).display(),
                path.display()
            ),
        );
        let expected = network::evaluate(&probe).unwrap().get("BITS").unwrap();
        let expected = expected.as_dict().unwrap();
        let network = network::load(&path, Some(name)).unwrap();
        assert!(!expected.is_empty());
        let signals: Vec<_> = network.frames().iter().flat_map(|f| &f.pdu.signals).collect();
        assert_eq!(expected.len(), signals.len());
        for (signal_name, bits) in expected {
            let signal = network.signal(signal_name.as_str().unwrap()).unwrap();
            let bits: Vec<i64> = bits.as_list().unwrap().iter().map(|b| b.as_int().unwrap() as i64).collect();
            assert_eq!(signal_bits(signal), bits, "{signal_name}");
        }
    }
}

/// The same, on Signals built by network.star's signal() at every start bit of
/// 8 bytes, with lengths that cross byte boundaries.
#[test]
fn signal_bits_is_network_stars_for_both_byte_orders() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let probe = tmp.write(
        "grid.star",
        &format!(
            "load(\"{}\", \"signal\", \"signal_bits\")\nGRID = []\ndef _grid():\n    for order in ['little', 'big']:\n        for start in range(64):\n            for bits in [1, 3, 8, 12, 17]:\n                s = signal(name = 'S', start_bit = start, bits = bits, byte_order = order)\n                GRID.append((s, signal_bits(s)))\n_grid()\n",
            network_star(&openeac).display()
        ),
    );
    let grid = network::evaluate(&probe).unwrap().get("GRID").unwrap();
    let grid = grid.as_list().unwrap();
    assert_eq!(grid.len(), 2 * 64 * 5);
    for pair in grid {
        let [s, expected] = pair.as_list().unwrap() else { panic!() };
        let order = if s.get("byte_order").unwrap().as_str() == Some("big") {
            ByteOrder::Big
        } else {
            ByteOrder::Little
        };
        let (start, bits) = (
            s.get("start_bit").unwrap().as_int().unwrap() as u32,
            s.get("bits").unwrap().as_int().unwrap() as u32,
        );
        let expected: Vec<i64> = expected.as_list().unwrap().iter().map(|b| b.as_int().unwrap() as i64).collect();
        assert_eq!(bits_of(order, start, bits), expected, "{order:?} {start} {bits}");
    }
}

/// The starlark crate is at the version of openEaC's Config Generator
/// (generator/Cargo.lock): networks are evaluated by the same engine (adr/0001).
#[test]
fn starlark_is_at_openeacs_version() {
    let Some(openeac) = needs_openeac() else { return };
    let version = |lock: &std::path::Path| -> String {
        let text = std::fs::read_to_string(lock).unwrap_or_else(|e| panic!("{}: {e}", lock.display()));
        let at = text
            .find("name = \"starlark\"\nversion = \"")
            .unwrap_or_else(|| panic!("no starlark in {}", lock.display()));
        let rest = &text[at + "name = \"starlark\"\nversion = \"".len()..];
        rest[..rest.find('"').unwrap()].to_string()
    };
    let ours = version(&common::root().join("rust/Cargo.lock"));
    let theirs = version(&openeac.join("generator/Cargo.lock"));
    assert_eq!(ours, theirs, "starlark: pin openEaC's version in rust/netsim-core/Cargo.toml");
}

// The Network Language: netsim knows 1 and refuses any other (docs/design/networks.md)

fn with_language(tmp: &TempDir, language: &str) -> Result<network::Network, network::NetworkError> {
    let file = tmp.write(
        &format!("net{}.star", language.replace('.', "_")),
        &format!("NET = {{\"language\": {language}, \"contributors\": [\"oem\"], \"buses\": [], \"ecus\": [], \"frames\": []}}\n"),
    );
    network::load(&file, None)
}

#[test]
fn a_float_language_other_than_1_is_refused() {
    let tmp = TempDir::new();
    for language in ["2.0", "1.5", "0.0"] {
        assert_eq!(
            with_language(&tmp, language).unwrap_err().to_string(),
            format!("network language {language} is not supported (known: [1])")
        );
    }
}

#[test]
fn language_1_given_as_a_float_is_language_1() {
    let tmp = TempDir::new();
    let net = with_language(&tmp, "1.0").unwrap();
    assert_eq!(net.contributors, ["oem"]);
}

// Looking up Frames by CAN id, and the names a network file assigns

#[test]
fn a_frame_is_found_by_its_bus_and_id() {
    let Some(openeac) = needs_openeac() else { return };
    let body = network::load(&body_star(&openeac), None).unwrap();
    assert_eq!(body.frame_by_id("Body", 0x120).unwrap().name, "DoorStatus");
    assert_eq!(body.frame_by_id("Body", 0x200).unwrap().name, "BcmCommand");
    let index = body.frame_index_by_id("Body", 0x121).unwrap();
    assert_eq!(body.frames()[index].name, "DoorWindow");
}

#[test]
fn an_unknown_id_or_bus_finds_no_frame() {
    let Some(openeac) = needs_openeac() else { return };
    let body = network::load(&body_star(&openeac), None).unwrap();
    assert!(body.frame_by_id("Body", 0x7FF).is_none());
    assert!(body.frame_by_id("Chassis", 0x120).is_none());
    assert!(body.frame_index_by_id("Chassis", 0x120).is_none());
}

#[test]
fn a_network_file_lists_the_names_it_assigns() {
    let Some(openeac) = needs_openeac() else { return };
    assert!(network::evaluate(&body_star(&openeac))
        .unwrap()
        .top_level_names()
        .contains(&"BODY".to_string()));
    let door = network::evaluate(&door_star(&openeac)).unwrap().top_level_names();
    assert!(door.contains(&"DOOR".to_string()));
    assert!(!door.contains(&"BODY".to_string()), "a loaded name is not assigned: {door:?}");
}
