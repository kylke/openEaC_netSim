// SPDX-License-Identifier: Apache-2.0
//! `netsim gui`, run as a process: the command itself (docs/user/cli.md), and its
//! answers to a browser (docs/design/gui-server.md).

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{body_star, change_json, door_star, needs_openeac, network_star, write_manifest, TempDir};
use serde_json::{json, Value};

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
            .current_dir(std::env::temp_dir())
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

    /// Sends `head` (the request line and headers, without the empty line
    /// that ends them) and `body`; returns the answer once the server closed
    /// the connection, or after 5 s.
    fn raw(&self, head: &str, body: &str) -> Answer {
        let mut connection = self.connect();
        connection.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(connection, "{head}\r\nHost: 127.0.0.1:{}\r\n\r\n{body}", self.port).unwrap();
        let mut bytes = Vec::new();
        let closed = connection.read_to_end(&mut bytes).is_ok();
        Answer::parse(&String::from_utf8_lossy(&bytes), closed)
    }

    /// A request that closes its connection, with the token and a JSON body.
    fn request(&self, method: &str, path: &str, body: &str) -> Answer {
        let head = format!(
            "{method} {path} HTTP/1.1\r\nX-Netsim-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close",
            self.token,
            body.len()
        );
        self.raw(&head, body)
    }

    /// The JSON answer of an API call that must succeed.
    fn call(&self, method: &str, path: &str, body: &str) -> Value {
        let answer = self.request(method, path, body);
        assert_eq!(answer.status, 200, "{method} {path} {body}: {}", answer.body);
        answer.json()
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

struct Answer {
    status: u16,
    /// Header names in lowercase.
    headers: Vec<(String, String)>,
    body: String,
    /// The server closed the connection.
    closed: bool,
}

impl Answer {
    fn parse(text: &str, closed: bool) -> Answer {
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or_else(|| panic!("{text:?}"));
        let mut lines = head.split("\r\n");
        let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        let headers = lines
            .map(|l| l.split_once(':').unwrap())
            .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        Answer {
            status,
            headers,
            body: body.to_string(),
            closed,
        }
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// Content-Type, Content-Length (the body's) and nosniff, as every answer has.
    fn has_the_common_headers(&self) {
        assert!(self.header("content-type").is_some(), "{:?}", self.headers);
        assert_eq!(
            self.header("content-length"),
            Some(self.body.len().to_string().as_str()),
            "{:?}",
            self.headers
        );
        assert_eq!(self.header("x-content-type-options"), Some("nosniff"), "{:?}", self.headers);
    }
}

// The command

#[test]
fn it_prints_its_url_and_stops_on_sigterm() {
    let mut gui = Gui::start(&[]); // which reads the URL
    gui.call("GET", "/api/state", "");
    Command::new("kill").args(["-TERM", &gui.child.id().to_string()]).status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = gui.child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "netsim gui did not stop");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(0));
}

#[test]
fn a_port_already_in_use_is_a_usage_error() {
    let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args(["gui", "--port", &port.to_string(), "--no-browser"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // It must refuse at once; were it serving, it would wait for a signal.
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("netsim gui is serving on a port already in use");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let o = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.starts_with(&format!("netsim: cannot serve on 127.0.0.1:{port}: ")), "{err}");
    assert!(err.trim_end().ends_with("(choose another with --port)"), "{err}");
    drop(taken);
}

/// The manifests are added after the Simulation file's ECUs, to be started (`gui`
/// has no `--attach`), and the file's ECUs keep their own attach.
#[test]
fn manifests_come_after_the_files_ecus_and_are_started() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    change_json(&door, serde_json::json!({"command": ["true"]}));
    let bcm = write_manifest(tmp.path(), &["Body"], "Bcm", None, "bcm.ecu.json");
    change_json(&bcm, serde_json::json!({"application": "bcm", "command": ["true"]}));
    let file = tmp.join("door.sim.json");
    let simulation = serde_json::json!({
        "format": "netsim-simulation/1",
        "network": {"file": body_star(&openeac).to_str().unwrap(), "value": "BODY"},
        "ecus": [{"manifest": "door.ecu.json", "attach": true}],
        "rest_of_bus": true,
    });
    std::fs::write(&file, simulation.to_string()).unwrap();

    let gui = Gui::start(&[file.to_str().unwrap(), "--manifest", bcm.to_str().unwrap()]);
    let state = gui.call("GET", "/api/state", "");
    let ecus: Vec<(String, bool)> = state["setup"]["ecus"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["ecu"].as_str().unwrap().to_string(), e["attach"].as_bool().unwrap()))
        .collect();
    assert_eq!(ecus, [("Door".to_string(), true), ("Bcm".to_string(), false)]);
}

