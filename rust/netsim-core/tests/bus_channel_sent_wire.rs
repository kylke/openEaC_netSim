// SPDX-License-Identifier: Apache-2.0
//! What the bus side writes is the spec's own bytes: the vector "BcmCommand sent
//! to the ECU" of spec/bus-channel.md section 9, with `time_us` 0 as section 4
//! says of a frame sent to the ECU, whether by `send` or `send_batch`.

mod common;

use std::time::{Duration, Instant};

use common::{EcuSide, TempDir};
use netsim_core::channel::{BusChannel, ConnectOptions, MAX_LENGTH};

/// The vector's bytes on the wire (COBS, then the 0x00 delimiter).
const BCM_COMMAND_WIRE: [u8; 17] = [
    0x02, 0x01, 0x02, 0x02, 0x01, 0x01, 0x02, 0x04, 0x01, 0x01, 0x01, 0x04, 0x02, 0x34, 0x12, 0x01, 0x00,
];

fn received(side: &EcuSide, length: usize) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while side.received().len() < length {
        assert!(Instant::now() < deadline, "{:02x?}", side.received());
        std::thread::sleep(Duration::from_millis(5));
    }
    side.received()
}

#[test]
fn send_writes_the_vectors_bytes() {
    let dir = TempDir::new();
    let side = EcuSide::new(dir.join("can0.sock"));
    let channel = BusChannel::connect(&side.path, ConnectOptions::default()).unwrap();
    channel.send(0x200, &[0x02, 0x34, 0x12, 0x00], false).unwrap();
    assert_eq!(received(&side, BCM_COMMAND_WIRE.len()), BCM_COMMAND_WIRE);
    channel.close();
}

#[test]
fn send_batch_writes_the_vectors_bytes_for_each_frame() {
    let dir = TempDir::new();
    let side = EcuSide::new(dir.join("can0.sock"));
    let channel = BusChannel::connect(&side.path, ConnectOptions::default()).unwrap();
    let mut data = [0u8; MAX_LENGTH];
    data[..4].copy_from_slice(&[0x02, 0x34, 0x12, 0x00]);
    channel.send_batch(&[(0x200, data, 4, false), (0x200, data, 4, false)]).unwrap();
    assert_eq!(
        received(&side, 2 * BCM_COMMAND_WIRE.len()),
        [BCM_COMMAND_WIRE, BCM_COMMAND_WIRE].concat()
    );
    channel.close();
}
