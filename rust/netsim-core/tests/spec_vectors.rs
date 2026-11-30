// SPDX-License-Identifier: Apache-2.0
//! netsim follows the Bus Channel protocol: the test vectors of
//! spec/bus-channel.md (the copy of openEaC's), read from the document itself
//! so that they cannot drift apart (ported from tests/test_bus_channel.py).

use std::path::PathBuf;
use std::time::Instant;

use netsim_core::channel::{cobs_decode, cobs_encode, frame_record, hello_request_record, parse_record, Frame, MalformedCobs, Record};

fn spec() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/bus-channel.md");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The cells of a table row, `| a | b |` -> ["a", "b"].
fn cells(line: &str) -> Option<Vec<&str>> {
    let inner = line.strip_prefix("| ")?.strip_suffix(" |")?;
    Some(inner.split(" | ").collect())
}

fn ticked(cell: &str) -> Option<&str> {
    cell.strip_prefix('`')?.strip_suffix('`').filter(|c| !c.contains('`'))
}

/// Rows of 4 columns whose first cell has no backtick and whose others are in
/// backticks: name, fields, record, wire.
fn valid() -> Vec<(String, String, Vec<u8>, Vec<u8>)> {
    spec()
        .lines()
        .filter_map(|line| {
            let c = cells(line)?;
            if c.len() != 4 || c[0].contains('`') || c[0].contains('|') {
                return None;
            }
            Some((c[0].to_string(), ticked(c[1])?.to_string(), hex(ticked(c[2])?), hex(ticked(c[3])?)))
        })
        .collect()
}

/// Rows of 3 columns whose last cell is hex in backticks: name, wire.
fn dropped() -> Vec<(String, Vec<u8>)> {
    spec()
        .lines()
        .filter_map(|line| {
            let c = cells(line)?;
            if c.len() != 3 || c[0].contains('`') {
                return None;
            }
            let wire = ticked(c[2])
                .filter(|w| !w.is_empty() && w.chars().all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase() || ch == ' '))?;
            Some((c[0].to_string(), hex(wire)))
        })
        .collect()
}

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn int(s: &str) -> u32 {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).unwrap(),
        None => s.parse().unwrap(),
    }
}

enum Expected {
    Hello(u8, u8),
    HelloRequest,
    Frame(Frame),
}

fn expected(fields: &str) -> Expected {
    let f: std::collections::HashMap<&str, &str> = fields.split_whitespace().map(|kv| kv.split_once('=').unwrap()).collect();
    match f["type"] {
        "hello" => Expected::Hello(f["version"].parse().unwrap(), f["controller"].parse().unwrap()),
        "hello_request" => Expected::HelloRequest,
        _ => Expected::Frame(
            Frame::new(
                int(f["can_id"]),
                &hex(f["data"]),
                int(f["time_us"]),
                f["extended"] == "1",
                Instant::now(),
            )
            .unwrap(),
        ),
    }
}

#[test]
fn the_spec_has_vectors() {
    assert!(valid().len() >= 5);
    assert!(dropped().len() >= 6);
}

#[test]
fn valid_vectors() {
    for (name, fields, record, wire) in valid() {
        let mut encoded = Vec::new();
        cobs_encode(&record, &mut encoded);
        assert_eq!(encoded, wire, "{name}: COBS");
        let mut decoded = Vec::new();
        cobs_decode(&wire[..wire.len() - 1], &mut decoded).unwrap();
        assert_eq!(decoded, record, "{name}: decoded");
        match expected(&fields) {
            Expected::HelloRequest => assert_eq!(hello_request_record()[..], record[..], "{name}"), // bus side -> ECU side: netsim only sends it
            Expected::Hello(version, controller) => assert_eq!(
                parse_record(&record, Instant::now()),
                Some(Record::Hello { version, controller }),
                "{name}"
            ),
            Expected::Frame(frame) => {
                assert_eq!(parse_record(&record, Instant::now()), Some(Record::Frame(frame)), "{name}");
                let mut built = Vec::new();
                frame_record(frame.can_id, frame.data(), frame.extended, frame.time_us, &mut built);
                assert_eq!(built, record, "{name}: frame_record");
            }
        }
    }
}

#[test]
fn dropped_vectors() {
    for (name, wire) in dropped() {
        assert!(wire.ends_with(&[0]) && !wire[..wire.len() - 1].contains(&0), "{name}: one run");
        let mut record = Vec::new();
        if cobs_decode(&wire[..wire.len() - 1], &mut record).is_err() {
            continue;
        }
        assert_eq!(parse_record(&record, Instant::now()), None, "{name}");
    }
}

#[test]
fn a_group_longer_than_the_record_is_malformed() {
    // A record that lost its last byte must not decode one byte short.
    assert_eq!(cobs_decode(&hex("05 01 34 12"), &mut Vec::new()), Err(MalformedCobs));
}
