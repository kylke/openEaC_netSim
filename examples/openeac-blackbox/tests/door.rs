// SPDX-License-Identifier: Apache-2.0
//! The Door ECU (testbed/apps/door) seen from its bus and console only.
//! Ported from test_door.py.

mod common;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use common::{bcm, door, door_network, Door, CONSOLE, HANG};
use netsim_core::channel::{Frame, Hello};
use netsim_core::codec::decode;
use netsim_core::network::Network;

const PERIOD_US: i64 = 100_000;
const TOLERANCE_US: i64 = 1_000; // task scheduling in the ECU, not host jitter: times are ECU times

/// The next `count` Frames `name` the ECU sends; fails if they don't come.
fn frames(ecu: &Door, name: &str, network: &Network, count: usize) -> Vec<Frame> {
    let frame = network.frame(name).unwrap();
    let channel = ecu.channel(&frame.bus).unwrap();
    let deadline = Instant::now() + HANG;
    let mut out = Vec::new();
    while out.len() < count {
        let f = channel.receive(deadline.saturating_duration_since(Instant::now()));
        let f = f.unwrap_or_else(|| panic!("{} of {count} {name} within {HANG:?} of host time", out.len()));
        if f.can_id == frame.id {
            out.push(f);
        }
    }
    out
}

/// Every frame the ECU sends on `bus` until one at ECU time `time_us` or
/// later (included). DoorStatus, every 100 ms, keeps the ECU clock coming.
fn frames_until(ecu: &Door, bus: &str, time_us: u32) -> Vec<Frame> {
    let channel = ecu.channel(bus).unwrap();
    let deadline = Instant::now() + HANG;
    let mut out: Vec<Frame> = Vec::new();
    while out.last().is_none_or(|f| f.time_us < time_us) {
        let f = channel.receive(deadline.saturating_duration_since(Instant::now()));
        let f =
            f.unwrap_or_else(|| panic!("no frame on {bus} up to {time_us} us of ECU time (last: {:?})", out.last()));
        out.push(f);
    }
    out
}

fn decoded(network: &Network, name: &str, f: &Frame) -> HashMap<String, i128> {
    decode(network.frame(name).unwrap(), f.data()).into_iter().map(|(s, v)| (s.to_string(), v)).collect()
}

fn signals(values: &[(&str, i128)]) -> HashMap<String, i128> {
    values.iter().map(|(s, v)| (s.to_string(), *v)).collect()
}

#[test]
fn door_status_every_100_ms_of_ecu_time() {
    let (door, network) = (door(), door_network());
    let status = frames(&door, "DoorStatus", &network, 10);
    assert_eq!(status.len(), 10);
    let periods: Vec<i64> = status.windows(2).map(|w| w[1].time_us as i64 - w[0].time_us as i64).collect();
    assert!(periods.iter().all(|p| (p - PERIOD_US).abs() <= TOLERANCE_US), "{periods:?}");
}

#[test]
fn door_status_initial_values() {
    let (door, network) = (door(), door_network());
    let first = frames(&door, "DoorStatus", &network, 1);
    let expected = signals(&[("DoorOpen", 0), ("DoorLocked", 1), ("DoorAngle", 0x123), ("DoorTemp", 21)]);
    assert_eq!(decoded(&network, "DoorStatus", &first[0]), expected);
}

/// Everything on the bus is a Frame the Door sends, with the Frame's length.
#[test]
fn door_sends_only_its_frames_with_their_lengths() {
    let (door, network) = (door(), door_network());
    let own: HashMap<u32, _> = network.sent_by("Door").map(|f| (f.id, f)).collect();
    let mut seen = HashSet::new();
    for f in frames_until(&door, "Body", 1_500_000) {
        // DoorWindow goes out at 1 s
        let frame = own.get(&f.can_id).unwrap_or_else(|| panic!("unexpected frame id {:#x}", f.can_id));
        assert_eq!(f.data().len(), frame.length as usize, "{} {:?}", frame.name, f.data());
        seen.insert(frame.name.clone());
    }
    assert_eq!(seen, HashSet::from(["DoorStatus".to_string(), "DoorWindow".to_string()]));
}

#[test]
fn door_window_is_sent_once_when_it_changes() {
    let (door, network) = (door(), door_network());
    let window_id = network.frame("DoorWindow").unwrap().id;
    let window: Vec<Frame> =
        frames_until(&door, "Body", 1_600_000).into_iter().filter(|f| f.can_id == window_id).collect();
    assert_eq!(window.len(), 1);
    assert!((window[0].time_us as i64 - 1_000_000).abs() <= 20_000, "{}", window[0].time_us);
    assert_eq!(decoded(&network, "DoorWindow", &window[0]), signals(&[("WindowPos", 512)]));
}

#[test]
fn lock_request_drives_door_locked() {
    let (door, network) = (door(), door_network());
    let bcm = bcm(&door);
    let door_locked = || decoded(&network, "DoorStatus", &frames(&door, "DoorStatus", &network, 1)[0])["DoorLocked"];

    door.drain_console();
    for (request, locked) in [(2, 0), (1, 1), (0, 1)] {
        // 0 keeps the state
        bcm.set(&[("LockRequest", request)]).unwrap();
        door.wait_console(&format!("^LockRequest {request}$"), CONSOLE).unwrap();
        frames(&door, "DoorStatus", &network, 1); // possibly built before the request
        assert_eq!(door_locked(), locked, "after LockRequest {request}");
    }
}

#[test]
fn lock_request_times_out_when_the_bcm_goes_silent() {
    let door = door();
    let bcm = bcm(&door);
    door.wait_console("^LockRequest 0$", CONSOLE).unwrap(); // the Bcm's BcmCommand every 50 ms
    let seen = door.console().len();
    std::thread::sleep(Duration::from_millis(500));
    assert!(!door.console()[seen..].iter().any(|l| l == "LockRequest lost"));
    bcm.silence("Bcm");
    door.drain_console();
    door.wait_console("^LockRequest lost$", Duration::from_secs(1)).unwrap();
}

/// Without the Bcm, the timeout runs again and again (every 200 ms of ECU
/// time: the exact timing is checked by the com-signals Module Test).
#[test]
fn lock_request_timeout_repeats_while_nothing_comes() {
    let door = door();
    for _ in 0..3 {
        door.wait_console("^LockRequest lost$", Duration::from_secs(1)).unwrap();
    }
}

/// spec/bus-channel.md, vector "last group one byte short": the Door must
/// drop it, not complete it with a byte left over from the record before.
#[test]
fn a_record_that_lost_its_last_byte_is_dropped() {
    let door = door();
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
    let door = door();
    let channel = door.channel("Body").unwrap();
    assert_eq!(channel.hello(), Some(Hello { version: 2, controller: 0 }));
    assert_eq!(channel.request_hello(HANG).unwrap(), 0);
}
