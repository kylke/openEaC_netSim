// SPDX-License-Identifier: Apache-2.0
//! Step 2's benchmarks (PERF_REWRITE_PLAN.md): decoding and encoding an
//! 8-byte Frame of eight 8-bit Signals (byte orders alternating, the first
//! signed, linear), as the load scenarios' networks have; and reading one
//! frame record off the wire. The Python netsim takes 29.6 us to decode such a
//! Frame, 19.5 us to encode it, and 5.8 us for COBS and the record.

use std::hint::black_box;
use std::time::Instant;

use criterion::{criterion_group, criterion_main, Criterion};
use netsim_core::channel::{cobs_decode, cobs_encode, frame_record, parse_record};
use netsim_core::codec::{decode, decode_each, encode, physical};
use netsim_core::network::{ByteOrder, Conversion, Frame, Number, Pdu, SendMode, Signal};

fn eight_signals() -> Frame {
    let signals = (0..8)
        .map(|s| {
            let order = if s % 2 == 1 { ByteOrder::Big } else { ByteOrder::Little };
            let linear = Conversion::Linear {
                factor: Number::Float(0.5),
                offset: Number::Int(0),
                unit: "u".into(),
            };
            Signal::new(format!("S_{s}"), s * 8, 8, order, s == 0, 0, Some(linear)).unwrap()
        })
        .collect();
    Frame {
        name: "F".into(),
        bus: "Bus".into(),
        id: 0x100,
        sender: "E0".into(),
        length: 8,
        pdu: Pdu {
            name: "F".into(),
            send: SendMode::Periodic,
            period_ms: Some(10),
            signals,
        },
    }
}

fn benches(c: &mut Criterion) {
    let frame = eight_signals();
    let data = [1u8, 2, 3, 4, 5, 6, 7, 8];
    c.bench_function("decode 8 Signals", |b| b.iter(|| decode(black_box(&frame), black_box(&data))));
    c.bench_function("decode 8 Signals, no allocation", |b| {
        b.iter(|| {
            let mut sum = 0i128;
            decode_each(black_box(&frame), black_box(&data), |_, raw| sum += raw);
            sum
        })
    });
    c.bench_function("decode and physical, 8 Signals", |b| {
        b.iter(|| {
            let mut n = 0usize;
            decode_each(black_box(&frame), black_box(&data), |s, raw| {
                black_box(physical(s, raw));
                n += 1;
            });
            n
        })
    });
    let values: Vec<(&str, i128)> = frame
        .pdu
        .signals
        .iter()
        .enumerate()
        .map(|(i, s)| (s.name.as_str(), i as i128))
        .collect();
    c.bench_function("encode 8 Signals", |b| b.iter(|| encode(black_box(&frame), black_box(&values))));

    let mut record = Vec::new();
    frame_record(0x120, &data, false, 100_000, &mut record);
    let mut wire = Vec::new();
    cobs_encode(&record, &mut wire);
    let run = &wire[..wire.len() - 1];
    let now = Instant::now();
    let mut buffer = Vec::with_capacity(32);
    c.bench_function("COBS decode + parse a frame record", |b| {
        b.iter(|| {
            buffer.clear();
            cobs_decode(black_box(run), &mut buffer).unwrap();
            parse_record(&buffer, now)
        })
    });
    let mut out = Vec::with_capacity(64);
    c.bench_function("frame record + COBS encode", |b| {
        b.iter(|| {
            out.clear();
            record.clear();
            frame_record(0x120, black_box(&data), false, 0, &mut record);
            cobs_encode(&record, &mut out);
        })
    });
}

criterion_group!(codec, benches);
criterion_main!(codec);
