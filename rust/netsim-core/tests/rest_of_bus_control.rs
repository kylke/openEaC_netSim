// SPDX-License-Identifier: Apache-2.0
//! What drives the Rest of Bus besides its schedule (docs/design/rest-of-bus.md):
//! silencing an ECU, a mixed Frame sent on change, a write error.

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

/// With the Bcm under test the Rest of Bus plays the Door: silencing it stops
/// its Frames, periodic and on change, until it is resumed.
#[test]
fn a_silenced_ecu_sends_nothing_until_resumed() {
    let Some(body) = body() else { return };
    let channel = Arc::new(FakeChannel::default());
    let rest = RestOfBus::new(body, ["Bcm"], [("Body", channel.clone() as Arc<dyn FrameSink>)])
        .start()
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    rest.silence("Door");
    std::thread::sleep(Duration::from_millis(20)); // a send already past the check finishes
    let silenced = channel.sent.lock().unwrap().len();
    rest.set(&[("WindowPos", 7)]).unwrap(); // on change, but silent
    std::thread::sleep(Duration::from_millis(250)); // DoorStatus is due twice meanwhile
    assert_eq!(channel.sent.lock().unwrap().len(), silenced);
    rest.resume("Door");
    std::thread::sleep(Duration::from_millis(250));
    rest.stop();
    let sent = channel.sent.lock().unwrap();
    assert!(sent[silenced..].iter().any(|s| s.1 == 0x120), "DoorStatus goes out again");
}

/// A mixed Frame (BcmCommand, every 50 ms) also goes out at once when one of
/// its Signals changes.
#[test]
fn a_mixed_frame_also_goes_out_on_change() {
    let Some(body) = body() else { return };
    let channel = Arc::new(FakeChannel::default());
    let rest = RestOfBus::new(body.clone(), ["Door"], [("Body", channel.clone() as Arc<dyn FrameSink>)])
        .start()
        .unwrap();
    std::thread::sleep(Duration::from_millis(10)); // the first periodic send is done
    let before = channel.sent.lock().unwrap().len();
    rest.set(&[("LockRequest", 2)]).unwrap(); // sent on this thread, before set() returns
    let sent: Vec<(Instant, u32, Vec<u8>)> = channel.sent.lock().unwrap().clone();
    rest.stop();
    // the next periodic send is ~40 ms away: what came is the send on change
    assert!(sent[before..]
        .iter()
        .any(|s| s.1 == 0x200 && signal(&body, "BcmCommand", &s.2, "LockRequest") == 2));
}

/// A write error (the ECU side went away) stops the Rest of Bus's thread,
/// keeping the error.
#[test]
fn a_write_error_stops_it_and_is_kept() {
    struct Gone {
        sends: Mutex<u32>,
    }
    impl FrameSink for Gone {
        fn send(&self, _: u32, _: &[u8]) -> io::Result<()> {
            *self.sends.lock().unwrap() += 1;
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "the ECU side went away"))
        }
    }
    let Some(body) = body() else { return };
    let sink = Arc::new(Gone { sends: Mutex::new(0) });
    let rest = RestOfBus::new(body, ["Door"], [("Body", sink.clone() as Arc<dyn FrameSink>)])
        .start()
        .unwrap();
    std::thread::sleep(Duration::from_millis(200)); // BcmCommand would be due 4 more times
    assert_eq!(*sink.sends.lock().unwrap(), 1);
    let error = rest.error().expect("the error is kept");
    assert!(error.contains("the ECU side went away"), "{error}");
    rest.stop();
}
