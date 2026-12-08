// SPDX-License-Identifier: Apache-2.0
//! An Ecu's channels keep the frames it sends for `receive()` unless the
//! builder says `.queue_received(false)` (docs/design/library-api.md): the
//! default openEaC's Black-box Tests read the Door with.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{frame_bytes, hello, EcuSide, TempDir};
use netsim_core::ecu::{Builder, Ecu};

const SECOND: Duration = Duration::from_secs(1);

/// Spawns `sleep` as the ECU's command, serves its socket with an ECU side
/// that says hello and sends one frame, and connects.
fn connected(dir: &TempDir, builder: impl FnOnce(Builder) -> Builder) -> (Ecu, EcuSide) {
    let socket = dir.join("can0.sock");
    let ecu = builder(Ecu::new(["sleep", "10"], [("Body", &socket)])).spawn().unwrap();
    let side = EcuSide::new(socket);
    let sender = std::thread::spawn(move || {
        side.send(&[hello(2, 0), frame_bytes(0x120, &[1, 2], 7)].concat());
        side
    });
    ecu.connect().unwrap();
    (ecu, sender.join().unwrap())
}

#[test]
fn by_default_the_frames_an_ecu_sends_are_kept_for_receive() {
    let dir = TempDir::new();
    let (ecu, _side) = connected(&dir, |b| b);
    let frame = ecu.channel("Body").unwrap().receive(SECOND).expect("the ECU's frame");
    assert_eq!((frame.can_id, frame.data(), frame.time_us), (0x120, &[1u8, 2][..], 7));
    ecu.stop();
}

#[test]
fn without_the_queue_only_the_listener_sees_them() {
    let dir = TempDir::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    let (ecu, _side) = connected(&dir, |b| {
        b.queue_received(false)
            .on_received(move |bus, f| s.lock().unwrap().push((bus.to_string(), f.can_id)))
    });
    assert!(ecu.channel("Body").unwrap().receive(Duration::from_millis(300)).is_none());
    assert_eq!(*seen.lock().unwrap(), [("Body".to_string(), 0x120)]);
    ecu.stop();
}
