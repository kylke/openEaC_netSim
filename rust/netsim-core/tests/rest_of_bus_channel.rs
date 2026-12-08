// SPDX-License-Identifier: Apache-2.0
//! The Rest of Bus played straight into a Bus Channel (`RestOfBus::new` with a
//! `BusChannel` as a bus's sink, docs/design/library-api.md): its Frames go
//! out as frame records with standard ids, as the network's Frames are
//! (language 1 has no extended id).

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{body_star, needs_openeac, EcuSide, TempDir};
use netsim_core::channel::{cobs_decode, parse_record, BusChannel, ConnectOptions, Record};
use netsim_core::network;
use netsim_core::rest_of_bus::{FrameSink, RestOfBus};

#[test]
fn the_rest_of_bus_sends_standard_frames_on_a_bus_channel() {
    let Some(openeac) = needs_openeac() else { return };
    let body = Arc::new(network::load(&body_star(&openeac), None).unwrap());
    let dir = TempDir::new();
    let side = EcuSide::new(dir.join("can0.sock"));
    let channel = Arc::new(BusChannel::connect(&side.path, ConnectOptions::default()).unwrap());
    let rest = RestOfBus::new(body, ["Door"], [("Body", channel.clone() as Arc<dyn FrameSink>)])
        .start()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while side.frames().len() < 2 {
        assert!(Instant::now() < deadline, "{:?}", side.received());
        std::thread::sleep(Duration::from_millis(5));
    }
    rest.stop();
    channel.close();
    let mut frames = Vec::new();
    for run in side.received().split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let mut record = Vec::new();
        cobs_decode(run, &mut record).unwrap();
        if let Some(Record::Frame(f)) = parse_record(&record, Instant::now()) {
            frames.push(f);
        }
    }
    assert!(frames.len() >= 2, "{frames:?}");
    for f in &frames {
        assert_eq!(
            (f.can_id, f.extended, f.data().len()),
            (0x200, false, 4),
            "the Bcm's BcmCommand: {f:?}"
        );
    }
}
