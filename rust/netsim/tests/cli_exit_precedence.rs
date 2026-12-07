// SPDX-License-Identifier: Apache-2.0
//! `netsim`'s exit status when several apply (docs/user/cli.md, Exit status):
//! an ECU under test that broke the protocol (3) wins over one that could not
//! be reached (1).

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{change_json, door_star, hello, needs_openeac, write_manifest, EcuSide, TempDir};

#[test]
fn a_protocol_failure_wins_over_one_that_could_not_be_reached() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door_side = EcuSide::new(tmp.join("door.sock"));
    let door = write_manifest(
        tmp.path(),
        &[("Body", door_side.path.to_str().unwrap())],
        "Door",
        None,
        "door.ecu.json",
    );
    let never = tmp.join("never.sock");
    let bcm = write_manifest(tmp.path(), &[("Body", never.to_str().unwrap())], "Bcm", None, "bcm.ecu.json");
    change_json(&bcm, serde_json::json!({"application": "bcm"}));
    let child = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args(["trace", "--network", door_star(&openeac).to_str().unwrap()])
        .args(["--manifest", door.to_str().unwrap(), "--manifest", bcm.to_str().unwrap()])
        .args(["--attach", "--connect-timeout", "0.5", "--quiet"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    door_side.send(&hello(3, 0)); // a version netsim does not know: exit status 3
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut child = child;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("netsim did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let o = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("protocol version 3"), "{err}");
    assert!(
        err.contains("bcm: Bus Channel Body: cannot connect"),
        "the Bcm could not be reached (exit status 1): {err}"
    );
    assert_eq!(o.status.code(), Some(3), "{err}");
}
