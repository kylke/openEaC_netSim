// SPDX-License-Identifier: Apache-2.0
//! `BusChannel::wait_hello(timeout)` (docs/design/bus-channel-client.md) is
//! true once a hello has come: it returns when the hello comes, not at the end
//! of its timeout, and false at once when the channel closes without one.

mod common;

use std::time::{Duration, Instant};

use common::{hello, EcuSide, TempDir};
use netsim_core::channel::{BusChannel, ConnectOptions};

const LONG: Duration = Duration::from_secs(20);

#[test]
fn wait_hello_returns_when_the_hello_comes() {
    let dir = TempDir::new();
    let side = EcuSide::new(dir.join("can0.sock"));
    let channel = BusChannel::connect(&side.path, ConnectOptions::default()).unwrap();
    side.send(&hello(2, 0));
    let start = Instant::now();
    assert!(channel.wait_hello(LONG));
    assert!(start.elapsed() < LONG / 2, "returned after {:?}", start.elapsed());
    channel.close();
}

#[test]
fn wait_hello_is_false_at_once_when_the_channel_closes_without_one() {
    let dir = TempDir::new();
    let side = EcuSide::new(dir.join("can0.sock"));
    let channel = BusChannel::connect(&side.path, ConnectOptions::default()).unwrap();
    assert!(side.connected(Duration::from_secs(5)));
    side.close();
    let start = Instant::now();
    assert!(!channel.wait_hello(LONG));
    assert!(start.elapsed() < LONG / 2, "returned after {:?}", start.elapsed());
}
