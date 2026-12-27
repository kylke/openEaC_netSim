// SPDX-License-Identifier: Apache-2.0
//! Simulations in simulation time (docs/design/simulation-time.md), with fake
//! ECUs on real pipes.

mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{door_star, needs_openeac, write_manifest, Act, StepEcu, TempDir};
use netsim_core::connection::{SetupConnection, SharedBus};
use netsim_core::simulation::{EcuState, Event, Failure, Pace, SetupEcu, Simulation, SimulationSetup, SimulationTime, Subscription};
use netsim_core::trace::Dir;

const SECOND: Duration = Duration::from_secs(1);
const MS: Duration = Duration::from_millis(1);
const STATUS: [u8; 8] = [2, 1, 0x23, 0x15, 0, 0, 0, 0];
const COMMAND: [u8; 4] = [2, 0x34, 0x12, 0];

fn time(duration: Duration) -> SimulationTime {
    SimulationTime {
        duration: Some(duration),
        ..SimulationTime::default()
    }
}

/// `None` without openEaC.
fn setup(manifests: &[PathBuf], rest_of_bus: bool) -> Option<SimulationSetup> {
    let ecus = manifests.iter().map(|m| SetupEcu::new(m, false)).collect();
    Some(SimulationSetup {
        rest_of_bus,
        ..SimulationSetup::new(ecus).with_network(door_star(&needs_openeac()?), None)
    })
}

fn quiet(_: &common::FakeStep) -> Act {
    Act::Done(Vec::new())
}

struct Run {
    simulation: Simulation,
    events: Subscription,
}

impl Run {
    fn start(setup: &SimulationSetup, time: SimulationTime) -> Run {
        let simulation = setup.create_with(5 * SECOND, time, &[]).unwrap();
        let events = simulation.subscribe(1 << 16);
        simulation.start().unwrap();
        Run { simulation, events }
    }

    fn end(self) -> Ended {
        assert!(self.simulation.wait(20 * SECOND), "it has not ended");
        let ecus = self.simulation.ecus();
        let time = self.simulation.simulation_time().unwrap();
        self.simulation.stop();
        let (mut trace, mut notes, mut lost) = (Vec::new(), Vec::new(), 0);
        for event in self.events.events.try_iter() {
            match &*event {
                Event::Trace(t) => trace.push((t.sim_us.unwrap(), t.dir, t.frame.can_id)),
                Event::Note { text, .. } => notes.push(text.clone()),
                Event::Lagged(n) => lost += n,
                _ => {}
            }
        }
        Ended {
            ecus,
            time,
            trace,
            notes,
            lost,
        }
    }
}

struct Ended {
    ecus: Vec<netsim_core::simulation::EcuInfo>,
    time: Duration,
    /// (simulation time, who sent it, its id).
    trace: Vec<(u64, Dir, u32)>,
    notes: Vec<String>,
    lost: u64,
}

#[test]
fn every_ecu_runs_the_same_steps_and_the_last_one_ends_at_the_duration() {
    let tmp = TempDir::new();
    let (a, b) = (StepEcu::new(tmp.path(), "door", quiet), StepEcu::new(tmp.path(), "bcm", quiet));
    let manifests = [a.manifest(tmp.path(), "door", "Door"), b.manifest(tmp.path(), "bcm", "Bcm")];
    let Some(setup) = setup(&manifests, true) else { return };
    let end = Run::start(
        &setup,
        SimulationTime {
            step: 2 * MS,
            ..time(5 * MS)
        },
    )
    .end();
    assert_eq!(end.time, 5 * MS);
    // these were running before: their clocks are 2 µs ahead
    let until: Vec<u64> = a.steps().iter().map(|s| s.until_ns).collect();
    assert_eq!(until, [2_002_000, 4_002_000, 5_002_000]);
    assert_eq!(a.steps(), b.steps());
}

