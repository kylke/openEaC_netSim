// SPDX-License-Identifier: Apache-2.0
//! The codec gives what the Python netsim's codec, the reference, gave on
//! the vectors it wrote, from a fixed seed (tests/data/codec_vectors.json,
//! kept since the Python netsim was removed in step 7): each Signal's bits, encoding, decoding
//! (also of short data), physical values (a float bit for bit, an integer as
//! an integer), and raw values back, with the same error messages.

use netsim_core::codec::{decode, encode, physical, raw, signal_bits, Physical};
use netsim_core::network::{ByteOrder, Conversion, Frame, Number, Pdu, SendMode, Signal};
use serde_json::Value;

fn vectors() -> Value {
    let text = include_str!("data/codec_vectors.json");
    serde_json::from_str(text).expect("codec_vectors.json is JSON")
}

fn int(v: &Value) -> i128 {
    v.as_str().expect("an integer, as a string").parse().expect("an integer")
}

fn number(v: &Value) -> Number {
    match (v.get("int"), v.get("float")) {
        (Some(i), _) => Number::Int(int(i)),
        (_, Some(f)) => Number::Float(f.as_f64().expect("a float")),
        _ => panic!("not a number: {v}"),
    }
}

fn value(v: &Value) -> Physical<'_> {
    match v.get("name") {
        Some(name) => Physical::Named(name.as_str().unwrap()),
        None => Physical::Number(number(v)),
    }
}

fn conversion(v: &Value) -> Option<Conversion> {
    if v.is_null() {
        return None;
    }
    Some(match v["kind"].as_str().unwrap() {
        "linear" => Conversion::Linear {
            factor: number(&v["factor"]),
            offset: number(&v["offset"]),
            unit: v["unit"].as_str().unwrap().into(),
        },
        _ => Conversion::Values(
            v["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| (int(&pair[0]), pair[1].as_str().unwrap().to_string()))
                .collect(),
        ),
    })
}

fn signal(v: &Value) -> Signal {
    let order = if v["byte_order"] == "big" {
        ByteOrder::Big
    } else {
        ByteOrder::Little
    };
    Signal::new(
        v["name"].as_str().unwrap(),
        v["start_bit"].as_u64().unwrap() as u32,
        v["bits"].as_u64().unwrap() as u32,
        order,
        v["signed"].as_bool().unwrap(),
        int(&v["init"]),
        conversion(&v["conversion"]),
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn frame(v: &Value) -> Frame {
    Frame {
        name: v["name"].as_str().unwrap().into(),
        bus: "Bus".into(),
        id: 0x100,
        sender: "E".into(),
        length: v["length"].as_u64().unwrap() as u8,
        pdu: Pdu {
            name: v["name"].as_str().unwrap().into(),
            send: SendMode::Periodic,
            period_ms: Some(10),
            signals: v["signals"].as_array().unwrap().iter().map(signal).collect(),
        },
    }
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn the_vectors_cover_the_codec() {
    let v = vectors();
    let frames = v["frames"].as_array().unwrap();
    let signals: Vec<&Value> = frames.iter().flat_map(|f| f["signals"].as_array().unwrap()).collect();
    assert!(frames.len() >= 250);
    for order in ["little", "big"] {
        assert!(
            signals.iter().any(|s| s["byte_order"] == order && s["bits"] == 64),
            "64-bit {order}"
        );
    }
    assert!(signals.iter().any(|s| s["signed"] == true));
    assert!(signals.iter().any(|s| s["conversion"].is_null()));
    assert!(signals.iter().any(|s| s["conversion"]["kind"] == "values"));
    assert!(signals.iter().any(|s| s["conversion"]["factor"].get("int").is_some()));
    assert!(signals.iter().any(|s| s["conversion"]["factor"].get("float").is_some()));
    assert!(signals
        .iter()
        .any(|s| s["raw_checks"].as_array().unwrap().iter().any(|r| r.get("error").is_some())));
}

#[test]
fn signal_bits_as_python() {
    for f in vectors()["frames"].as_array().unwrap() {
        for s in f["signals"].as_array().unwrap() {
            let expected: Vec<i64> = s["signal_bits"].as_array().unwrap().iter().map(|b| b.as_i64().unwrap()).collect();
            assert_eq!(signal_bits(&signal(s)), expected, "{}", s["name"]);
        }
    }
}

#[test]
fn decode_and_physical_as_python() {
    for f in vectors()["frames"].as_array().unwrap() {
        let frame = frame(f);
        for sample in f["samples"].as_array().unwrap() {
            let data = hex(sample["data"].as_str().unwrap());
            let expected: Vec<(String, i128)> = sample["decoded"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (p[0].as_str().unwrap().to_string(), int(&p[1])))
                .collect();
            let got: Vec<(String, i128)> = decode(&frame, &data).into_iter().map(|(n, v)| (n.to_string(), v)).collect();
            assert_eq!(got, expected, "{} {}", frame.name, sample["data"]);
            for (signal, (p, (_, raw_value))) in frame
                .pdu
                .signals
                .iter()
                .zip(sample["physical"].as_array().unwrap().iter().zip(&got))
            {
                let want = value(&p[1]);
                let have = physical(signal, *raw_value);
                match (want, have) {
                    (Physical::Number(Number::Float(a)), Physical::Number(Number::Float(b))) => {
                        assert_eq!(a.to_bits(), b.to_bits(), "{}: {a} != {b}", signal.name)
                    }
                    (a, b) => assert_eq!(a, b, "{} raw {raw_value}", signal.name),
                }
            }
        }
    }
}

#[test]
fn encode_as_python() {
    for f in vectors()["frames"].as_array().unwrap() {
        let frame = frame(f);
        for e in f["encodes"].as_array().unwrap() {
            let values: Vec<(String, i128)> = e["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (p[0].as_str().unwrap().to_string(), int(&p[1])))
                .collect();
            let values: Vec<(&str, i128)> = values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
            assert_eq!(
                encode(&frame, &values),
                hex(e["data"].as_str().unwrap()),
                "{} {:?}",
                frame.name,
                values
            );
        }
    }
}

#[test]
fn raw_as_python() {
    for f in vectors()["frames"].as_array().unwrap() {
        for s in f["signals"].as_array().unwrap() {
            let signal = signal(s);
            for check in s["raw_checks"].as_array().unwrap() {
                let input = value(&check["value"]);
                match check.get("raw") {
                    Some(r) => assert_eq!(raw(&signal, input), Ok(int(r)), "{} {input}", signal.name),
                    None => assert_eq!(
                        raw(&signal, input).unwrap_err().to_string(),
                        check["error"].as_str().unwrap(),
                        "{}",
                        signal.name
                    ),
                }
            }
        }
    }
}

/// A physical value that gives no finite raw value through a linear
/// Conversion is refused, not saturated to the largest raw value.
#[test]
fn a_physical_value_with_no_finite_raw_value_is_refused() {
    let speed = Conversion::Linear {
        factor: Number::Float(0.01),
        offset: Number::Int(0),
        unit: "km/h".into(),
    };
    let s = Signal::new("VehicleSpeed", 8, 16, ByteOrder::Little, false, 0, Some(speed)).unwrap();
    for x in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        let error = raw(&s, Physical::Number(Number::Float(x))).expect_err("no raw value");
        assert!(
            error.to_string().starts_with("VehicleSpeed: ") && error.to_string().ends_with(" gives no raw value"),
            "{error}"
        );
    }
}
