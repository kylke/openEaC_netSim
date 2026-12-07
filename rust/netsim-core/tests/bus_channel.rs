// SPDX-License-Identifier: Apache-2.0
//! How a Bus Channel starts (spec section 2), and what the client sends
//! (ported from tests/test_bus_channel.py; its test vectors are in spec_vectors.rs).

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{frame_bytes, hello, EcuSide, TempDir};
use netsim_core::channel::{BusChannel, ChannelError, ConnectOptions, Hello, Start};

const SECOND: Duration = Duration::from_secs(1);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn side(dir: &TempDir) -> EcuSide {
    EcuSide::new(dir.join("can0.sock"))
}

fn connect(side: &EcuSide) -> BusChannel {
    BusChannel::connect(&side.path, ConnectOptions::default()).unwrap()
}

#[test]
fn a_channel_starts_with_the_ecus_hello() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    side.send(&[hello(2, 2), frame_bytes(0x120, &[1], 7)].concat());
    assert_eq!(channel.start(SECOND).unwrap(), Start::Hello);
    assert_eq!(channel.hello(), Some(Hello { version: 2, controller: 2 }));
    assert!(!channel.joined_running());
    let frame = channel.receive(SECOND).unwrap();
    assert_eq!((frame.can_id, frame.data(), frame.time_us), (0x120, &[1u8][..], 7));
    channel.close();
}

/// The first run may be the tail of a record: here the tail of a frame record
/// for 0x120 that decodes as a valid frame for 0x7ff. It must be dropped.
#[test]
fn joining_a_running_ecu_drops_up_to_the_first_zero() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    side.send(&[frame_bytes(0x7FF, &[], 0), frame_bytes(0x121, &[2, 0], 1000)].concat());
    assert_eq!(channel.start(SECOND).unwrap(), Start::Running);
    assert!(channel.hello().is_none() && channel.joined_running());
    let frame = channel.receive(SECOND).unwrap();
    assert_eq!((frame.can_id, frame.data(), frame.time_us), (0x121, &[2u8, 0][..], 1000));
    assert!(channel.receive(ms(100)).is_none());
    assert_eq!(side.hello_requests(), 1); // spec section 2: it asked for a hello
    channel.close();
}

#[test]
fn a_joined_channel_takes_the_hello_that_answers_its_request() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    side.send(&frame_bytes(0x7FF, &[], 0)); // the tail of a record: joined a running ECU
    assert_eq!(channel.start(SECOND).unwrap(), Start::Running);
    side.send(&[frame_bytes(0x120, &[5], 0), hello(2, 3)].concat());
    assert!(channel.wait_hello(SECOND));
    assert_eq!(channel.hello(), Some(Hello { version: 2, controller: 3 }));
    assert_eq!(channel.receive(SECOND).unwrap().data(), &[5]);
    channel.close();
}

#[test]
fn request_hello_returns_the_controller_of_the_answer() {
    let dir = TempDir::new();
    let side = Arc::new(side(&dir));
    let channel = connect(&side);
    side.send(&hello(2, 1));
    assert_eq!(channel.start(SECOND).unwrap(), Start::Hello);
    let s = side.clone();
    std::thread::spawn(move || {
        std::thread::sleep(ms(50));
        s.send(&hello(2, 1));
    });
    assert_eq!(channel.request_hello(2 * SECOND).unwrap(), 1);
    assert_eq!(side.hello_requests(), 1);
    channel.close();
}

/// An ECU of version 1 drops the request.
#[test]
fn request_hello_fails_without_an_answer() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    side.send(&hello(1, 0));
    assert_eq!(channel.start(SECOND).unwrap(), Start::Hello);
    match channel.request_hello(ms(100)) {
        Err(ChannelError::Protocol(e)) => assert!(e.to_string().contains("no hello"), "{e}"),
        other => panic!("{other:?}"),
    }
    channel.close();
}

#[test]
fn request_hello_on_a_channel_that_closes() {
    let dir = TempDir::new();
    let side = Arc::new(side(&dir));
    let channel = connect(&side);
    side.send(&hello(2, 0));
    assert_eq!(channel.start(SECOND).unwrap(), Start::Hello);
    let s = side.clone();
    std::thread::spawn(move || {
        std::thread::sleep(ms(50));
        s.close();
    });
    match channel.request_hello(2 * SECOND) {
        Err(ChannelError::Closed(e)) => assert!(e.contains("closed before a hello answered"), "{e}"),
        other => panic!("{other:?}"),
    }
    channel.close();
}

#[test]
fn a_channel_closed_before_anything_came() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    assert!(side.connected(5 * SECOND));
    side.close();
    assert_eq!(channel.start(2 * SECOND).unwrap(), Start::Closed);
    assert!(!channel.joined_running() && channel.hello().is_none());
    channel.close();
}

#[test]
fn a_lone_zero_is_not_the_first_run() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    side.send(&[&[0u8][..], &hello(2, 0)].concat());
    assert_eq!(channel.start(SECOND).unwrap(), Start::Hello);
    channel.close();
}

