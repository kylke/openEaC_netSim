// SPDX-License-Identifier: Apache-2.0
//! The Rest of Bus plays the other ECUs: periodic Frames on the host clock
//! with no drift and no bursts, on-change Frames once at start, then when they
//! change (ported from tests/test_rest_of_bus.py; next_due's tests are unit
//! tests in rest_of_bus.rs).

mod common;

use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{body_star, needs_openeac};
use netsim_core::codec::decode;
use netsim_core::network::{self, Network};
use netsim_core::rest_of_bus::{FrameSink, RestOfBus};

#[derive(Default)]
struct FakeChannel {
    sent: Mutex<Vec<(Instant, u32, Vec<u8>)>>,
}

impl FrameSink for FakeChannel {
    fn send(&self, can_id: u32, data: &[u8]) -> io::Result<()> {
        self.sent.lock().unwrap().push((Instant::now(), can_id, data.to_vec()));
        Ok(())
    }
}

fn body() -> Option<Arc<Network>> {
    let openeac = needs_openeac()?;
    Some(Arc::new(network::load(&body_star(&openeac), Some("BODY")).unwrap()))
}

fn signal(network: &Network, frame: &str, data: &[u8], name: &str) -> i128 {
    let f = network.frame(frame).unwrap();
    decode(f, data).into_iter().find(|(n, _)| *n == name).unwrap().1
}

#[test]
fn the_bcm_around_the_door() {
    let Some(body) = body() else { return };
    let channel = Arc::new(FakeChannel::default());
    let rest = RestOfBus::new(body.clone(), ["Door"], [("Body", channel.clone() as Arc<dyn FrameSink>)])
        .start()
        .unwrap();
    std::thread::sleep(Duration::from_millis(320));
    rest.stop();
    let sent = channel.sent.lock().unwrap();
    assert!(sent.iter().all(|(_, id, _)| *id == 0x200)); // only the Bcm's Frame: the Door's are the ECU under test's
    assert!((6..=8).contains(&sent.len()), "{}", sent.len()); // every 50 ms, the first at once
    let bcm = body.frame("BcmCommand").unwrap();
    assert_eq!(decode(bcm, &sent[0].2), [("LockRequest", 0), ("VehicleSpeed", 0)]);
}

/// With the Bcm under test, the Rest of Bus is the Door: DoorWindow (on
/// change) goes out once with its initial value, then only when WindowPos changes.
#[test]
fn on_change_frames_go_out_once_at_start_then_on_change() {
    let Some(body) = body() else { return };
    let channel = Arc::new(FakeChannel::default());
    let rest = RestOfBus::new(body.clone(), ["Bcm"], [("Body", channel.clone() as Arc<dyn FrameSink>)])
        .start()
        .unwrap();
    std::thread::sleep(Duration::from_millis(250));
    rest.set(&[("WindowPos", 5)]).unwrap();
    rest.set(&[("WindowPos", 5)]).unwrap(); // no change: nothing sent
    std::thread::sleep(Duration::from_millis(50));
    rest.stop();
    let sent = channel.sent.lock().unwrap();
    let window: Vec<i128> = sent
        .iter()
        .filter(|s| s.1 == 0x121)
        .map(|s| signal(&body, "DoorWindow", &s.2, "WindowPos"))
        .collect();
    assert_eq!(window, [0, 5]);
    let status: Vec<&Vec<u8>> = sent.iter().filter(|s| s.1 == 0x120).map(|s| &s.2).collect();
    assert!((3..=4).contains(&status.len()), "{}", status.len()); // every 100 ms
    assert_eq!(signal(&body, "DoorStatus", status[0], "DoorTemp"), -40);
}

#[test]
fn a_signal_it_does_not_send_is_refused() {
    let Some(body) = body() else { return };
    let channel = Arc::new(FakeChannel::default());
    let rest = RestOfBus::new(body, ["Door"], [("Body", channel as Arc<dyn FrameSink>)]);
    assert_eq!(
        rest.set(&[("WindowPos", 1)]).unwrap_err().to_string(),
        "WindowPos is not a Signal sent by the Rest of Bus"
    );
}

#[test]
fn buses_without_a_channel_are_not_played() {
    let Some(body) = body() else { return };
    let rest = RestOfBus::new(body, ["Door"], Vec::<(String, Arc<dyn FrameSink>)>::new());
    assert!(rest.frames().is_empty());
}

/// A sink that blocks once, as a host that stalls: the Rest of Bus skips the
/// sends it missed rather than sending them as a burst.
#[test]
fn a_stalled_host_skips_sends_instead_of_a_burst() {
    struct Stalling {
        sent: Mutex<Vec<Instant>>,
    }
    impl FrameSink for Stalling {
        fn send(&self, _: u32, _: &[u8]) -> io::Result<()> {
            let mut sent = self.sent.lock().unwrap();
            sent.push(Instant::now());
            if sent.len() == 2 {
                std::thread::sleep(Duration::from_millis(300)); // the host stalls
            }
            Ok(())
        }
    }
    let Some(body) = body() else { return };
    let sink = Arc::new(Stalling {
        sent: Mutex::new(Vec::new()),
    });
    let rest = RestOfBus::new(body, ["Door"], [("Body", sink.clone() as Arc<dyn FrameSink>)])
        .start()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    rest.stop();
    // BcmCommand every 50 ms: sent at 0 and 50 ms, which stalls until 350 ms;
    // then at 350, 400, 450 ms. A burst would send the 5 missed at 350 ms.
    let sent = sink.sent.lock().unwrap();
    let gaps: Vec<Duration> = sent.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(sent.len() <= 7, "{gaps:?}");
    assert!(gaps.iter().all(|g| *g >= Duration::from_millis(25)), "{gaps:?}");
}

/// set() with a Signal it does not send changes nothing: the values before it
/// in the same call are not taken either, so setting them again sends them.
#[test]
fn a_refused_set_changes_nothing() {
    let Some(body) = body() else { return };
    let channel = Arc::new(FakeChannel::default());
    let rest = RestOfBus::new(body.clone(), ["Bcm"], [("Body", channel.clone() as Arc<dyn FrameSink>)])
        .start()
        .unwrap();
    std::thread::sleep(Duration::from_millis(10)); // DoorWindow went out at start
    assert!(rest.set(&[("WindowPos", 5), ("LockRequest", 1)]).is_err()); // LockRequest is the Bcm's
    assert_eq!(rest.values()["WindowPos"], 0);
    rest.set(&[("WindowPos", 5)]).unwrap();
    rest.stop();
    let window: Vec<i128> = channel
        .sent
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.1 == 0x121)
        .map(|s| signal(&body, "DoorWindow", &s.2, "WindowPos"))
        .collect();
    assert_eq!(window, [0, 5]);
}
