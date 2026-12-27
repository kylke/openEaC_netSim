// SPDX-License-Identifier: Apache-2.0
//! Every Frame is printed (docs/user/cli.md, Output): the Simulation waits for
//! whatever reads stdout, however slow.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;

use common::{body_star, needs_openeac, Act, StepEcu, TempDir};

#[test]
fn the_simulation_waits_for_a_reader_that_falls_behind() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    // more than what is kept between the Simulation and its output: 65,536 events
    let door = StepEcu::new(tmp.path(), "door", |s| {
        let us = (s.until_ns / 1000) as u32 - 50;
        Act::Done(vec![(0, 0x120, vec![0; 8], us); 1000])
    });
    let manifest = door.manifest(tmp.path(), "door", "Door");
    let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args(["trace", "--duration", "0.1", "--network"])
        .arg(body_star(&openeac))
        .arg("--manifest")
        .arg(&manifest)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Nobody reads stdout yet: once the pipe is full, the Trace waits, then the Simulation.
    let mut steps = 0;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let now = door.steps().len();
        if now == steps && now > 0 {
            break;
        }
        steps = now;
    }
    assert!(steps < 100, "it did not wait");
    assert!(child.try_wait().unwrap().is_none());
    let mut printed = String::new();
    child.stdout.take().unwrap().read_to_string(&mut printed).unwrap();
    let mut err = String::new();
    child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0), "{err}");
    assert_eq!(printed.lines().count(), 100_000, "{err}");
    assert!(!err.contains("not printed"), "{err}");
}
