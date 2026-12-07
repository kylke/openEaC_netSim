// SPDX-License-Identifier: Apache-2.0
//! `netsim gui SIMULATION --manifest FILE` (docs/user/cli.md): the manifests
//! are added after the Simulation file's ECUs, to be started (`gui` has no
//! `--attach`), and the file's ECUs keep their own attach.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{body_star, change_json, needs_openeac, write_manifest, TempDir};

#[test]
fn manifests_come_after_the_files_ecus_and_are_started() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &[("Body", "door.sock")], "Door", None, "door.ecu.json");
    change_json(&door, serde_json::json!({"command": ["true"]}));
    let bcm = write_manifest(tmp.path(), &[("Body", "bcm.sock")], "Bcm", None, "bcm.ecu.json");
    change_json(&bcm, serde_json::json!({"application": "bcm", "command": ["true"]}));
    let file = tmp.join("door.sim.json");
    let simulation = serde_json::json!({
        "format": "netsim-simulation/1",
        "network": {"file": body_star(&openeac).to_str().unwrap(), "value": "BODY"},
        "ecus": [{"manifest": "door.ecu.json", "attach": true}],
        "rest_of_bus": true,
    });
    std::fs::write(&file, simulation.to_string()).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args([
            "gui",
            file.to_str().unwrap(),
            "--manifest",
            bcm.to_str().unwrap(),
            "--port",
            "0",
            "--no-browser",
        ])
        .current_dir(tmp.path())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stderr.take().unwrap()).read_line(&mut line).unwrap();
    let found = regex::Regex::new(r"^netsim: GUI at http://127\.0\.0\.1:(\d+)/#token=(\S+)\n$")
        .unwrap()
        .captures(&line);
    let Some(found) = found else {
        let _ = child.kill();
        panic!("{line:?}");
    };
    let mut connection = std::net::TcpStream::connect(("127.0.0.1", found[1].parse::<u16>().unwrap())).unwrap();
    write!(
        connection,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Netsim-Token: {}\r\nConnection: close\r\n\r\n",
        &found[1], &found[2]
    )
    .unwrap();
    let mut answer = String::new();
    connection.read_to_string(&mut answer).unwrap();
    Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "netsim gui did not stop");
        std::thread::sleep(Duration::from_millis(20));
    }

    let body = answer.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or_else(|| panic!("{answer}"));
    let state: serde_json::Value = serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}"));
    let ecus: Vec<(String, bool)> = state["setup"]["ecus"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["ecu"].as_str().unwrap().to_string(), e["attach"].as_bool().unwrap()))
        .collect();
    assert_eq!(ecus, [("Door".to_string(), true), ("Bcm".to_string(), false)]);
}
