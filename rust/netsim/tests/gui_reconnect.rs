// SPDX-License-Identifier: Apache-2.0
//! `netsim gui`'s event stream to a browser that reconnects
//! (docs/design/gui-server.md, "The event stream", step 3): it gets the
//! `reset` of a Simulation started since its last event, and only then.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{door_star, needs_openeac, write_manifest, TempDir};
use serde_json::Value;

/// A `netsim gui` on a free port, stopped when dropped.
struct Gui {
    child: Child,
    port: u16,
    token: String,
}

impl Gui {
    fn start(args: &[&str]) -> Gui {
        let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
            .args(["gui", "--port", "0", "--no-browser"])
            .args(args)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stderr.take().unwrap()).read_line(&mut line).unwrap();
        let found = regex::Regex::new(r"^netsim: GUI at http://127\.0\.0\.1:(\d+)/#token=(\S+)\n$")
            .unwrap()
            .captures(&line)
            .map(|c| (c[1].parse::<u16>().unwrap(), c[2].to_string()));
        let Some((port, token)) = found else {
            let _ = child.kill();
            panic!("{line:?}");
        };
        Gui { child, port, token }
    }

    fn connect(&self) -> TcpStream {
        TcpStream::connect(("127.0.0.1", self.port)).unwrap()
    }

    /// The JSON answer of an API call that must succeed.
    fn call(&self, method: &str, path: &str, body: &str) -> Value {
        let mut connection = self.connect();
        write!(
            connection,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Netsim-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.port,
            self.token,
            body.len()
        )
        .unwrap();
        let mut text = String::new();
        connection.read_to_string(&mut text).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200"), "{method} {path}: {text}");
        serde_json::from_str(body).unwrap()
    }

    /// The Workspace's state once no Simulation runs any more.
    fn stopped_state(&self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let state = self.call("GET", "/api/state", "");
            if state["running"] == false {
                return state;
            }
            assert!(Instant::now() < deadline, "{state}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The events of the batches a browser that last saw `after` gets in its
    /// first half second, as (seq, type).
    fn events_after(&self, after: u64) -> Vec<(u64, String)> {
        let mut connection = self.connect();
        write!(
            connection,
            "GET /api/events?token={}&after={after} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
            self.token, self.port
        )
        .unwrap();
        connection.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 65536];
        while Instant::now() < deadline {
            match connection.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => bytes.extend_from_slice(&buffer[..n]),
                Err(_) => {} // the read timeout: look at the deadline again
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut events = Vec::new();
        let mut in_batch = false;
        for line in text.lines() {
            if let Some(name) = line.strip_prefix("event: ") {
                in_batch = name == "batch";
            } else if let (true, Some(data)) = (in_batch, line.strip_prefix("data: ")) {
                for e in serde_json::from_str::<Vec<Value>>(data).unwrap() {
                    events.push((e["seq"].as_u64().unwrap(), e["type"].as_str().unwrap().to_string()));
                }
            }
        }
        events
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn resets(events: &[(u64, String)]) -> Vec<u64> {
    events.iter().filter(|(_, kind)| kind == "reset").map(|(seq, _)| *seq).collect()
}

#[test]
fn a_reconnecting_browser_gets_the_reset_of_a_simulation_started_since_its_last_event_only() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    // No command: attached to, and its socket is not there, so the Simulation
    // ends at once; starting it is what makes the reset.
    let socket = tmp.join("none.sock");
    let manifest = write_manifest(
        tmp.path(),
        &[("Body", socket.to_str().unwrap())],
        "Door",
        Some((&door_star(&openeac), Some("DOOR"))),
        "door.ecu.json",
    );
    let gui = Gui::start(&["--manifest", manifest.to_str().unwrap(), "--connect-timeout", "0.2"]);
    gui.call("PUT", "/api/rest-of-bus", "{\"enabled\": false}");
    gui.call("PUT", "/api/simulation-time", "{\"enabled\": false}");
    let before = gui.call("GET", "/api/state", "")["seq"].as_u64().unwrap();
    assert!(before > 0, "the edit made a state event");
    gui.call("POST", "/api/start", "{}");
    let last = gui.stopped_state()["seq"].as_u64().unwrap();

    // It saw events before the start: it gets the reset first.
    let events = gui.events_after(before);
    let reset = resets(&events);
    assert_eq!(reset.len(), 1, "{events:?}");
    assert!(before < reset[0] && reset[0] < last, "{before} {reset:?} {last}");
    assert_eq!(events[0].1, "reset", "{events:?}");
    // It saw the reset itself, or events after it, or nothing yet: no reset.
    for after in [reset[0], last, 0] {
        let events = gui.events_after(after);
        assert_eq!(resets(&events), Vec::<u64>::new(), "after {after}: {events:?}");
    }
}
