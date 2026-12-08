// SPDX-License-Identifier: Apache-2.0
//! An Ecu's command and channels over its life (docs/design/library-api.md,
//! ECU): `poll()` gives the exit status (negative: the signal), `terminate()`
//! sends SIGTERM, a failed `start()` stops what it started after the builder's
//! connect timeout, `on_sent` sees each frame sent, and `stop()` closes the
//! channels, ends the command and removes the socket files.

mod common;

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{hello, EcuSide, TempDir};
use netsim_core::ecu::Ecu;

const NO_CHANNELS: [(&str, &str); 0] = [];

fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
fn poll_gives_the_exit_status_or_the_signal_and_terminate_sends_sigterm() {
    let exits = Ecu::new(["sh", "-c", "exit 3"], NO_CHANNELS).spawn().unwrap();
    until("the command exits", || exits.poll().is_some());
    assert_eq!(exits.poll(), Some(3));
    let sleeps = Ecu::new(["sleep", "30"], NO_CHANNELS).spawn().unwrap();
    assert_eq!(sleeps.poll(), None);
    sleeps.terminate();
    until("SIGTERM ends it", || sleeps.poll().is_some());
    assert_eq!(sleeps.poll(), Some(-15));
}

#[test]
fn a_failed_start_stops_its_command_after_the_connect_timeout() {
    let dir = TempDir::new();
    let pid_file = dir.join("pid");
    let script = format!("echo $$ > {}; exec sleep 30", pid_file.display());
    let begin = Instant::now();
    let started = Ecu::new(["sh", "-c", script.as_str()], [("Body", dir.join("never.sock"))])
        .connect_timeout(Duration::from_millis(300))
        .start();
    assert!(started.is_err(), "nothing serves the socket");
    assert!(
        begin.elapsed() < Duration::from_secs(4),
        "the default 5 s was used: {:?}",
        begin.elapsed()
    );
    until("the command wrote its pid", || {
        std::fs::read_to_string(&pid_file).is_ok_and(|p| !p.trim().is_empty())
    });
    let pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_string();
    until("the command is stopped", || !alive(&pid));
}

#[test]
fn on_sent_sees_each_frame_and_stop_ends_everything() {
    let dir = TempDir::new();
    let socket = dir.join("can0.sock");
    let sent = Arc::new(Mutex::new(Vec::new()));
    let s = sent.clone();
    let ecu = Ecu::new(["sleep", "30"], [("Body", &socket)])
        .on_sent(move |bus, frame| s.lock().unwrap().push((bus.to_string(), frame.can_id)))
        .spawn()
        .unwrap();
    let side = EcuSide::new(socket.clone());
    let saying_hello = std::thread::spawn(move || {
        side.send(&hello(2, 0));
        side
    });
    ecu.connect().unwrap();
    let side = saying_hello.join().unwrap();
    ecu.channel("Body").unwrap().send(0x200, &[1], false).unwrap();
    assert_eq!(*sent.lock().unwrap(), [("Body".to_string(), 0x200)]);

    ecu.stop();
    assert!(side.wait_done(Duration::from_secs(5)), "the channel is still open");
    until("the command ends", || ecu.poll().is_some());
    assert!(!socket.exists(), "the socket file is left");
}
