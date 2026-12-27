// SPDX-License-Identifier: Apache-2.0
//! The Door's Bus Channel itself (spec/bus-channel.md), in host time.

mod common;

use std::time::Duration;

use common::{bus_channel_door, CONSOLE, HANG};
use netsim_core::channel::Hello;

/// spec/bus-channel.md, vector "last group one byte short": the Door must
/// drop it, not complete it with a byte left over from the record before.
#[test]
fn a_record_that_lost_its_last_byte_is_dropped() {
    let door = bus_channel_door();
    let channel = door.channel("Body").unwrap();
    door.wait_console("^LockRequest lost$", Duration::from_secs(1)).unwrap(); // running, nothing received yet
    channel.send(0x200, &[0x02, 0x34, 0x12, 0x01], false).unwrap();
    door.wait_console("^LockRequest 2$", CONSOLE).unwrap();
    // LockRequest 1, short
    channel
        .send_raw(&[0x02, 0x01, 0x02, 0x02, 0x01, 0x01, 0x02, 0x04, 0x01, 0x01, 0x01, 0x05, 0x01, 0x34, 0x12, 0x00])
        .unwrap();
    // Com reads its Signals in its main function: leave it several periods before
    // the next frame overwrites the value (a host delay that can only weaken the test).
    std::thread::sleep(Duration::from_millis(200));
    channel.send(0x200, &[0x00, 0x34, 0x12, 0x01], false).unwrap();
    door.wait_console("^LockRequest 0$", CONSOLE).unwrap();
    assert!(!door.console().iter().any(|l| l == "LockRequest 1"), "{:?}", door.console());
}

/// spec/bus-channel.md, version 2: a client that joins a running ECU asks for
/// its hello, and the ECU sends one again.
#[test]
fn the_door_answers_a_hello_request() {
    let door = bus_channel_door();
    let channel = door.channel("Body").unwrap();
    assert_eq!(channel.hello(), Some(Hello { version: 2, controller: 0 }));
    assert_eq!(channel.request_hello(HANG).unwrap(), 0);
}