#[test]
fn a_frame_reaches_the_others_in_the_first_step_after_it_was_sent() {
    let tmp = TempDir::new();
    // In its second Step (1 to 2 ms): one at 1.5 ms, and one while it ends late, at 2.005 ms.
    let door = StepEcu::new(tmp.path(), "door", |s| {
        Act::Done(match s.until_ns {
            2_002_000 => vec![(0, 0x120, STATUS.to_vec(), 1_502), (0, 0x121, vec![1, 0], 2_007)],
            _ => Vec::new(),
        })
    });
    // Earlier than the Door's, but second in the setup.
    let bcm = StepEcu::new(tmp.path(), "bcm", |s| {
        Act::Done(match s.until_ns {
            2_002_000 => vec![(0, 0x200, COMMAND.to_vec(), 1_202)],
            _ => Vec::new(),
        })
    });
    let manifests = [door.manifest(tmp.path(), "door", "Door"), bcm.manifest(tmp.path(), "bcm", "Bcm")];
    let Some(setup) = setup(&manifests, true) else { return };
    let end = Run::start(&setup, time(5 * MS)).end();
    let got = |ecu: &StepEcu| -> Vec<Vec<u32>> {
        let steps = ecu.steps();
        steps.iter().map(|s| s.got.iter().map(|f| f.1).collect()).collect()
    };
    assert_eq!(got(&bcm), [vec![], vec![], vec![0x120], vec![0x121], vec![]]);
    assert_eq!(got(&door), [vec![], vec![], vec![0x200], vec![], vec![]]);
    assert_eq!(bcm.steps()[2].got, [(0, 0x120, STATUS.to_vec())]);
    assert_eq!(
        end.trace,
        [(1_200, Dir::Rx, 0x200), (1_500, Dir::Rx, 0x120), (2_005, Dir::Rx, 0x121)]
    );
}

#[test]
fn the_rest_of_bus_starts_after_the_first_step_and_keeps_its_periods() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], true) else {
        return;
    };
    let end = Run::start(&setup, time(120 * MS)).end();
    let sent: Vec<u64> = end.trace.iter().map(|t| t.0).collect();
    assert_eq!(sent, [1_000, 51_000, 101_000]);
    assert!(end.trace.iter().all(|t| (t.1, t.2) == (Dir::Tx, 0x200)));
    let got: Vec<u64> = door.steps().iter().filter(|s| !s.got.is_empty()).map(|s| s.until_ns).collect();
    assert_eq!(got, [2_002_000, 52_002_000, 102_002_000]);
}

#[test]
fn a_step_longer_than_a_period_sends_it_once() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], true) else {
        return;
    };
    let end = Run::start(
        &setup,
        SimulationTime {
            step: 120 * MS,
            ..time(360 * MS)
        },
    )
    .end();
    assert_eq!(end.trace.iter().map(|t| t.0).collect::<Vec<_>>(), [120_000, 240_000]);
}

#[test]
fn the_others_go_on_without_an_ecu_that_ends() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |s| match s.until_ns {
        3_002_000 => Act::End(vec![(0, 0x120, STATUS.to_vec(), 2_502)]),
        _ => Act::Done(Vec::new()),
    });
    let bcm = StepEcu::new(tmp.path(), "bcm", quiet);
    let manifests = [door.manifest(tmp.path(), "door", "Door"), bcm.manifest(tmp.path(), "bcm", "Bcm")];
    let Some(setup) = setup(&manifests, true) else { return };
    let end = Run::start(&setup, time(10 * MS)).end();
    assert_eq!((door.steps().len(), bcm.steps().len()), (3, 10));
    assert_eq!(end.trace, [(2_500, Dir::Rx, 0x120)]); // what it sent before it ended counts
    assert_eq!((end.ecus[0].state, end.ecus[1].state), (EcuState::Closed, EcuState::Running));
    assert!(end.ecus[0].ended_mid_run);
    let note =
        "door: its step pipes closed: its Frames are no longer sent (the Rest of Bus does not take over an ECU under test that ends)";
    assert!(end.notes.iter().any(|n| n == note), "{:?}", end.notes);
}

