// SPDX-License-Identifier: Apache-2.0
//! The Door ECU (testbed/apps/door) seen from its bus and console only, in
//! simulation time: every time below is simulation time, from the Door's start.

mod common;

use std::collections::{HashMap, HashSet};

use common::{door, door_and_bcm, door_network, Seen};
use netsim_core::channel::Frame;
use netsim_core::codec::decode;

const PERIOD_US: i64 = 100_000;
const TOLERANCE_US: i64 = 1_000; // task scheduling in the ECU

/// The Frames `name` among those seen, each with its time in us.
fn frames(seen: &Seen, name: &str) -> Vec<(u64, Frame)> {
    let id = door_network().frame(name).unwrap().id;
    seen.frames.iter().filter(|(_, f)| f.can_id == id).copied().collect()
}

fn decoded(name: &str, f: &Frame) -> HashMap<String, i128> {
    decode(door_network().frame(name).unwrap(), f.data()).into_iter().map(|(s, v)| (s.to_string(), v)).collect()
}

fn signals(values: &[(&str, i128)]) -> HashMap<String, i128> {
    values.iter().map(|(s, v)| (s.to_string(), *v)).collect()
}

fn lines(seen: &Seen, line: &str) -> usize {
    seen.console.iter().filter(|l| *l == line).count()
}

#[test]
fn door_status_every_100_ms() {
    let status = frames(&door().run_until(1_050), "DoorStatus");
    assert_eq!(status.len(), 11);
    let periods: Vec<i64> = status.windows(2).map(|w| w[1].0 as i64 - w[0].0 as i64).collect();
    assert!(periods.iter().all(|p| (p - PERIOD_US).abs() <= TOLERANCE_US), "{periods:?}");
}

#[test]
fn door_status_initial_values() {
    let status = frames(&door().run_until(50), "DoorStatus");
    let expected = signals(&[("DoorOpen", 0), ("DoorLocked", 1), ("DoorAngle", 0x123), ("DoorTemp", 21)]);
    assert_eq!(decoded("DoorStatus", &status[0].1), expected);
}

/// Everything on the bus is a Frame the Door sends, with the Frame's length.
#[test]
fn door_sends_only_its_frames_with_their_lengths() {
    let network = door_network();
    let own: HashMap<u32, _> = network.sent_by("Door").map(|f| (f.id, f)).collect();
    let mut seen = HashSet::new();
    // DoorWindow goes out at 1 s
    for (_, f) in door().run_until(1_500).frames {
        let frame = own.get(&f.can_id).unwrap_or_else(|| panic!("unexpected frame id {:#x}", f.can_id));
        assert_eq!(f.data().len(), frame.length as usize, "{} {:?}", frame.name, f.data());
        seen.insert(frame.name.as_str());
    }
    assert_eq!(seen, HashSet::from(["DoorStatus", "DoorWindow"]));
}

#[test]
fn door_window_is_sent_once_when_it_changes() {
    let window = frames(&door().run_until(1_600), "DoorWindow");
    assert_eq!(window.len(), 1);
    assert!((window[0].0 as i64 - 1_000_000).abs() <= 20_000, "{}", window[0].0);
    assert_eq!(decoded("DoorWindow", &window[0].1), signals(&[("WindowPos", 512)]));
}

#[test]
fn lock_request_drives_door_locked() {
    let mut door = door_and_bcm();
    let mut now = 100;
    door.run_until(now);
    for (request, locked) in [(2, 0), (1, 1), (0, 1)] {
        // 0 keeps the state
        door.set(&[("LockRequest", request)]).unwrap();
        now += 250;
        let seen = door.run_until(now);
        assert!(lines(&seen, &format!("LockRequest {request}")) > 0, "{:?}", seen.console);
        let (_, last) = frames(&seen, "DoorStatus").pop().unwrap();
        assert_eq!(decoded("DoorStatus", &last)["DoorLocked"], locked, "after LockRequest {request}");
    }
}

/// The Bcm sends its BcmCommand every 50 ms, the last one at 451 ms; the
/// timeout is 200 ms.
#[test]
fn lock_request_times_out_when_the_bcm_goes_silent() {
    let mut door = door_and_bcm();
    let seen = door.run_until(500);
    assert!(lines(&seen, "LockRequest 0") > 0, "{:?}", seen.console);
    assert_eq!(lines(&seen, "LockRequest lost"), 0);
    door.silence("Bcm");
    assert_eq!(lines(&door.run_until(640), "LockRequest lost"), 0);
    assert_eq!(lines(&door.run_until(680), "LockRequest lost"), 1);
}

/// Without the Bcm, the timeout runs again and again (every 200 ms; the exact
/// timing is checked by the com-signals Module Test).
#[test]
fn lock_request_timeout_repeats_while_nothing_comes() {
    let seen = door().run_until(1_100);
    assert_eq!(lines(&seen, "LockRequest lost"), 5, "{:?}", seen.console);
}

/// What simulation time is for: nothing depends on how busy the computer is.
#[test]
fn two_runs_are_the_same() {
    let run = || {
        let mut door = door_and_bcm();
        let mut out = Vec::new();
        for (until, request) in [(333, 2), (700, 1), (1_300, 0)] {
            let seen = door.run_until(until);
            let frames: Vec<_> = seen.frames.iter().map(|(t, f)| (*t, f.can_id, f.data().to_vec())).collect();
            out.push((frames, seen.console));
            door.set(&[("LockRequest", request)]).unwrap();
        }
        out
    };
    assert_eq!(run(), run());
}