// Requests and answers

#[test]
fn a_method_other_than_get_or_head_outside_the_api_is_not_allowed() {
    let gui = Gui::start(&[]);
    for method in ["POST", "PUT", "DELETE", "PATCH"] {
        let answer = gui.request(method, "/", "{}");
        assert_eq!(answer.status, 405, "{method}: {}", answer.body);
        assert_eq!(answer.header("content-type"), Some("application/json"));
        assert!(answer.body.starts_with("{\"error\":"), "{}", answer.body);
        answer.has_the_common_headers();
    }
    assert_eq!(gui.raw("HEAD / HTTP/1.1\r\nConnection: close", "").status, 200);
}

#[test]
fn a_body_above_1_mib_is_refused_and_its_connection_closed() {
    let gui = Gui::start(&[]);
    // Only the head is sent: the answer must not wait for 1 MiB that never comes.
    let head = format!(
        "POST /api/save HTTP/1.1\r\nX-Netsim-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}",
        gui.token,
        1024 * 1024 + 1
    );
    let answer = gui.raw(&head, "");
    assert_eq!(answer.status, 413, "{}", answer.body);
    assert!(answer.closed, "the connection stays open");
    answer.has_the_common_headers();
}

#[test]
fn a_body_that_is_not_a_json_object_is_a_bad_request() {
    let gui = Gui::start(&[]);
    for body in ["[]", "1", "\"x\"", "{"] {
        let answer = gui.request("POST", "/api/save", body);
        assert_eq!(answer.status, 400, "{body}: {}", answer.body);
        assert!(answer.body.starts_with("{\"error\":"), "{}", answer.body);
        answer.has_the_common_headers();
    }
}

#[test]
fn an_empty_body_counts_as_an_empty_object() {
    let gui = Gui::start(&[]);
    let answer = gui.request("PUT", "/api/rest-of-bus", "");
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains("\"rest_of_bus\":false"), "{}", answer.body);
}

#[test]
fn every_answer_has_the_common_headers() {
    let gui = Gui::start(&[]);
    for (answer, status) in [
        (gui.request("GET", "/api/state", ""), 200),
        (gui.request("GET", "/api/nothing", ""), 404),
        (gui.raw("GET /api/state HTTP/1.1\r\nConnection: close", ""), 401),
        (gui.request("GET", "/no-such-file.js", ""), 404),
        (
            gui.raw("GET / HTTP/1.1\r\nOrigin: http://evil.example\r\nConnection: close", ""),
            403,
        ),
    ] {
        assert_eq!(answer.status, status, "{}", answer.body);
        answer.has_the_common_headers();
    }
}

#[test]
fn a_body_of_exactly_1_mib_is_read() {
    let gui = Gui::start(&[]);
    // Only a body above 1 MiB is refused: this one is read, and its JSON object taken.
    let object = "{\"enabled\": false}";
    let body = format!("{object}{}", " ".repeat(1024 * 1024 - object.len()));
    assert_eq!(body.len(), 1024 * 1024);
    let answer = gui.request("PUT", "/api/rest-of-bus", &body);
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains("\"rest_of_bus\":false"), "{}", answer.body);
}

#[test]
fn a_route_with_more_segments_is_not_found() {
    let gui = Gui::start(&[]);
    for method in ["PATCH", "DELETE"] {
        let answer = gui.request(method, "/api/ecus/0/attach", "{\"attach\": true}");
        assert_eq!(answer.status, 404, "{method}: {}", answer.body);
        answer.has_the_common_headers();
    }
    for (method, path) in [
        ("GET", "/api/state/more"),
        ("GET", "/api/browse/more"),
        ("PUT", "/api/rest-of-bus/more"),
        ("POST", "/api/stop/more"),
    ] {
        let answer = gui.request(method, path, "{}");
        assert_eq!(answer.status, 404, "{method} {path}: {}", answer.body);
    }
}