#[test]
fn it_ends_with_its_last_ecu() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |s| match s.until_ns {
        3_002_000 => Act::End(Vec::new()),
        _ => Act::Done(Vec::new()),
    });
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], true) else {
        return;
    };
    let end = Run::start(&setup, SimulationTime::default()).end();
    assert_eq!(end.time, 3 * MS);
}

#[test]
fn an_ecu_that_ran_before_goes_on_from_where_it_stands() {
    let tmp = TempDir::new();
    // its time_us wraps in its second Step
    let at_us = (1u64 << 32) - 1_500;
    let door = StepEcu::with_hello(tmp.path(), "door", 1, 1, at_us * 1000, |s| {
        let us = (s.until_ns / 1000 - 500) as u32;
        Act::Done(vec![(0, 0x120, STATUS.to_vec(), us)])
    });
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], false) else {
        return;
    };
    let end = Run::start(&setup, time(4 * MS)).end();
    assert_eq!(door.steps()[0].until_ns, (at_us + 1000) * 1000);
    assert_eq!(end.trace.iter().map(|t| t.0).collect::<Vec<_>>(), [500, 1_500, 2_500, 3_500]);
    let note = "door: joined at 4294.965796 s of its clock: step protocol version 1, CAN controllers 0";
    assert!(end.notes.iter().any(|n| n == note), "{:?}", end.notes);
}

#[test]
fn it_waits_for_a_slow_ecu_and_names_it() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |s| {
        if s.until_ns == 2_002_000 {
            std::thread::sleep(1300 * MS); // a breakpoint
        }
        Act::Done(Vec::new())
    });
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], true) else {
        return;
    };
    let end = Run::start(&setup, time(100 * MS)).end();
    let waits = "door: the Simulation waits for it, at 0.001000 s: it has not finished its Step";
    assert_eq!(end.notes.iter().filter(|n| *n == waits).count(), 1, "{:?}", end.notes);
    assert!(end.notes.iter().any(|n| n.starts_with("door: finished its Step after 1.")));
    assert_eq!(end.trace.iter().map(|t| t.0).collect::<Vec<_>>(), [1_000, 51_000]);
    // as without the wait
}

#[test]
fn stopping_does_not_wait_for_an_ecu_that_does_not_answer() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |_| loop {
        std::thread::park();
    });
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], true) else {
        return;
    };
    let run = Run::start(&setup, SimulationTime::default());
    std::thread::sleep(20 * MS);
    let asked = Instant::now();
    run.simulation.stop();
    assert!(asked.elapsed() < SECOND, "{:?}", asked.elapsed());
    assert_eq!(run.simulation.ecus()[0].state, EcuState::Stopped);
}

#[test]
fn another_simulation_takes_over() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], true) else {
        return;
    };
    Run::start(&setup, time(5 * MS)).end();
    let end = Run::start(&setup, time(5 * MS)).end();
    assert_eq!(end.time, 5 * MS);
    let steps = door.steps();
    assert_eq!(steps.len(), 10);
    assert_eq!(steps[5].until_ns, 5_002_000 + 10_000 + 1_000_000); // where it stood, 10 µs late
}

