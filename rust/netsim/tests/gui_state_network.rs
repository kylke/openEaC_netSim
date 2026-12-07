// SPDX-License-Identifier: Apache-2.0
//! The network in the GUI's state (docs/design/gui-server.md, `state()`): its
//! Frames sorted by bus, then id, whatever order the network declares them in.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{needs_openeac, network_star, write_manifest, TempDir};

#[test]
fn the_states_frames_are_sorted_by_bus_then_id() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let file = tmp.write(
        "net.star",
        &format!(
            r#"load("{}", "bus", "frame", "network", "signal")
def _f(name, bus, id, sender):
    return frame(name = name, bus = bus, id = id, sender = sender, send = "on_change", signals = [signal(name = name + "S", start_bit = 0, bits = 1)])
NET = network(language = 1, contributor = "oem", buses = [bus(name = "Body"), bus(name = "Chassis")], ecus = ["Door", "Bcm"], frames = [
    _f("Late", "Body", 0x300, "Door"),
    _f("Brake", "Chassis", 0x100, "Bcm"),
    _f("Early", "Body", 0x120, "Bcm"),
    _f("Mid", "Body", 0x200, "Door"),
])
"#,
            network_star(&openeac).display()
        ),
    );
    // The state shows a network once the setup has an ECU under test.
    let door = write_manifest(tmp.path(), &[("Body", "door.sock")], "Door", None, "door.ecu.json");
    let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args([
            "gui",
            "--manifest",
            door.to_str().unwrap(),
            "--network",
            file.to_str().unwrap(),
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
    let frames: Vec<(String, u64, String)> = state["network"]["frames"]
        .as_array()
        .unwrap_or_else(|| panic!("{state}"))
        .iter()
        .map(|f| {
            (
                f["bus"].as_str().unwrap().to_string(),
                f["id"].as_u64().unwrap(),
                f["name"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let expected = [
        ("Body", 0x120, "Early"),
        ("Body", 0x200, "Mid"),
        ("Body", 0x300, "Late"),
        ("Chassis", 0x100, "Brake"),
    ];
    assert_eq!(frames, expected.map(|(b, i, n)| (b.to_string(), i, n.to_string())));
}
