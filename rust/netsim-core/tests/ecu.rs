// SPDX-License-Identifier: Apache-2.0
//! The ECU runner (docs/design/library-api.md, ECU), on a stand-in ECU: its
//! console, where each line is read once, by wait_console() or drain_console()
//! (issue #2), and its command's life: `poll()` gives the exit status (negative:
//! the signal), `terminate()` sends SIGTERM.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use netsim_core::ecu::{ConsoleError, Ecu};

/// Prints "A 1", "B", "A 2", 50 ms apart, then sleeps.
fn stand_in() -> Ecu {
    let script = "for line in 'A 1' B 'A 2'; do echo \"$line\"; sleep 0.05; done; sleep 5";
    Ecu::new(["sh", "-c", script]).start().unwrap()
}

/// Waits until the stand-in printed `count` lines (read by the runner, not by
/// wait_console): no fixed sleep, a loaded machine starts slowly.
fn printed(ecu: &Ecu, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while ecu.console().len() < count {
        assert!(Instant::now() < deadline, "{:?}", ecu.console());
        std::thread::sleep(Duration::from_millis(10));
    }
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn a_line_printed_before_the_call_counts() {
    let ecu = stand_in();
    printed(&ecu, 3); // every line printed: the action's effect came before the wait
    assert_eq!(ecu.wait_console("^A", WAIT).unwrap(), "A 1");
    ecu.stop();
}

#[test]
fn each_line_is_read_once() {
    let ecu = stand_in();
    assert_eq!(ecu.wait_console("^A", WAIT).unwrap(), "A 1");
    assert_eq!(ecu.wait_console("^A", WAIT).unwrap(), "A 2"); // B, before it, is read too
    let error = ecu.wait_console("^B", Duration::from_millis(100)).unwrap_err();
    assert!(error.to_string().contains("no console line matching"), "{error}");
    assert_eq!(ecu.console(), ["A 1", "B", "A 2"]);
    ecu.stop();
}

#[test]
fn a_pattern_that_is_no_regular_expression_says_so_and_reads_no_line() {
    let ecu = stand_in();
    let started = Instant::now();
    let error = ecu.wait_console("(", WAIT).unwrap_err();
    assert!(matches!(error, ConsoleError::Pattern(_)));
    assert!(error.to_string().starts_with("bad console pattern: "), "{error}");
    assert!(started.elapsed() < WAIT);
    assert_eq!(ecu.wait_console("^A", WAIT).unwrap(), "A 1");
    ecu.stop();
}

#[test]
fn drain_ignores_older_lines() {
    let ecu = stand_in();
    printed(&ecu, 3);
    ecu.drain_console();
    assert!(ecu.wait_console("^A", Duration::from_millis(100)).is_err());
    ecu.stop();
}

#[test]
fn on_console_sees_each_line() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    let ecu = Ecu::new(["sh", "-c", "echo 'A 1'; echo B"])
        .on_console(move |line| s.lock().unwrap().push(line.to_string()))
        .start()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while (ecu.poll().is_none() || seen.lock().unwrap().len() < 2) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    ecu.stop();
    assert_eq!(*seen.lock().unwrap(), ["A 1", "B"]);
}

/// docs/design/library-api.md: dropping a started `Ecu` does what `stop()` does.
#[test]
fn dropping_the_ecu_stops_it() {
    let ecu = Ecu::new(["sleep", "30"]).start().unwrap();
    let process = std::path::PathBuf::from(format!("/proc/{}", ecu.pid()));
    drop(ecu);
    let deadline = Instant::now() + Duration::from_secs(10);
    while process.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!process.exists(), "the command still runs once the Ecu is dropped");
}

// Its console: waiting returns once the line is printed, not at the timeout's end

const LONG: Duration = Duration::from_secs(20);

#[test]
fn wait_console_returns_when_the_line_is_printed() {
    let ecu = Ecu::new(["sh", "-c", "sleep 0.2; echo ready; sleep 30"]).start().unwrap();
    let begin = Instant::now();
    assert_eq!(ecu.wait_console("^ready$", LONG).unwrap(), "ready");
    assert!(begin.elapsed() < LONG / 2, "returned after {:?}", begin.elapsed());
    ecu.stop();
}

// Its command's life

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
    // ignores SIGTERM for 3 s, then ends
    let slow = Ecu::new(["sh", "-c", "trap '' TERM; echo ready; sleep 3"]).start().unwrap();
    slow.wait_console("ready", Duration::from_secs(10)).unwrap();
    let stopping = std::thread::spawn({
        let slow = slow.clone();
        move || slow.stop()
    });
    std::thread::sleep(Duration::from_millis(200));
    let asked = Instant::now();
    assert_eq!(slow.poll(), None);
    assert!(asked.elapsed() < Duration::from_secs(1), "poll() waited for stop()");
    stopping.join().unwrap();
    assert_eq!(slow.poll(), Some(0));
}

#[test]
fn a_command_that_is_not_there_does_not_start() {
    let error = Ecu::new(["./missing-run"]).start().err().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}

/// As a container does that is still starting.
#[test]
fn a_command_that_loses_the_first_sigterm_is_stopped_too() {
    let script = "trap '' TERM; echo ready; sleep 0.2; trap - TERM; exec sleep 30";
    let ecu = Ecu::new(["sh", "-c", script]).start().unwrap();
    ecu.wait_console("ready", LONG).unwrap();
    let begin = Instant::now();
    ecu.stop();
    assert!(begin.elapsed() < Duration::from_secs(5), "stopped after {:?}", begin.elapsed());
    assert_eq!(ecu.poll(), Some(-15));
}

/// It is not told so often that it never gets to its end.
#[test]
fn a_command_can_clean_up_when_it_is_stopped() {
    let script = "trap 'sleep 0.3; echo cleaned; exit 0' TERM; echo ready; while :; do sleep 0.01; done";
    let ecu = Ecu::new(["sh", "-c", script]).start().unwrap();
    ecu.wait_console("ready", LONG).unwrap();
    ecu.stop();
    assert_eq!(ecu.poll(), Some(0));
    ecu.wait_console("cleaned", LONG).unwrap();
}

/// A library may open files that a command would inherit, as SIL Kit does.
#[test]
fn the_command_does_not_get_our_files() {
    use std::os::fd::AsRawFd;
    extern "C" {
        fn dup(fd: i32) -> i32;
    }
    let (ours, _theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    // SAFETY: dup(2) takes a plain integer. The copy, which a command would
    // inherit, stays open until the tests end.
    let inherited = unsafe { dup(ours.as_raw_fd()) };
    assert!(inherited > 2);
    let ecu = Ecu::new(["sh", "-c", "readlink /proc/$$/fd/*; echo end"]).start().unwrap();
    ecu.wait_console("^end$", LONG).unwrap();
    let files = ecu.console();
    assert!(files.len() > 3 && !files.iter().any(|f| f.starts_with("socket:")), "{files:?}");
    ecu.stop();
}