/// More Frames in a Step than a pipe holds.
#[test]
fn a_full_pipe_loses_nothing() {
    const MANY: usize = 5_000;
    let tmp = TempDir::new();
    let flood = |can_id: u32| {
        move |s: &common::FakeStep| {
            let us = (s.from_ns / 1000) as u32 + 20;
            Act::Done((0..MANY).map(|_| (0, can_id, vec![0xff; 8], us)).collect())
        }
    };
    let (a, b) = (
        StepEcu::new(tmp.path(), "door", flood(0x120)),
        StepEcu::new(tmp.path(), "bcm", flood(0x200)),
    );
    let manifests = [a.manifest(tmp.path(), "door", "Door"), b.manifest(tmp.path(), "bcm", "Bcm")];
    let Some(setup) = setup(&manifests, true) else { return };
    let simulation = setup.create_with(5 * SECOND, time(4 * MS), &[]).unwrap();
    // A subscriber slower than the Simulation, with little room: it loses nothing either.
    let events = simulation.subscribe(100);
    let (traced, lost) = (Arc::new(Mutex::new(0)), Arc::new(AtomicBool::new(false)));
    let (t, l) = (traced.clone(), lost.clone());
    let reader = std::thread::spawn(move || {
        for event in events.events {
            match &*event {
                Event::Trace(_) => *t.lock().unwrap() += 1,
                Event::Lagged(_) => l.store(true, Ordering::Relaxed),
                _ => {}
            }
        }
    });
    simulation.start().unwrap();
    assert!(simulation.wait(30 * SECOND));
    simulation.stop();
    drop(simulation);
    reader.join().unwrap();
    for ecu in [a, b] {
        let got: Vec<usize> = ecu.steps().iter().map(|s| s.got.len()).collect();
        assert_eq!(got, [0, MANY, MANY, MANY]);
    }
    assert_eq!((*traced.lock().unwrap(), lost.load(Ordering::Relaxed)), (8 * MANY, false));
}

#[test]
fn the_pace_changes_while_it_runs() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], true) else {
        return;
    };
    let paced = SimulationTime {
        pace: Pace::RealTime,
        ..time(3600 * SECOND)
    };
    let run = Run::start(&setup, paced);
    let started = Instant::now();
    std::thread::sleep(300 * MS);
    let ran = run.simulation.simulation_time().unwrap();
    // never faster than real time; how much slower depends on the computer
    assert!(ran > 20 * MS && ran <= started.elapsed() + 100 * MS, "{ran:?}");
    run.simulation.set_pace(Pace::Fastest);
    let deadline = Instant::now() + 20 * SECOND;
    while run.simulation.simulation_time().unwrap() < 2 * started.elapsed() + SECOND {
        assert!(Instant::now() < deadline, "no faster than real time");
        std::thread::sleep(MS);
    }
    run.simulation.stop();
    assert_eq!(run.events.events.try_iter().filter(|e| matches!(&**e, Event::Lagged(_))).count(), 0);
}

#[test]
fn what_an_ecu_must_have() {
    let tmp = TempDir::new();
    let new = StepEcu::with_hello(tmp.path(), "new", 9, 1, 0, quiet);
    let other = StepEcu::with_hello(tmp.path(), "other", 1, 0b1010, 0, quiet);
    let manifests = [new.manifest(tmp.path(), "new", "Door"), other.manifest(tmp.path(), "other", "Bcm")];
    let Some(setup) = setup(&manifests, false) else { return };
    let end = Run::start(&setup, SimulationTime::default()).end();
    assert_eq!(end.lost, 0);
    let failed: Vec<_> = end.ecus.iter().map(|e| (e.failure, e.reason.clone().unwrap())).collect();
    assert_eq!(failed[0].0, Some(Failure::Protocol));
    assert!(failed[0].1.ends_with("step protocol version 9, this tool knows 1"), "{failed:?}");
    let reason = "bus Body: the ECU has no CAN controller 0 (it has 1, 3)";
    assert_eq!(failed[1], (Some(Failure::Start), reason.to_string()));
}

