// SPDX-License-Identifier: Apache-2.0
//! netsim follows the step protocol: the test vectors of spec/step-protocol.md
//! (the copy of openEaC's), read from the document itself.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use netsim_core::channel::{cobs_decode, cobs_encode, Frame};
use netsim_core::step::{parse_step_record, push_run, push_step_frame, push_step_hello_request, StepRecord};

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn int(s: &str) -> u64 {
    match s.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16).unwrap(),
        None => s.parse().unwrap(),
    }
}

/// The rows with `n` cells of section 8 whose last cell is hex, without backticks.
fn rows(n: usize) -> Vec<Vec<String>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/step-protocol.md");
    let text = std::fs::read_to_string(path).unwrap();
    let section = text.split("\n## 8. Test vectors\n").nth(1).unwrap().to_string();
    let row = |line: &str| -> Option<Vec<String>> {
        let line = line.strip_prefix("| ")?.strip_suffix(" |")?;
        let cells: Vec<String> = line.split(" | ").map(|c| c.trim_matches('`').to_string()).collect();
        (cells.len() == n && cells[n - 1].ends_with(" 00")).then_some(cells)
    };
    section.lines().filter_map(row).collect()
}

#[test]
fn valid_vectors() {
    let vectors = rows(4);
    assert!(vectors.len() >= 9, "{}", vectors.len());
    for row in vectors {
        let (name, record, wire) = (&row[0], hex(&row[2]), hex(&row[3]));
        let mut encoded = Vec::new();
        cobs_encode(&record, &mut encoded);
        assert_eq!(encoded, wire, "{name}: COBS");
        let fields: HashMap<&str, &str> = row[1].split_whitespace().map(|kv| kv.split_once('=').unwrap()).collect();
        let field = |name: &str| int(fields[name]);
        let parsed = parse_step_record(&record, Instant::now());
        let mut built = Vec::new();
        match fields["type"] {
            "hello" => {
                let hello = StepRecord::Hello {
                    version: field("version") as u8,
                    controllers: field("controllers") as u32,
                    time_ns: field("time_ns"),
                    token: field("token") as u32,
                };
                assert_eq!(parsed, Some(hello), "{name}");
            }
            "done" => assert_eq!(parsed, Some(StepRecord::Done { time_ns: field("time_ns") }), "{name}"),
            "frame" => {
                let (id, data, extended, us) = (
                    field("can_id") as u32,
                    hex(fields["data"]),
                    field("extended") == 1,
                    field("time_us") as u32,
                );
                let controller = field("controller") as u8;
                let frame = Frame::new(id, &data, us, extended, Instant::now()).unwrap();
                assert_eq!(parsed, Some(StepRecord::Frame { controller, frame }), "{name}");
                if us == 0 {
                    push_step_frame(controller, id, &data, extended, &mut built);
                }
            }
            // netsim only sends the others
            "run" => push_run(field("until_ns"), &mut built),
            "hello_request" => push_step_hello_request(field("token") as u32, &mut built),
            other => panic!("{other}"),
        }
        if matches!(fields["type"], "run" | "hello_request") {
            assert_eq!(parsed, None, "{name}: only the clock side sends it");
            assert!(!built.is_empty());
        }
        assert!(built.is_empty() || built == wire, "{name}: built");
    }
}

#[test]
fn dropped_vectors() {
    let vectors = rows(3);
    assert!(vectors.len() >= 9, "{}", vectors.len());
    for row in vectors {
        let wire = hex(&row[2]);
        let mut record = Vec::new();
        if cobs_decode(&wire[..wire.len() - 1], &mut record).is_ok() {
            assert_eq!(parse_step_record(&record, Instant::now()), None, "{}", row[0]);
        }
    }
    for size in [0, 14, 17, 19] {
        assert_eq!(parse_step_record(&vec![0; size], Instant::now()), None, "a hello of {size} bytes");
    }
    for size in [8, 10] {
        assert_eq!(parse_step_record(&vec![4; size], Instant::now()), None, "a done of {size} bytes");
    }
}