#[test]
fn booleans_are_taken_as_json_truthiness() {
    let gui = Gui::start(&[]);
    let cases = [
        (json!({"enabled": true}), true),
        (json!({"enabled": false}), false),
        (json!({"enabled": 0}), false),
        (json!({"enabled": 2}), true),
        (json!({"enabled": 0.0}), false),
        (json!({"enabled": 0.5}), true),
        (json!({"enabled": ""}), false),
        (json!({"enabled": "no"}), true),
        (json!({"enabled": []}), false),
        (json!({"enabled": [0]}), true),
        (json!({"enabled": {}}), false),
        (json!({"enabled": {"a": 0}}), true),
        (json!({"enabled": null}), false),
        (json!({}), false),
    ];
    for (body, expected) in cases {
        // From the other value each time, so that every answer shows a change.
        gui.request("PUT", "/api/rest-of-bus", &json!({"enabled": !expected}).to_string());
        let state = gui.call("PUT", "/api/rest-of-bus", &body.to_string());
        assert_eq!(state["setup"]["rest_of_bus"], json!(expected), "{body}: {state}");
    }
}

#[test]
fn browsing_refuses_a_path_with_a_nul_character() {
    let gui = Gui::start(&[]);
    let answer = gui.request("GET", "/api/browse?path=%2Ftmp%00x", "");
    assert_eq!((answer.status, answer.json()), (400, json!({"error": "bad path"})));
    assert_eq!(gui.request("GET", "/api/browse?path=%2Ftmp", "").status, 200);
}

// The state: its network's Frames sorted by bus, then id, whatever order the
// network declares them in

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
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    let gui = Gui::start(&["--manifest", door.to_str().unwrap(), "--network", file.to_str().unwrap()]);
    let state = gui.call("GET", "/api/state", "");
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

// The event stream

#[test]
fn the_event_stream_is_server_sent_events_not_cached_and_starts_with_the_state() {
    let gui = Gui::start(&[]);
    let mut connection = gui.connect();
    connection.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(
        connection,
        "GET /api/events?token={} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
        gui.token, gui.port
    )
    .unwrap();
    // The head and the first event, then no more: the stream does not end.
    let mut text = String::new();
    let mut buffer = [0u8; 4096];
    while !text.contains("\n\n") || !text.contains("data: ") {
        let n = connection.read(&mut buffer).expect("the head and the first event within 10 s");
        assert!(n > 0, "closed: {text}");
        text.push_str(&String::from_utf8_lossy(&buffer[..n]));
    }
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or_else(|| panic!("{text}"));
    let header = |name: &str| {
        head.lines().find_map(|l| {
            l.split_once(": ")
                .filter(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.to_string())
        })
    };
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(header("content-type").as_deref(), Some("text/event-stream"), "{head}");
    assert_eq!(header("cache-control").as_deref(), Some("no-store"), "{head}");
    assert_eq!(header("connection").as_deref(), Some("close"), "{head}");
    assert!(body.contains("event: state\n"), "{body}");
}

fn resets(events: &[(u64, String)]) -> Vec<u64> {
    events.iter().filter(|(_, kind)| kind == "reset").map(|(seq, _)| *seq).collect()
}

#[test]
fn a_reconnecting_browser_gets_the_reset_of_a_simulation_started_since_its_last_event_only() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    // No command: attached to, and its pipes are not there, so the Simulation
    // ends at once; starting it is what makes the reset.
    let manifest = write_manifest(
        tmp.path(),
        &["Body"],
        "Door",
        Some((&door_star(&openeac), Some("DOOR"))),
        "door.ecu.json",
    );
    let gui = Gui::start(&["--manifest", manifest.to_str().unwrap(), "--connect-timeout", "0.2"]);
    gui.call("PUT", "/api/rest-of-bus", "{\"enabled\": false}");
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