#[test]
fn an_ecu_that_is_not_there() {
    let tmp = TempDir::new();
    let manifest = write_manifest(tmp.path(), &[("Body", "s")], "Door", None, "door.ecu.json");
    let step = serde_json::json!({
        "channels": [{"bus": "Body", "kind": "can", "controller": 0, "socket": "s"}],
        "step": {"command": ["sh", "-c", "echo no ECU here; exit 3"], "in": "none.in", "out": "none.out"},
    });
    common::change_json(&manifest, step);
    let Some(setup) = setup(&[manifest], false) else { return };
    let end = Run::start(&setup, SimulationTime::default()).end();
    let reason = end.ecus[0].reason.clone().unwrap();
    assert_eq!(reason, "cannot reach it through its step pipes: its command exited with status 3");
}

#[test]
fn what_cannot_run_in_simulation_time_is_refused() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let bcm = write_manifest(tmp.path(), &[("Body", "s")], "Bcm", None, "bcm.ecu.json");
    common::change_json(&bcm, serde_json::json!({"application": "bcm"}));
    let manifests = [door.manifest(tmp.path(), "door", "Door"), bcm.clone()];
    let Some(mut setup) = setup(&manifests, true) else { return };
    let refused = |setup: &SimulationSetup, time| {
        let result = setup.create_with(SECOND, time, &[]);
        result.err().unwrap().to_string()
    };
    let no_step = format!(
        "{}: bcm cannot run in simulation time: its ECU Manifest has no `step`. Add one, which says how to run it one Step at a \
         time (spec/ecu-manifest.md, Simulation time), or run in host time",
        bcm.display()
    );
    assert_eq!(refused(&setup, SimulationTime::default()), no_step);
    setup.ecus.pop();
    let step = SimulationTime {
        step: Duration::ZERO,
        ..SimulationTime::default()
    };
    assert!(refused(&setup, step).contains("the size of a Step must be a whole number of microseconds"));
    setup.connections = vec![SetupConnection {
        kind: "silkit".into(),
        buses: vec![SharedBus {
            bus: "Body".into(),
            name: None,
        }],
        ecus: Vec::new(),
        settings: Default::default(),
    }];
    let shared = "connections[0]: this netsim has no outside connection of kind `silkit`";
    assert_eq!(refused(&setup, SimulationTime::default()), shared);
}

#[test]
fn an_ecu_that_starts_again_goes_on_from_the_end_of_the_step() {
    let tmp = TempDir::new();
    let mut n = 0;
    let door = StepEcu::new(tmp.path(), "door", move |s| {
        n += 1;
        let frame = vec![(0, 0x120, STATUS.to_vec(), (s.until_ns / 1000) as u32 - 400)];
        if n == 3 {
            Act::Restart(frame)
        } else {
            Act::Done(frame)
        }
    });
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], false) else {
        return;
    };
    let end = Run::start(&setup, time(5 * MS)).end();
    let until: Vec<u64> = door.steps().iter().map(|s| s.until_ns).collect();
    assert_eq!(until, [1_002_000, 2_002_000, 3_002_000, 1_002_000, 2_002_000]);
    assert_eq!(end.trace.iter().map(|t| t.0).collect::<Vec<_>>(), [600, 1_600, 2_600, 3_600, 4_600]);
    let note = "door: started again: its clock goes on from 0.003000 s, the end of this Step";
    assert!(end.notes.iter().any(|n| n == note), "{:?}", end.notes);
}

/// An ECU that answers each Frame while the others still come: both pipes are
/// full at once, and netsim must read while it writes.
#[test]
fn both_pipes_full_at_once() {
    const MANY: usize = 6_000;
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |s| {
        let us = (s.from_ns / 1000) as u32 + 20;
        Act::Done((0..MANY).map(|_| (0, 0x120, vec![0xff; 8], us)).collect())
    });
    let bcm = StepEcu::answering(tmp.path(), "bcm", 0x200);
    let manifests = [door.manifest(tmp.path(), "door", "Door"), bcm.manifest(tmp.path(), "bcm", "Bcm")];
    let Some(setup) = setup(&manifests, false) else { return };
    let end = Run::start(&setup, time(3 * MS)).end();
    assert_eq!(end.trace.iter().filter(|t| t.2 == 0x200).count(), 2 * MANY);
}

