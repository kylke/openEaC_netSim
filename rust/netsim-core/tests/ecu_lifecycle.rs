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
fn a_command_that_is_not_there_does_not_start() {
    let error = Ecu::new(["./missing-run"]).start().err().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}
