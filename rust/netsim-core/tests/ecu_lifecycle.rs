// SPDX-License-Identifier: Apache-2.0
//! An Ecu's command over its life (docs/design/library-api.md, ECU): `poll()`
//! gives the exit status (negative: the signal), `terminate()` sends SIGTERM,
//! and `start()` fails when the command cannot run.

use std::time::{Duration, Instant};

use netsim_core::ecu::Ecu;

fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn poll_gives_the_exit_status_or_the_signal_and_terminate_sends_sigterm() {
    let exits = Ecu::new(["sh", "-c", "exit 3"]).start().unwrap();
    until("the command exits", || exits.poll().is_some());
    assert_eq!(exits.poll(), Some(3));
    let sleeps = Ecu::new(["sleep", "30"]).start().unwrap();
    assert_eq!(sleeps.poll(), None);
    sleeps.terminate();
    until("SIGTERM ends it", || sleeps.poll().is_some());
    assert_eq!(sleeps.poll(), Some(-15));
}

#[test]
fn poll_answers_while_stop_waits_for_the_command_to_end() {
    // ignores SIGTERM for 1 s, then ends
    let slow = Ecu::new(["sh", "-c", "trap '' TERM; echo ready; sleep 1"]).start().unwrap();
    slow.wait_console("ready", Duration::from_secs(10)).unwrap();
    let stopping = std::thread::spawn({
        let slow = slow.clone();
        move || slow.stop()
    });
    std::thread::sleep(Duration::from_millis(200));
    let asked = Instant::now();
    assert_eq!(slow.poll(), None);
    assert!(asked.elapsed() < Duration::from_millis(400), "poll() waited for stop()");
    stopping.join().unwrap();
    assert_eq!(slow.poll(), Some(0));
}

#[test]
fn a_command_that_is_not_there_does_not_start() {
    let error = Ecu::new(["./missing-run"]).start().err().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}