/// Nothing within the timeout: the first run that comes later is still
/// dropped (it may be the tail of a record), the next ones are frames.
#[test]
fn a_silent_running_ecu_is_taken_as_version_1() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    assert_eq!(channel.start(ms(100)).unwrap(), Start::Silent);
    side.send(&[frame_bytes(0x120, &[5], 0), frame_bytes(0x120, &[6], 0)].concat());
    assert_eq!(channel.receive(SECOND).unwrap().data(), &[6]);
    channel.close();
}

#[test]
fn a_late_hello_is_still_a_hello() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    assert_eq!(channel.start(ms(50)).unwrap(), Start::Silent);
    side.send(&[hello(2, 1), frame_bytes(0x120, &[5], 0)].concat());
    assert_eq!(channel.receive(SECOND).unwrap().data(), &[5]);
    assert_eq!(channel.hello(), Some(Hello { version: 2, controller: 1 }));
    assert!(!channel.joined_running()); // maybe only slow to start: not known to run
    channel.close();
}

#[test]
fn an_unknown_protocol_version_is_refused() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    side.send(&[hello(3, 0), frame_bytes(0x120, &[1], 0)].concat());
    let error = channel.start(SECOND).unwrap_err();
    assert!(error.to_string().contains("version 3"), "{error}");
    assert!(channel.wait_closed(SECOND));
    assert!(channel.receive(ms(100)).is_none()); // nothing read on
    channel.close();
}

#[test]
fn expect_hello_refuses_a_frame_first() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    side.send(&[&[0u8][..], &frame_bytes(0x120, &[1], 0)].concat());
    let error = channel.expect_hello(SECOND).unwrap_err();
    assert!(error.to_string().contains("hello"), "{error}");
    channel.close();
}

#[test]
fn frames_sent_to_the_ecu() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    let sent = Arc::new(Mutex::new(Vec::new()));
    let s = sent.clone();
    channel.listen_sent(move |f| s.lock().unwrap().push((f.can_id, f.time_us)));
    channel.send(0x200, &[0x02, 0x34, 0x12, 0x00], false).unwrap();
    channel.close();
    assert!(side.wait_done(SECOND));
    assert_eq!(side.frames(), vec![(0x200, vec![0x02, 0x34, 0x12, 0x00])]);
    assert_eq!(*sent.lock().unwrap(), vec![(0x200, 0)]);
}

#[test]
fn a_batch_is_one_write_of_each_frame_in_order() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    let mut a = [0u8; 8];
    a[0] = 1;
    channel.send_batch(&[(0x100, a, 1, false), (0x101, [0; 8], 0, false)]).unwrap();
    channel.close();
    assert!(side.wait_done(SECOND));
    assert_eq!(side.frames(), vec![(0x100, vec![1]), (0x101, vec![])]);
}

/// What the Black-box Tests' `channel.sock.sendall` did: bytes as they are,
/// a malformed record too; the ECU side gets exactly them.
#[test]
fn send_raw_writes_the_bytes_as_they_are() {
    let dir = TempDir::new();
    let side = side(&dir);
    let channel = connect(&side);
    let short = [
        0x02, 0x01, 0x02, 0x02, 0x01, 0x01, 0x02, 0x04, 0x01, 0x01, 0x01, 0x05, 0x01, 0x34, 0x12, 0x00,
    ];
    channel.send_raw(&short).unwrap();
    let deadline = std::time::Instant::now() + ms(2000);
    while side.received().len() < short.len() {
        assert!(std::time::Instant::now() < deadline, "{:?}", side.received());
        std::thread::sleep(ms(5));
    }
    assert_eq!(side.received(), short);
}

/// docs/design/bus-channel-client.md, Connecting: netsim retries every 20 ms
/// until the socket accepts, so a socket the emulator serves later is reached.
#[test]
fn connecting_retries_until_the_socket_is_served() {
    let dir = TempDir::new();
    let path = dir.join("can0.sock");
    let late = {
        let path = path.clone();
        std::thread::spawn(move || {
            std::thread::sleep(ms(200));
            EcuSide::new(path)
        })
    };
    let options = ConnectOptions {
        connect_timeout: 5 * SECOND,
        ..ConnectOptions::default()
    };
    let channel = BusChannel::connect(&path, options).expect("connected once the socket is served");
    let side = late.join().unwrap();
    assert!(side.connected(SECOND));
    channel.close();
}

/// …until `connect_timeout` has passed: then it fails with the last connection error.
#[test]
fn connecting_fails_once_the_timeout_has_passed() {
    let dir = TempDir::new();
    let options = ConnectOptions {
        connect_timeout: ms(200),
        ..ConnectOptions::default()
    };
    let started = std::time::Instant::now();
    let error = BusChannel::connect(dir.join("can0.sock"), options)
        .err()
        .expect("no socket: an error");
    let waited = started.elapsed();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    assert!(waited >= ms(200) && waited < 5 * SECOND, "{waited:?}");
}