/// Reading its pipe would take the records the first one waits for.
#[test]
fn a_second_simulation_of_the_same_ecu_is_refused() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], false) else {
        return;
    };
    let first = Run::start(&setup, SimulationTime::default());
    let second = Run::start(&setup, time(5 * MS));
    let reason = second.simulation.ecus()[0].reason.clone().unwrap();
    assert_eq!(reason, "cannot reach it through its step pipes: another netsim drives this ECU");
    second.simulation.stop();
    // the first one lost nothing, and goes on
    let steps = door.steps().len();
    std::thread::sleep(100 * MS);
    assert!(door.steps().len() > steps);
    first.simulation.stop();
}

#[test]
fn a_subscriber_that_unsubscribes_no_longer_holds_it() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |s| {
        Act::Done(vec![(0, 0x120, STATUS.to_vec(), (s.until_ns / 1000) as u32 - 10)])
    });
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], false) else {
        return;
    };
    let simulation = setup.create_with(5 * SECOND, time(SECOND), &[]).unwrap();
    let unread = simulation.subscribe(100);
    simulation.start().unwrap();
    assert!(!simulation.wait(200 * MS), "it waits for its subscriber");
    simulation.unsubscribe(unread.id);
    assert!(simulation.wait(10 * SECOND));
}

#[test]
fn what_the_last_ecu_sent_late_counts() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |s| match s.until_ns {
        2_002_000 => Act::End(vec![(0, 0x120, STATUS.to_vec(), 2_007)]),
        _ => Act::Done(Vec::new()),
    });
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], false) else {
        return;
    };
    let end = Run::start(&setup, SimulationTime::default()).end();
    assert_eq!(end.trace, [(2_005, Dir::Rx, 0x120)]);
}

#[test]
fn small_steps_start_the_rest_of_bus_no_sooner() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], true) else {
        return;
    };
    let small = SimulationTime {
        step: Duration::from_micros(300),
        ..time(10 * MS)
    };
    let end = Run::start(&setup, small).end();
    assert_eq!(end.trace[0].0, 1_200); // the first end of a Step from 1 ms on
}

/// A file named by mistake must not be written to.
#[test]
fn a_file_in_place_of_a_pipe_is_left_alone() {
    let tmp = TempDir::new();
    let file = tmp.path().join("precious.bin");
    std::fs::write(&file, b"0123456789").unwrap();
    let manifest = common::write_manifest(tmp.path(), &[("Body", "unused.sock")], "Door", None, "door.ecu.json");
    let changes = serde_json::json!({
        "channels": [{"bus": "Body", "kind": "can", "controller": 0, "socket": "unused.sock"}],
        "step": {"command": ["sleep", "5"], "in": file, "out": file},
    });
    common::change_json(&manifest, changes);
    let Some(setup) = setup(&[manifest], false) else { return };
    let run = Run::start(&setup, time(5 * MS));
    let reason = run.simulation.ecus()[0].reason.clone().unwrap();
    assert!(reason.ends_with("is not a pipe"), "{reason}");
    run.simulation.stop();
    assert_eq!(std::fs::read(&file).unwrap(), b"0123456789");
}

fn held() -> SimulationTime {
    SimulationTime {
        held: true,
        ..SimulationTime::default()
    }
}

