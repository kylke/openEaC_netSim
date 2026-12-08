// SPDX-License-Identifier: Apache-2.0
//! The ECU runner's console, on a stand-in ECU (a shell printing lines): each
//! line is read once, by wait_console() or drain_console() (issue #2; ported
//! from tests/test_ecu.py).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use netsim_core::ecu::Ecu;

const NO_CHANNELS: [(&str, &str); 0] = [];

/// Prints "A 1", "B", "A 2", 50 ms apart, then sleeps.
fn stand_in() -> Ecu {
    let script = "for line in 'A 1' B 'A 2'; do echo \"$line\"; sleep 0.05; done; sleep 5";
    Ecu::new(["sh", "-c", script], NO_CHANNELS).start().unwrap()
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
    let ecu = Ecu::new(["sh", "-c", "echo 'A 1'; echo B"], NO_CHANNELS)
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

/// docs/design/library-api.md: dropping a started `Ecu` does what `stop()`
/// does: its command ends, and the files at its channels' paths are removed.
#[test]
fn dropping_the_ecu_stops_it() {
    let dir = std::env::temp_dir().join(format!("netsim-ecu-drop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("door.can0.sock");
    let ecu = Ecu::new(["sleep", "30"], [("Body", &socket)]).spawn().unwrap();
    std::fs::write(&socket, b"").unwrap(); // as the emulator would serve it
    let process = std::path::PathBuf::from(format!("/proc/{}", ecu.pid()));
    drop(ecu);
    let deadline = Instant::now() + Duration::from_secs(10);
    while process.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let (ended, removed) = (!process.exists(), !socket.exists());
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ended, "the command still runs once the Ecu is dropped");
    assert!(removed, "the file at the channel's path is still there");
}

/// Once `stop()` has run, dropping the `Ecu` does nothing more: a file that a
/// later ECU has served at the same path since is left alone.
#[test]
fn dropping_a_stopped_ecu_leaves_a_new_socket_alone() {
    let dir = std::env::temp_dir().join(format!("netsim-ecu-stopped-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("door.can0.sock");
    let ecu = Ecu::new(["sleep", "30"], [("Body", &socket)]).spawn().unwrap();
    ecu.stop();
    std::fs::write(&socket, b"").unwrap(); // the next ECU at the same path
    drop(ecu);
    let kept = socket.exists();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(kept, "the file of the next ECU was removed");
}
