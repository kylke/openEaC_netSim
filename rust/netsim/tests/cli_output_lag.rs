// SPDX-License-Identifier: Apache-2.0
//! "Printing never slows the bus" (docs/user/cli.md, Output): when whatever
//! reads stdout falls behind by more than about 65,000 events, the later ones
//! are not printed until it catches up, and a note says how many were lost.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{body_star, frame_bytes, hello, needs_openeac, write_manifest, EcuSide, TempDir};

const FRAMES: usize = 100_000;

#[test]
fn a_reader_that_falls_behind_is_told_how_many_events_it_lost() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let door = write_manifest(tmp.path(), &[("Body", side.path.to_str().unwrap())], "Door", None, "door.ecu.json");
    let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args([
            "trace",
            "--host-time",
            "--network",
            body_star(&openeac).to_str().unwrap(),
            "--manifest",
            door.to_str().unwrap(),
            "--attach",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Nobody reads stdout yet: once the pipe is full, the Trace waits.
    let mut bytes = hello(2, 0);
    for i in 0..FRAMES {
        bytes.extend(frame_bytes(0x120, &[0; 8], i as u32));
    }
    side.send(&bytes);
    // netsim reads them all by then, even a debug build on a slow runner
    std::thread::sleep(Duration::from_secs(5));
    side.close();
    let mut stdout = child.stdout.take().unwrap();
    let mut printed = String::new();
    stdout.read_to_string(&mut printed).unwrap(); // catching up, to the end
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "netsim did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut err = String::new();
    child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
    let lost: usize = regex::Regex::new(r"netsim: the output could not keep up: (\d+) events were not printed")
        .unwrap()
        .captures(&err)
        .unwrap_or_else(|| panic!("no note of lost events: {err}"))[1]
        .parse()
        .unwrap();
    let lines = printed.lines().count();
    assert!(lost > 0 && lines < FRAMES, "{lost} lost, {lines} printed");
    // Every Frame is printed or counted as lost; the count may also hold a few
    // other events lost while the ECU ended (its state and notes).
    assert!((FRAMES..FRAMES + 20).contains(&(lines + lost)), "{lost} lost, {lines} printed");
}