#[test]
fn it_stands_still_where_it_was_told_to() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", |s| {
        Act::Done(match s.until_ns {
            1_502_000 => vec![(0, 0x120, STATUS.to_vec(), 1_502)],
            _ => Vec::new(),
        })
    });
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], false) else {
        return;
    };
    let run = Run::start(&setup, held());
    let sim = &run.simulation;
    assert!(sim.run_until(Duration::ZERO));
    std::thread::sleep(50 * MS);
    assert_eq!((door.steps().len(), sim.simulation_time()), (0, Some(Duration::ZERO)));
    // between two Steps: the last one is shorter, and its Frame is told
    assert!(sim.run_until(Duration::from_micros(1_500)));
    assert_eq!(sim.simulation_time(), Some(Duration::from_micros(1_500)));
    let traced = |e: &Event| matches!(e, Event::Trace(t) if t.sim_us == Some(1_500));
    assert!(run.events.events.try_iter().any(|e| traced(&e)));
    assert!(sim.run_until(MS), "a time already reached");
    assert!(sim.run_until(3 * MS));
    let until: Vec<u64> = door.steps().iter().map(|s| s.until_ns).collect();
    assert_eq!(until, [1_002_000, 1_502_000, 2_502_000, 3_002_000]);
    sim.stop();
    assert!(!sim.run_until(4 * MS), "it does not run");
}

/// What a test changes counts from the time at which the Simulation stands.
#[test]
fn a_change_counts_from_where_it_stands() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], true) else {
        return;
    };
    let run = Run::start(&setup, held());
    let sim = &run.simulation;
    // BcmCommand every 50 ms, from 1 ms, and when LockRequest changes
    assert!(sim.run_until(60 * MS));
    sim.set(&[("LockRequest", 2)]).unwrap();
    assert_eq!(sim.set(&[("Nothing", 2)]).unwrap_err().0, "Nothing");
    assert!(sim.run_until(110 * MS));
    sim.silence("Bcm");
    assert!(sim.run_until(210 * MS));
    sim.resume("Bcm");
    assert!(sim.run_until(260 * MS));
    let got: Vec<(u64, u8)> = door
        .steps()
        .iter()
        .flat_map(|s| s.got.iter().map(|f| (s.from_ns / 1_000_000, f.2[0])))
        .collect();
    assert_eq!(got, [(1, 0), (51, 0), (60, 2), (101, 2), (251, 2)]);
}

#[test]
fn waiting_for_a_time_that_never_comes() {
    let tmp = TempDir::new();
    let mut n = 0;
    let door = StepEcu::new(tmp.path(), "door", move |_| {
        n += 1;
        if n == 3 {
            Act::End(Vec::new())
        } else {
            Act::Done(Vec::new())
        }
    });
    let bcm = StepEcu::new(tmp.path(), "bcm", |s| {
        if s.until_ns > 2_002_000 {
            std::thread::sleep(20 * SECOND); // as at a breakpoint
        }
        Act::Done(Vec::new())
    });
    let Some(ends) = setup(&[door.manifest(tmp.path(), "door", "Door")], false) else {
        return;
    };
    let run = Run::start(&ends, held());
    assert!(run.simulation.run_until(2 * MS));
    assert!(!run.simulation.run_until(5 * MS), "its last ECU ended");

    let hangs = setup(&[bcm.manifest(tmp.path(), "bcm", "Bcm")], false).unwrap();
    let run = Run::start(&hangs, held());
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| run.simulation.run_until(5 * MS));
        std::thread::sleep(100 * MS);
        run.simulation.stop();
        assert!(!waits.join().unwrap(), "it was stopped");
    });
    // the duration is the last time to run to
    let door = StepEcu::new(tmp.path(), "door2", quiet);
    let ends = setup(&[door.manifest(tmp.path(), "door2", "Door")], false).unwrap();
    let run = Run::start(
        &ends,
        SimulationTime {
            held: true,
            ..time(5 * MS)
        },
    );
    assert!(run.simulation.run_until(5 * MS));
    assert!(!run.simulation.run_until(6 * MS));
}

