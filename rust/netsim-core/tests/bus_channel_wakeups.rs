// SPDX-License-Identifier: Apache-2.0
//! What wakes a waiting caller of a Bus Channel (docs/design/bus-channel-client.md):
//! `start()` returns when the hello comes; `receive()` returns a frame when it
//! comes, and `None` when the channel closes, without waiting out its timeout.

mod common;

use std::time::{Duration, Instant};

use common::{frame_bytes, hello, EcuSide, TempDir};
use netsim_core::channel::{BusChannel, ConnectOptions, Start};

/// Far longer than anything here takes: reaching it means nothing woke the caller.
const LONG: Duration = Duration::from_secs(20);

/// Connects, then has the ECU side send `bytes`, or close, 100 ms later.
fn later(dir: &TempDir, bytes: Option<Vec<u8>>) -> (BusChannel, std::thread::JoinHandle<EcuSide>) {
    let side = EcuSide::new(dir.join("can0.sock"));
    let channel = BusChannel::connect(&side.path, ConnectOptions::default()).unwrap();
    assert!(side.connected(Duration::from_secs(5)));
    let acting = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        match bytes {
            Some(bytes) => side.send(&bytes),
            None => side.close(),
        }
        side
    });
    (channel, acting)
}

#[test]
fn start_returns_when_the_hello_comes() {
    let dir = TempDir::new();
    let (channel, side) = later(&dir, Some(hello(2, 0)));
    let begin = Instant::now();
    assert_eq!(channel.start(LONG).unwrap(), Start::Hello);
    assert!(begin.elapsed() < LONG / 2, "{:?}", begin.elapsed());
    drop(side.join().unwrap());
    channel.close();
}

#[test]
fn receive_returns_the_frame_when_it_comes() {
    let dir = TempDir::new();
    let side = EcuSide::new(dir.join("can0.sock"));
    let channel = BusChannel::connect(&side.path, ConnectOptions::default()).unwrap();
    side.send(&hello(2, 0));
    assert_eq!(channel.start(LONG).unwrap(), Start::Hello);
    // The frame alone, once receive() waits: nothing else wakes it.
    let side = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        side.send(&frame_bytes(0x120, &[1], 7));
        side
    });
    let begin = Instant::now();
    let frame = channel.receive(LONG).expect("the frame");
    assert!(begin.elapsed() < LONG / 2, "{:?}", begin.elapsed());
    assert_eq!((frame.can_id, frame.time_us), (0x120, 7));
    drop(side.join().unwrap());
    channel.close();
}

#[test]
fn receive_returns_none_when_the_channel_closes() {
    let dir = TempDir::new();
    let (channel, side) = later(&dir, None);
    let begin = Instant::now();
    assert!(channel.receive(LONG).is_none());
    assert!(begin.elapsed() < LONG / 2, "{:?}", begin.elapsed());
    drop(side.join().unwrap());
}
