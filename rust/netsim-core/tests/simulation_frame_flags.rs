// SPDX-License-Identifier: Apache-2.0
//! What a Simulation writes to an ECU under test keeps the id flags of the
//! frame: the Rest of Bus's Frames are standard (language 1 has no extended
//! id), and a frame forwarded from another ECU under test keeps its own flag
//! (docs/design/simulation.md, The router of each bus).

mod common;

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use common::{change_json, door_star, frame_bytes, hello, needs_openeac, write_manifest, EcuSide, TempDir};
use netsim_core::channel::{cobs_decode, cobs_encode, frame_record, parse_record, Frame, Record};
use netsim_core::simulation::{SetupEcu, Simulation, SimulationSetup};

const SECOND: Duration = Duration::from_secs(1);

/// The frames an ECU side was sent, with their flags.
fn frames(side: &EcuSide) -> Vec<Frame> {
    let mut out = Vec::new();
    for run in side.received().split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let mut record = Vec::new();
        if cobs_decode(run, &mut record).is_ok() {
            if let Some(Record::Frame(f)) = parse_record(&record, Instant::now()) {
                out.push(f);
            }
        }
    }
    out
}

fn until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + 5 * SECOND;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Starts the Simulation while each fake ECU side sends its hello.
fn start(simulation: &Arc<Simulation>, sides: &[&EcuSide]) {
    let (done, finished) = mpsc::channel();
    let s = simulation.clone();
    std::thread::spawn(move || {
        s.start().unwrap();
        let _ = done.send(());
    });
    for side in sides {
        side.send(&hello(2, 0));
    }
    finished.recv_timeout(10 * SECOND).expect("start() returned");
}

#[test]
fn the_rest_of_bus_writes_standard_frames_and_the_router_keeps_each_flag() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let (door, bcm) = (EcuSide::new(tmp.join("door.sock")), EcuSide::new(tmp.join("bcm.sock")));
    let a = write_manifest(tmp.path(), &[("Body", door.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    // Only the Door under test: the Rest of Bus plays the Bcm to it.
    let alone = Arc::new(
        SimulationSetup::new(vec![SetupEcu::new(&a, false)])
            .with_network(door_star(&openeac), None)
            .create_in_host_time(5 * SECOND, &[])
            .unwrap(),
    );
    start(&alone, &[&door]);
    until(|| frames(&door).len() >= 2);
    alone.stop();
    assert!(
        frames(&door).iter().all(|f| (f.can_id, f.extended) == (0x200, false)),
        "{:?}",
        frames(&door)
    );

    // The Door and the Bcm under test: what one sends reaches the other with its flag.
    let door = EcuSide::new(tmp.join("door2.sock"));
    change_json(
        &a,
        serde_json::json!({"channels": [{"bus": "Body", "kind": "can", "socket": door.path.to_str().unwrap()}]}),
    );
    let b = write_manifest(tmp.path(), &[("Body", bcm.path.to_str().unwrap())], "Bcm", None, "bcm.ecu.json");
    change_json(&b, serde_json::json!({"application": "bcm"}));
    let both = SimulationSetup {
        rest_of_bus: false,
        ..SimulationSetup::new(vec![SetupEcu::new(&a, false), SetupEcu::new(&b, false)]).with_network(door_star(&openeac), None)
    };
    let both = Arc::new(both.create_in_host_time(5 * SECOND, &[]).unwrap());
    start(&both, &[&door, &bcm]);
    let mut extended = Vec::new();
    frame_record(0x18daf110, &[1, 2], true, 5, &mut extended);
    let mut run = Vec::new();
    cobs_encode(&extended, &mut run);
    door.send(&[frame_bytes(0x120, &[0; 8], 4), run].concat());
    until(|| frames(&bcm).len() >= 2);
    both.stop();
    let got: Vec<(u32, bool)> = frames(&bcm).iter().map(|f| (f.can_id, f.extended)).collect();
    assert_eq!(got, [(0x120, false), (0x18daf110, true)]);
}