/// Two ECUs, of which `door` has a console: once it was started, a shell script
/// says its hello, runs `script`, and stays.
fn with_console(tmp: &TempDir, script: &str, act: impl FnMut(&common::FakeStep) -> Act + Send + 'static) -> Option<SimulationSetup> {
    let door = StepEcu::new(tmp.path(), "door", act);
    let manifest = door.manifest(tmp.path(), "door", "Door");
    let bcm = StepEcu::new(tmp.path(), "bcm", quiet).manifest(tmp.path(), "bcm", "Bcm");
    let mut hello = vec![0x00, 1];
    hello.extend(1u32.to_le_bytes());
    hello.extend([0; 12]); // at 0 of its clock, not asked for
    let wire: String = common::step_wire(&hello).iter().map(|b| format!("\\{b:03o}")).collect();
    let script = format!("printf '\\000{wire}' > {}; {script}; exec sleep 20", door.output.display());
    common::change_json(
        &manifest,
        serde_json::json!({"step": {"in": door.input, "out": door.output, "command": ["sh", "-c", script]}}),
    );
    setup(&[manifest, bcm], false)
}

const LINES: &str = "i=0; while [ $i -lt 300 ]; do echo line $i; i=$((i+1)); done";

/// Its listener takes 1 ms for each event; counts the console lines.
fn slow_listener(simulation: &Simulation) -> Arc<AtomicUsize> {
    let events = simulation.subscribe(4).events;
    let lines = Arc::new(AtomicUsize::new(0));
    let told = lines.clone();
    std::thread::spawn(move || {
        for event in events {
            if matches!(&*event, Event::Console { .. }) {
                told.fetch_add(1, Ordering::SeqCst);
            }
            std::thread::sleep(MS);
        }
    });
    lines
}

/// The clock is about to stand still, and still waits for the console.
#[test]
fn a_run_until_that_comes_before_it_stands_is_not_lost() {
    let tmp = TempDir::new();
    let Some(setup) = with_console(&tmp, LINES, quiet) else { return };
    let simulation = setup.create_with(5 * SECOND, held(), &[]).unwrap();
    let lines = slow_listener(&simulation);
    simulation.start().unwrap();
    std::thread::sleep(50 * MS);
    assert!(lines.load(Ordering::SeqCst) < 200, "it does not stand yet");
    assert!(simulation.run_until(2 * MS));
    assert_eq!(simulation.simulation_time(), Some(2 * MS));
}

#[test]
fn the_last_lines_of_an_ecu_that_ends_are_told() {
    let tmp = TempDir::new();
    let go = tmp.join("go");
    let script = format!("while [ ! -e {} ]; do sleep 0.01; done; {LINES}; exit 3", go.display());
    let Some(setup) = with_console(&tmp, &script, move |_| {
        std::fs::write(&go, "").unwrap();
        std::thread::sleep(100 * MS);
        Act::End(Vec::new())
    }) else {
        return;
    };
    let simulation = setup.create_with(5 * SECOND, held(), &[]).unwrap();
    let lines = slow_listener(&simulation);
    simulation.start().unwrap();
    assert!(simulation.run_until(5 * MS), "the other one goes on");
    assert!(lines.load(Ordering::SeqCst) > 290, "{lines:?}"); // the rest is in its channel
}

#[test]
fn run_until_makes_a_free_simulation_stand_and_the_latest_time_counts() {
    let tmp = TempDir::new();
    let door = StepEcu::new(tmp.path(), "door", quiet);
    let Some(setup) = setup(&[door.manifest(tmp.path(), "door", "Door")], false) else {
        return;
    };
    let run = Run::start(&setup, SimulationTime::default());
    let sim = &run.simulation;
    std::thread::sleep(50 * MS);
    assert!(sim.run_until(MS)); // long passed
    let stands = sim.simulation_time().unwrap();
    std::thread::sleep(20 * MS);
    assert_eq!(sim.simulation_time(), Some(stands));

    let (late, early) = (stands + SECOND, stands + 5 * MS);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| sim.run_until(late));
        while sim.simulation_time() == Some(stands) {}
        assert!(sim.run_until(early));
        assert!(first.join().unwrap());
    });
    assert_eq!(sim.simulation_time(), Some(late));
}
