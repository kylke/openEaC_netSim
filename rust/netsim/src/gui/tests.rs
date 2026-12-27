// SPDX-License-Identifier: Apache-2.0
//! The GUI's server (adr/0003), through HTTP as the browser uses it, against a
//! fake ECU side: who may call, editing the Workspace, running it, the events.
//! Unit tests of the binary: they need its
//! modules. The two that run netsim itself are in tests/cli.rs.

#[path = "../../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{body_star, change_json, door_star, frame_bytes, hello, needs_openeac, write_manifest, Act, EcuSide, StepEcu, TempDir};
use netsim_core::simulation::{Event, SimulationSetup};
use serde_json::{json, Value};

use super::server::{listen, Files, Running};
use super::workspace::{Kind, Workspace, CONSOLE_LINES};

// --- An HTTP client, as http.client ----------------------------------------------

struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&self.body)))
    }
}

/// One connection, kept alive across requests.
struct Connection {
    port: u16,
    stream: TcpStream,
    reader: BufReader<TcpStream>,
}

impl Connection {
    fn new(port: u16) -> Connection {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        Connection {
            port,
            reader: BufReader::new(stream.try_clone().unwrap()),
            stream,
        }
    }

    /// Sends a request; `headers` override the Host this client sends.
    fn send(&mut self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) {
        let mut text = format!("{method} {path} HTTP/1.1\r\n");
        if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("host")) {
            text.push_str(&format!("Host: 127.0.0.1:{}\r\n", self.port));
        }
        for (name, value) in headers {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        if let Some(body) = body {
            text.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        text.push_str("\r\n");
        text.push_str(body.unwrap_or(""));
        self.stream.write_all(text.as_bytes()).unwrap();
    }

    fn read_head(&mut self) -> (u16, Vec<(String, String)>) {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        let status = line
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("a status line: {line:?}"));
        let mut headers = Vec::new();
        loop {
            line.clear();
            self.reader.read_line(&mut line).unwrap();
            let line = line.trim_end();
            if line.is_empty() {
                return (status, headers);
            }
            let (name, value) = line.split_once(':').unwrap();
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }

    fn read_response(&mut self) -> Response {
        let (status, headers) = self.read_head();
        let mut response = Response {
            status,
            headers,
            body: Vec::new(),
        };
        if response
            .header("transfer-encoding")
            .is_some_and(|v| v.eq_ignore_ascii_case("chunked"))
        {
            while let Some(chunk) = read_chunk(&mut self.reader) {
                response.body.extend(chunk);
            }
        } else if let Some(length) = response.header("content-length") {
            let mut body = vec![0; length.parse().unwrap()];
            self.reader.read_exact(&mut body).unwrap();
            response.body = body;
        } else {
            self.reader.read_to_end(&mut response.body).unwrap();
        }
        response
    }
}

/// A chunk of a chunked body; `None` at its end.
fn read_chunk(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let size = usize::from_str_radix(line.trim().split(';').next()?, 16).ok()?;
    let mut chunk = vec![0; size + 2]; // and its CRLF
    reader.read_exact(&mut chunk).ok()?;
    chunk.truncate(size);
    (size > 0).then_some(chunk)
}

struct Gui {
    port: u16,
    running: Option<Running>,
    workspace: Arc<Workspace>,
    _tmp: TempDir,
}

impl Gui {
    /// The server, with token "secret", on a front end of two files (the fixture `gui`).
    fn new() -> Gui {
        let tmp = TempDir::new();
        std::fs::create_dir_all(tmp.join("static/assets")).unwrap();
        tmp.write("static/index.html", "<!doctype html><title>netsim</title>");
        tmp.write("static/assets/app-1234.js", "console.log(1)");
        Gui::with(Files::Folder(tmp.join("static")), tmp)
    }

    /// To run ECUs on their Bus Channels.
    fn in_host_time() -> Gui {
        let gui = Gui::new();
        gui.ok("PUT", "/api/simulation-time", Some(json!({"enabled": false})));
        gui
    }

    /// With the kinds of outside connections `netsim gui` has.
    fn with(files: Files, tmp: TempDir) -> Gui {
        let kinds: Vec<Arc<dyn netsim_core::connection::ConnectionKind>> = vec![Arc::new(netsim_silkit::SilKit::new(None))];
        let workspace = Workspace::new(SimulationSetup::new(Vec::new()), None, Duration::from_secs(5), kinds);
        let running = listen(workspace.clone(), 0, Some("secret".into()), files).unwrap();
        Gui {
            port: running.port,
            running: Some(running),
            workspace,
            _tmp: tmp,
        }
    }

    fn request_with(&self, method: &str, path: &str, body: Option<Value>, token: Option<&str>, extra: &[(&str, &str)]) -> Response {
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if let Some(token) = token {
            headers.push(("X-Netsim-Token", token));
        }
        if body.is_some() {
            headers.push(("Content-Type", "application/json"));
        }
        for (name, value) in extra {
            headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            headers.push((name, value));
        }
        let body = body.map(|b| b.to_string());
        let mut connection = Connection::new(self.port);
        connection.send(method, path, &headers, body.as_deref());
        connection.read_response()
    }

    fn request(&self, method: &str, path: &str, body: Option<Value>) -> Response {
        self.request_with(method, path, body, Some("secret"), &[])
    }

    fn status(&self, method: &str, path: &str, body: Option<Value>) -> u16 {
        self.request(method, path, body).status
    }

    fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let response = self.request(method, path, body);
        assert_eq!(response.status, 200, "{}", String::from_utf8_lossy(&response.body));
        response.json()
    }

    fn events(&self, after: u64) -> Stream {
        Stream::new(self.port, after)
    }

    fn wait_until(&self, what: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let state = self.ok("GET", "/api/state", None);
            if what(&state) {
                return state;
            }
            assert!(Instant::now() < deadline, "{state}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        self.workspace.close();
        if let Some(running) = self.running.take() {
            running.close();
        }
    }
}

/// Reads the Server-Sent Events of /api/events on a thread.
struct Stream {
    events: Arc<Mutex<Vec<(String, Value)>>>,
    stream: TcpStream,
}

impl Stream {
    fn new(port: u16, after: u64) -> Stream {
        let mut connection = Connection::new(port);
        connection.send("GET", &format!("/api/events?token=secret&after={after}"), &[], None);
        let (status, headers) = connection.read_head();
        assert_eq!(status, 200);
        let chunked = headers
            .iter()
            .any(|(n, v)| n.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked"));
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        let stream = connection.stream.try_clone().unwrap();
        let mut reader = connection.reader;
        std::thread::spawn(move || {
            let mut pending = Vec::new();
            let (mut kind, mut data): (Option<String>, Option<Value>) = (None, None);
            loop {
                let more = if chunked {
                    read_chunk(&mut reader)
                } else {
                    let mut buf = vec![0; 65536];
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => None,
                        Ok(n) => Some(buf[..n].to_vec()),
                    }
                };
                let Some(more) = more else { return };
                pending.extend(more);
                while let Some(end) = pending.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = pending.drain(..=end).collect();
                    let line = String::from_utf8_lossy(&line[..end]).into_owned();
                    if let Some(k) = line.strip_prefix("event: ") {
                        kind = Some(k.to_string());
                    } else if let Some(d) = line.strip_prefix("data: ") {
                        data = serde_json::from_str(d).ok();
                    } else if line.is_empty() {
                        if let Some(k) = kind.take() {
                            seen.lock().unwrap().push((k, data.take().unwrap_or(Value::Null)));
                        }
                    }
                }
            }
        });
        Stream { events, stream }
    }

    fn events(&self) -> Vec<(String, Value)> {
        self.events.lock().unwrap().clone()
    }

    /// The Workspace events of every batch.
    fn all(&self) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|(k, _)| k == "batch")
            .flat_map(|(_, b)| b.as_array().cloned().unwrap_or_default())
            .collect()
    }

    fn wait(&self, condition: impl Fn(&Stream) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition(self) {
            assert!(Instant::now() < deadline, "{:?}", self.events());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn traces(&self) -> Vec<Value> {
        self.all().into_iter().filter(|e| e["type"] == "trace").collect()
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

fn path(p: &Path) -> String {
    p.display().to_string()
}

fn door_manifest(tmp: &TempDir, openeac: &Path, socket: &str) -> String {
    path(&write_manifest(
        tmp.path(),
        &[("Body", socket)],
        "Door",
        Some((&door_star(openeac), None)),
        "door.ecu.json",
    ))
}

fn side(tmp: &TempDir) -> EcuSide {
    EcuSide::new(tmp.join("can0.sock"))
}

// --- Who may call ----------------------------------------------------------------

#[test]
fn the_api_needs_the_token() {
    let gui = Gui::new();
    assert_eq!(gui.request_with("GET", "/api/state", None, None, &[]).status, 401);
    assert_eq!(gui.request_with("GET", "/api/state", None, Some("wrong"), &[]).status, 401);
    assert_eq!(gui.request_with("GET", "/api/state?token=secret", None, None, &[]).status, 200);
}

/// A page of another site (an Origin) or a name pointed at 127.0.0.1 (DNS
/// rebinding: another Host) gets nothing, not even the front end.
#[test]
fn another_host_or_origin_is_refused() {
    let gui = Gui::new();
    let secret = Some("secret");
    assert_eq!(
        gui.request_with("GET", "/api/state", None, secret, &[("Host", "evil.example:80")])
            .status,
        403
    );
    assert_eq!(gui.request_with("GET", "/", None, secret, &[("Host", "evil.example")]).status, 403);
    assert_eq!(
        gui.request_with("POST", "/api/start", Some(json!({})), secret, &[("Origin", "https://evil.example")])
            .status,
        403
    );
    let origin = format!("http://localhost:{}", gui.port);
    assert_eq!(
        gui.request_with("GET", "/api/state", None, secret, &[("Origin", &origin)]).status,
        200
    );
}

#[test]
fn a_body_must_be_json() {
    let gui = Gui::new();
    assert_eq!(
        gui.request_with("POST", "/api/ecus", None, Some("secret"), &[("Content-Type", "text/plain")])
            .status,
        415
    );
}

#[test]
fn the_server_url_carries_the_token_in_its_fragment() {
    let gui = Gui::new();
    assert_eq!(
        gui.running.as_ref().unwrap().url(),
        format!("http://127.0.0.1:{}/#token=secret", gui.port)
    );
}

// --- The front end ---------------------------------------------------------------

#[test]
fn the_front_end_is_served() {
    let gui = Gui::new();
    let page = gui.request_with("GET", "/", None, None, &[]);
    assert_eq!(page.status, 200);
    assert!(String::from_utf8_lossy(&page.body).contains("<title>netsim</title>"));
    let asset = gui.request_with("GET", "/assets/app-1234.js", None, None, &[]);
    assert_eq!(asset.status, 200);
    assert_eq!(asset.header("cache-control"), Some("public, max-age=31536000, immutable"));
    assert_eq!(page.header("cache-control"), Some("no-store"));
    assert_eq!(gui.request_with("GET", "/assets/none.js", None, None, &[]).status, 404);
    assert!([403, 404].contains(&gui.request_with("GET", "/../../etc/passwd", None, None, &[]).status));
}

#[test]
fn without_a_built_front_end_the_page_says_how_to_build_it() {
    let tmp = TempDir::new();
    let gui = Gui::with(Files::Folder(tmp.join("none")), tmp);
    let page = gui.request_with("GET", "/", None, None, &[]);
    assert_eq!(page.status, 200);
    assert!(String::from_utf8_lossy(&page.body).contains("npm ci --ignore-scripts &amp;&amp; npm run build"));
}

/// The front end gui/ builds, as netsim embeds it: its page and the assets it names.
#[test]
fn the_built_front_end_is_served() {
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../gui/dist/static/index.html");
    if !built.exists() && std::env::var_os("NETSIM_REQUIRE_GUI").is_none_or(|v| v.is_empty()) {
        eprintln!("skipped: the front end is not built (gui/: npm run build)");
        return;
    }
    let gui = Gui::with(Files::Embedded, TempDir::new());
    let page = gui.request_with("GET", "/", None, None, &[]);
    let text = String::from_utf8_lossy(&page.body).into_owned();
    assert_eq!(page.status, 200);
    assert!(text.contains("<title>netsim</title>") && !text.contains("npm run build"), "{text}");
    let assets: Vec<&str> = regex::Regex::new(r#"(?:src|href)="(/assets/[^"]+)""#)
        .unwrap()
        .captures_iter(&text)
        .map(|c| c.get(1).unwrap().as_str())
        .collect();
    assert!(!assets.is_empty());
    for asset in assets {
        assert_eq!(gui.request_with("GET", asset, None, None, &[]).status, 200, "{asset}");
    }
}

// --- Editing ---------------------------------------------------------------------

#[test]
fn adding_an_ecu_under_test_shows_its_network() {
    let Some(openeac) = needs_openeac() else { return };
    let (gui, tmp) = (Gui::in_host_time(), TempDir::new());
    let manifest = door_manifest(&tmp, &openeac, "door.sock");
    let state = gui.ok("GET", "/api/state", None);
    assert_eq!(state["setup"]["ecus"], json!([]));
    assert_eq!(
        state["problem"],
        "a Simulation needs at least one ECU under test, or an outside connection"
    );
    let state = gui.ok("POST", "/api/ecus", Some(json!({"manifest": manifest})));
    let ecu = &state["setup"]["ecus"][0];
    assert_eq!(
        (&ecu["application"], &ecu["ecu"], &ecu["buses"], &ecu["attach"]),
        (&json!("door"), &json!("Door"), &json!(["Body"]), &json!(false))
    );
    assert_eq!(state["problem"], Value::Null);
    assert_eq!(state["network"]["name"], "DOOR");
    let frame = json!({"bus": "Body", "id": 0x120, "name": "DoorStatus", "sender": "Door", "length": 8});
    assert!(state["network"]["frames"].as_array().unwrap().contains(&frame));
    let state = gui.ok(
        "PUT",
        "/api/network",
        Some(json!({"file": path(&body_star(&openeac)), "value": "BODY"})),
    );
    assert_eq!(state["network"]["name"], "BODY");
    let state = gui.ok("PATCH", "/api/ecus/0", Some(json!({"attach": true})));
    assert_eq!(state["setup"]["ecus"][0]["attach"], true);
    let refused = gui.request("POST", "/api/ecus", Some(json!({"manifest": manifest})));
    assert_eq!(refused.status, 400);
    assert!(refused.json()["error"].as_str().unwrap().contains("already under test"));
    assert_eq!(gui.ok("DELETE", "/api/ecus/0", None)["setup"]["ecus"], json!([]));
}

#[test]
fn a_bad_manifest_is_refused() {
    let (gui, tmp) = (Gui::new(), TempDir::new());
    let bad = tmp.write("bad.ecu.json", "{}");
    let response = gui.request("POST", "/api/ecus", Some(json!({"manifest": path(&bad)})));
    assert_eq!(response.status, 400);
    assert!(response.json()["error"].as_str().unwrap().contains("format None is not known"));
}

#[test]
fn an_edit_of_no_ecu_and_a_save_without_a_file_are_refused() {
    let gui = Gui::new();
    for (method, body) in [("DELETE", None), ("PATCH", Some(json!({"attach": true})))] {
        let response = gui.request(method, "/api/ecus/3", body);
        assert_eq!(response.status, 400);
        assert_eq!(response.json()["error"], "no ECU under test 3");
    }
    let response = gui.request("POST", "/api/save", Some(json!({})));
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "give the Simulation file to save to");
}

#[test]
fn save_then_open() {
    let Some(openeac) = needs_openeac() else { return };
    let (gui, tmp) = (Gui::new(), TempDir::new());
    let manifest = door_manifest(&tmp, &openeac, "door.sock");
    gui.ok("POST", "/api/ecus", Some(json!({"manifest": manifest})));
    let saved = path(&tmp.join("door.sim.json"));
    assert_eq!(gui.ok("POST", "/api/save", Some(json!({"path": saved})))["file"], json!(saved));
    gui.ok("DELETE", "/api/ecus/0", None);
    let state = gui.ok("POST", "/api/open", Some(json!({"path": saved})));
    assert_eq!(state["setup"]["ecus"][0]["manifest"], json!(manifest));
    assert_eq!(state["setup"]["ecus"].as_array().unwrap().len(), 1);
    assert_eq!(state["file"], json!(saved));
}

#[test]
fn browse_shows_folders_and_netsim_files() {
    let (gui, tmp) = (Gui::new(), TempDir::new());
    let files = tmp.join("files");
    std::fs::create_dir_all(files.join("sub")).unwrap();
    for name in ["door.ecu.json", "door.sim.json", "body.star", "notes.txt", ".hidden.ecu.json"] {
        std::fs::write(files.join(name), "").unwrap();
    }
    let listing = gui.ok("GET", &format!("/api/browse?path={}", path(&files)), None);
    assert_eq!(listing["path"], json!(path(&files)));
    assert_eq!(listing["parent"], json!(path(tmp.path())));
    let entries: Vec<(String, String)> = listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["name"].as_str().unwrap().into(), e["kind"].as_str().unwrap().into()))
        .collect();
    let expected = [
        ("sub", "folder"),
        ("body.star", "network"),
        ("door.ecu.json", "manifest"),
        ("door.sim.json", "simulation"),
    ];
    assert_eq!(entries, expected.map(|(n, k)| (n.to_string(), k.to_string())));
    assert_eq!(gui.status("GET", &format!("/api/browse?path={}/none", path(&files)), None), 400);
}

// --- Running ---------------------------------------------------------------------

#[test]
fn start_shows_the_trace_live_and_to_a_late_browser() {
    let Some(openeac) = needs_openeac() else { return };
    let (gui, tmp) = (Gui::in_host_time(), TempDir::new());
    let side = side(&tmp);
    gui.ok(
        "POST",
        "/api/ecus",
        Some(json!({"manifest": door_manifest(&tmp, &openeac, &path(&side.path))})),
    );
    let early = gui.events(0);
    early.wait(|s| s.events().first().is_some_and(|(k, _)| k == "state"));
    gui.ok("POST", "/api/start", None);
    side.send(&hello(2, 0));
    side.send(&frame_bytes(0x120, &[0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0], 100));
    early.wait(|s| s.traces().iter().any(|e| e["entry"]["name"] == "DoorStatus"));
    early.wait(|s| s.traces().iter().any(|e| e["entry"]["dir"] == "tx"));
    let states: Vec<Value> = early
        .all()
        .iter()
        .filter(|e| e["type"] == "state" && !e["state"]["simulation"].is_null())
        .map(|e| e["state"]["simulation"]["state"].clone())
        .collect();
    assert!(states.contains(&json!("running")), "{states:?}");
    let seqs: Vec<u64> = early.all().iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    let mut sorted = seqs.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(seqs, sorted);

    let late = gui.events(0); // a browser opened now gets the history
    late.wait(|s| s.traces().iter().any(|e| e["entry"]["name"] == "DoorStatus"));
    let (kind, state) = late.events()[0].clone();
    assert!(kind == "state" && state["running"] == true);

    let export = gui.request("GET", "/api/trace.jsonl", None);
    assert_eq!(export.status, 200);
    let first: Value = serde_json::from_str(String::from_utf8_lossy(&export.body).lines().next().unwrap()).unwrap();
    assert!(first["dir"] == "rx" || first["dir"] == "tx");

    let refused = gui.request("POST", "/api/ecus", Some(json!({"manifest": "x"})));
    assert_eq!(refused.status, 400);
    assert!(refused.json()["error"].as_str().unwrap().contains("stop the Simulation first"));
    gui.ok("POST", "/api/stop", None);
    early.wait(|s| s.all().iter().any(|e| e["type"] == "simulation" && e["state"] == "stopped"));
}

/// A GUI with an ECU that runs in simulation time, not started yet.
fn stepped(tmp: &TempDir, openeac: &Path, act: impl FnMut(&common::FakeStep) -> Act + Send + 'static) -> Gui {
    let manifest = StepEcu::new(tmp.path(), "door", act).manifest(tmp.path(), "door", "Door");
    change_json(&manifest, json!({"network": {"file": door_star(openeac)}}));
    let gui = Gui::new();
    gui.ok("POST", "/api/ecus", Some(json!({"manifest": path(&manifest)})));
    let state = gui.ok("GET", "/api/state", None);
    assert_eq!((&state["simulation_time"], &state["problem"]), (&json!(true), &Value::Null));
    gui
}

fn time_us(state: &Value) -> u64 {
    state["clock"]["time_us"].as_u64().unwrap_or(0)
}

#[test]
fn a_simulation_in_simulation_time_goes_at_real_time_until_told_otherwise() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let gui = stepped(&tmp, &openeac, |s| {
        let us = s.until_ns / 1000;
        let ten_ms = us % 10_000 == 2; // it joined at 2 us of its clock
        Act::Done(
            ten_ms
                .then(|| (0, 0x120, vec![2, 1, 0, 0, 0, 0, 0, 0], us as u32 - 50))
                .into_iter()
                .collect(),
        )
    });
    let browser = gui.events(0);
    let started = Instant::now();
    gui.ok("POST", "/api/start", None);
    let state = gui.wait_until(|s| time_us(s) > 500_000);
    assert!(u128::from(time_us(&state)) <= started.elapsed().as_micros(), "{state}");
    assert_eq!(state["pace"], "real_time");
    assert!(state["clock"]["speed"].as_f64().unwrap() < 1.3, "{state}");
    assert_eq!(gui.status("PUT", "/api/simulation-time", Some(json!({"enabled": false}))), 400); // it runs

    let state = gui.ok("PUT", "/api/pace", Some(json!({"pace": "fastest"})));
    let (host, from) = (Instant::now(), time_us(&state));
    let state = gui.wait_until(|s| time_us(s) > from + 2_000_000);
    assert!(
        u128::from(time_us(&state) - from) > host.elapsed().as_micros(),
        "faster than real time: {state}"
    );
    assert_eq!(gui.status("PUT", "/api/pace", Some(json!({"pace": "slow"}))), 400);

    gui.ok("POST", "/api/stop", None);
    let end = gui.wait_until(|s| s["running"] == false);
    assert_eq!(end["clock"]["speed"], Value::Null);
    browser.wait(|s| {
        s.all()
            .last()
            .is_some_and(|e| e["type"] == "state" && e["state"]["running"] == false)
    });
    // the change of pace is not in the Trace: every Frame is there, at its time
    let sent: Vec<u64> = browser
        .traces()
        .iter()
        .filter(|e| e["entry"]["dir"] == "rx")
        .map(|e| e["entry"]["sim_us"].as_u64().unwrap())
        .collect();
    assert!(sent.len() > 200);
    for (i, us) in sent.iter().enumerate() {
        assert_eq!(us / 10_000, i as u64, "{sent:?}");
    }
}

#[test]
fn an_ecu_without_a_step_cannot_run_in_simulation_time() {
    let Some(openeac) = needs_openeac() else { return };
    let (gui, tmp) = (Gui::new(), TempDir::new());
    gui.ok(
        "POST",
        "/api/ecus",
        Some(json!({"manifest": door_manifest(&tmp, &openeac, "none.sock")})),
    );
    let state = gui.ok("GET", "/api/state", None);
    assert_eq!(state["simulation_time"], true); // unless told otherwise
    assert!(
        state["problem"].as_str().unwrap().contains("its ECU Manifest has no `step`"),
        "{state}"
    );
    assert_eq!(state["network"]["name"], "DOOR"); // still shown
    assert_eq!(gui.status("POST", "/api/start", None), 400);
    let state = gui.ok("PUT", "/api/simulation-time", Some(json!({"enabled": false})));
    assert_eq!(state["problem"], Value::Null);
}

#[test]
fn the_browser_is_told_which_ecu_the_simulation_waits_for() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let (go_on, breakpoint) = std::sync::mpsc::channel::<()>();
    let gui = stepped(&tmp, &openeac, move |s| {
        if s.until_ns == 20_002_000 {
            let _ = breakpoint.recv();
        }
        Act::Done(Vec::new())
    });
    gui.ok("POST", "/api/start", None);
    let state = gui.wait_until(|s| s["clock"]["waits_for"] == "door");
    assert_eq!(time_us(&state), 19_000);
    go_on.send(()).unwrap();
    gui.wait_until(|s| s["clock"]["waits_for"].is_null() && time_us(s) > 20_000);
}

/// As fast as it can, the Simulation waits for a browser that reads, which so
/// misses nothing, and goes on without one that does not.
#[test]
fn a_browser_that_reads_misses_nothing_and_one_that_does_not_is_left_behind() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let gui = stepped(&tmp, &openeac, |s| {
        let us = (s.until_ns / 1000) as u32 - 50;
        Act::Done((0..500).map(|_| (0, 0x120, vec![2, 1, 0, 0, 0, 0, 0, 0], us)).collect())
    });
    gui.ok("PUT", "/api/pace", Some(json!({"pace": "fastest"})));
    let reads = gui.events(0);
    let mut stuck = Connection::new(gui.port);
    stuck.send("GET", "/api/events?token=secret", &[], None);
    reads.wait(|s| !s.events().is_empty());
    gui.ok("POST", "/api/start", None);

    let (mut at, mut since, mut stood) = (0, Instant::now(), Duration::ZERO);
    let deadline = Instant::now() + Duration::from_secs(20);
    // it stands still for the one that does not read, then goes on
    while stood < Duration::from_millis(700) || since.elapsed() > Duration::from_millis(300) {
        assert!(Instant::now() < deadline, "stood for {stood:?} at most");
        std::thread::sleep(Duration::from_millis(10));
        let now = time_us(&gui.ok("GET", "/api/state", None));
        if now != at {
            stood = stood.max(since.elapsed());
            (at, since) = (now, Instant::now());
        }
    }
    gui.ok("POST", "/api/stop", None);
    gui.wait_until(|s| s["running"] == false);
    let seqs: Vec<u64> = reads.all().iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert!(seqs.len() > 10_000 && seqs.windows(2).all(|w| w[1] == w[0] + 1), "{}", seqs.len());
    drop(stuck);
}

/// On a bus so busy that the Simulation is always ahead of its readers.
#[test]
fn a_stop_tells_the_last_step_whole() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let gui = stepped(&tmp, &openeac, |s| {
        let us = (s.until_ns / 1000) as u32 - 50;
        Act::Done((0..500).map(|_| (0, 0x120, vec![2, 1, 0, 0, 0, 0, 0, 0], us)).collect())
    });
    gui.ok("PUT", "/api/rest-of-bus", Some(json!({"enabled": false})));
    gui.ok("PUT", "/api/pace", Some(json!({"pace": "fastest"})));
    let browser = gui.events(0);
    gui.ok("POST", "/api/start", None);
    gui.wait_until(|s| time_us(s) > 30_000);
    gui.ok("POST", "/api/stop", None);
    gui.wait_until(|s| s["running"] == false);
    browser.wait(|s| {
        s.all()
            .last()
            .is_some_and(|e| e["type"] == "state" && e["state"]["running"] == false)
    });
    let lost: Vec<Value> = browser
        .all()
        .into_iter()
        .filter(|e| e["type"] == "note" && e["text"].as_str().unwrap().contains("were lost"))
        .collect();
    assert_eq!(lost, [Value::Null; 0]);
    assert_eq!(browser.traces().len() % 500, 0);
}

/// Of two threads that change the state, the later change is the later event.
#[test]
fn the_last_state_event_is_the_state() {
    let workspace = Workspace::new(SimulationSetup::new(Vec::new()), None, Duration::from_secs(5), Vec::new());
    for _ in 0..1000 {
        let listener = workspace.subscribe();
        std::thread::scope(|scope| {
            for pace in ["fastest", "real_time"].repeat(4) {
                let workspace = &workspace;
                scope.spawn(move || workspace.set_pace(pace).unwrap());
            }
        });
        let events = listener.take();
        let last: Value = serde_json::from_str(&events.last().unwrap().json).unwrap();
        let now: Value = serde_json::from_str(&workspace.state()).unwrap();
        assert_eq!(last["state"]["pace"], now["pace"]);
        workspace.unsubscribe(&listener);
    }
}

/// What starts it in simulation time is the command of its `step`.
#[test]
fn the_command_shown_is_the_one_that_would_start_the_ecu() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let gui = stepped(&tmp, &openeac, |_| Act::Done(Vec::new()));
    let command = |state: &Value| state["setup"]["ecus"][0]["command"].clone();
    let manifest = gui.ok("GET", "/api/state", None)["setup"]["ecus"][0]["manifest"].clone();
    let manifest = Path::new(manifest.as_str().unwrap());
    let mut step: Value = serde_json::from_str::<Value>(&std::fs::read_to_string(manifest).unwrap()).unwrap()["step"].clone();
    step["command"] = json!(["stepped"]);
    change_json(manifest, json!({"command": ["plain"], "step": step}));
    let state = gui.ok("GET", "/api/state", None);
    assert_eq!(command(&state), json!(["stepped"]), "{state}");
    let state = gui.ok("PUT", "/api/simulation-time", Some(json!({"enabled": false})));
    assert_eq!(command(&state), json!(["plain"]));
}

#[test]
fn a_reconnecting_browser_gets_only_what_it_missed() {
    let Some(openeac) = needs_openeac() else { return };
    let (gui, tmp) = (Gui::in_host_time(), TempDir::new());
    let side = side(&tmp);
    gui.ok(
        "POST",
        "/api/ecus",
        Some(json!({"manifest": door_manifest(&tmp, &openeac, &path(&side.path))})),
    );
    gui.ok("PUT", "/api/rest-of-bus", Some(json!({"enabled": false})));
    gui.ok("POST", "/api/start", None);
    side.send(&hello(2, 0));
    for i in 0..3 {
        side.send(&frame_bytes(0x120, &[0; 8], i));
    }
    let first = gui.events(0);
    first.wait(|s| s.traces().len() == 3);
    let seen = first.all().iter().map(|e| e["seq"].as_u64().unwrap()).max().unwrap();
    drop(first);
    side.send(&frame_bytes(0x120, &[0; 8], 99));
    let again = gui.events(seen);
    again.wait(|s| s.traces().iter().map(|e| e["entry"]["time_us"].clone()).collect::<Vec<_>>() == [json!(99)]);
}

/// The page shows the outside connections of a file, and saving keeps them. A
/// Simulation may have nothing else (adr/0006).
#[test]
fn a_file_with_only_an_outside_connection_opens_and_is_saved_whole() {
    let Some(openeac) = needs_openeac() else { return };
    let (gui, tmp) = (Gui::new(), TempDir::new());
    let file = json!({
        "format": "netsim-simulation/1",
        "network": {"file": body_star(&openeac)},
        "connections": [{"kind": "silkit", "buses": [{"bus": "Body", "name": "CAN1"}], "ecus": ["Bcm"], "name": "lab"}],
    });
    let path = tmp.write("shared.sim.json", &file.to_string());
    // it can run in simulation time, the default: SIL Kit has a clock to follow
    let state = gui.ok("POST", "/api/open", Some(json!({"path": path})));
    assert_eq!((&state["simulation_time"], &state["problem"]), (&json!(true), &json!(null)));
    assert_eq!(
        state["setup"]["connections"],
        json!([{"kind": "silkit", "buses": [{"bus": "Body", "name": "CAN1"}], "ecus": ["Bcm"]}])
    );
    let again = tmp.join("again.sim.json");
    gui.ok("POST", "/api/save", Some(json!({"path": again})));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&again).unwrap()).unwrap();
    assert_eq!(saved["connections"], file["connections"]);
    assert_eq!(saved["ecus"], json!([]));
}

#[test]
fn start_with_a_problem_says_it() {
    let gui = Gui::new();
    let response = gui.request("POST", "/api/start", Some(json!({})));
    assert_eq!(response.status, 400);
    assert!(response.json()["error"].as_str().unwrap().contains("at least one ECU under test"));
}

// --- What the review of #8 found -------------------------------------------------

#[test]
fn listeners_get_events_in_seq_order_from_several_threads() {
    let workspace = Workspace::new(SimulationSetup::new(Vec::new()), None, Duration::from_secs(5), Vec::new());
    let listener = workspace.subscribe();
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (ws, barrier) = (workspace.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..300 {
                    ws.emit(Kind::Note, None, r#"{"type": "note", "application": null, "text": "x"}"#);
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let seqs: Vec<u64> = listener.take().iter().map(|e| e.seq).collect();
    let mut sorted = seqs.clone();
    sorted.sort();
    assert_eq!(seqs, sorted);
    assert_eq!(seqs.len(), 2400);
}

/// The slow ECU of `stop_right_after_start_stops_the_simulation`, run by
/// its manifest: the test binary itself, so that the tests need no Python.
/// Writes its pid, waits 0.5 s before serving door.sock, sends its hello,
/// then waits 30 s. Ignored, and only acts next to its marker file.
#[test]
#[ignore]
fn slow_stand_in_ecu() {
    if !Path::new("slow.marker").exists() {
        return;
    }
    std::fs::write("pid", std::process::id().to_string()).unwrap();
    std::thread::sleep(Duration::from_millis(500)); // slow to serve its socket
    let server = std::os::unix::net::UnixListener::bind("door.sock").unwrap();
    let (mut client, _) = server.accept().unwrap();
    client.write_all(&hello(2, 0)).unwrap();
    std::thread::sleep(Duration::from_secs(30));
}

#[test]
fn stop_right_after_start_stops_the_simulation() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    tmp.write("slow.marker", "");
    let manifest = door_manifest(&tmp, &openeac, "door.sock");
    let me = path(&std::env::current_exe().unwrap());
    let command = [
        me.as_str(),
        "--exact",
        "gui::tests::slow_stand_in_ecu",
        "--ignored",
        "--test-threads=1",
    ];
    common::change_json(Path::new(&manifest), json!({ "command": command }));
    let workspace = Workspace::new(SimulationSetup::new(Vec::new()), None, Duration::from_secs(10), Vec::new());
    workspace.add_ecu(&manifest, false).unwrap();
    workspace.set_simulation_time(false).unwrap();
    workspace.start().unwrap();
    // a second click does not make a second Simulation
    assert!(workspace.start().unwrap_err().0.contains("already running"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(tmp.join("pid")).unwrap_or_default().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    workspace.stop();
    workspace.close();
    assert!(!workspace.running());
    let pid = std::fs::read_to_string(tmp.join("pid")).unwrap();
    assert!(!Path::new(&format!("/proc/{}", pid.trim())).exists(), "the ECU still runs");
}

#[test]
fn the_simulation_stops_once_no_ecu_under_test_runs() {
    let Some(openeac) = needs_openeac() else { return };
    let (gui, tmp) = (Gui::in_host_time(), TempDir::new());
    let side = side(&tmp);
    gui.ok(
        "POST",
        "/api/ecus",
        Some(json!({"manifest": door_manifest(&tmp, &openeac, &path(&side.path))})),
    );
    gui.ok("POST", "/api/start", None);
    side.send(&hello(2, 0));
    gui.wait_until(|s| s["simulation"]["state"] == "running");
    side.close();
    let state = gui.wait_until(|s| s["running"] == false);
    assert_eq!(state["simulation"]["state"], "stopped");
    assert_eq!(state["simulation"]["ecus"][0]["state"], "closed");
    gui.ok("PUT", "/api/rest-of-bus", Some(json!({"enabled": false}))); // editing works again
}

#[test]
fn a_reused_connection_survives_a_body_that_was_not_needed() {
    let gui = Gui::new();
    let mut connection = Connection::new(gui.port);
    let mut statuses = Vec::new();
    for (method, path, body, token) in [
        ("POST", "/api/stop", "{}", "secret"),              // a route that reads no body
        ("DELETE", "/api/ecus/0", r#"{"x": 1}"#, "secret"), // an error before the body is looked at
        ("POST", "/api/start", "{}", "wrong"),              // refused before the route
    ] {
        connection.send(
            method,
            path,
            &[("X-Netsim-Token", token), ("Content-Type", "application/json")],
            Some(body),
        );
        statuses.push(connection.read_response().status);
    }
    assert_eq!(statuses, [200, 400, 401]);
    connection.send("GET", "/api/state", &[("X-Netsim-Token", "secret")], None);
    assert_eq!(connection.read_response().status, 200);
}

#[test]
fn a_browser_back_after_a_restart_starts_its_trace_anew() {
    let Some(openeac) = needs_openeac() else { return };
    let (gui, tmp) = (Gui::in_host_time(), TempDir::new());
    let first_side = side(&tmp);
    gui.ok(
        "POST",
        "/api/ecus",
        Some(json!({"manifest": door_manifest(&tmp, &openeac, &path(&first_side.path))})),
    );
    gui.ok("PUT", "/api/rest-of-bus", Some(json!({"enabled": false})));
    gui.ok("POST", "/api/start", None);
    first_side.send(&hello(2, 0));
    first_side.send(&frame_bytes(0x120, &[0; 8], 1));
    let first = gui.events(0);
    first.wait(|s| !s.traces().is_empty());
    let seen = first.all().iter().map(|e| e["seq"].as_u64().unwrap()).max().unwrap();
    drop(first);
    gui.ok("POST", "/api/stop", None);
    gui.wait_until(|s| s["running"] == false);
    drop(first_side); // closes it and removes its socket
    let again_side = side(&tmp);
    gui.ok("POST", "/api/start", None);
    again_side.send(&hello(2, 0));
    again_side.send(&frame_bytes(0x120, &[0; 8], 2));
    let again = gui.events(seen);
    again.wait(|s| !s.traces().is_empty());
    let kinds: Vec<Value> = again.all().iter().map(|e| e["type"].clone()).collect();
    let at = |kind: &str| kinds.iter().position(|k| k == kind).unwrap();
    assert!(at("reset") < at("trace"));
    assert_eq!(
        again.traces().iter().map(|e| e["entry"]["time_us"].clone()).collect::<Vec<_>>(),
        [json!(2)]
    );
}

#[test]
fn malformed_requests_get_an_answer() {
    let gui = Gui::new();
    let mut connection = Connection::new(gui.port);
    let headers = [
        ("X-Netsim-Token", "secret"),
        ("Content-Type", "application/json"),
        ("Content-Length", "-1"),
    ];
    connection.send("POST", "/api/save", &headers, None);
    assert_eq!(connection.read_response().status, 400);
    assert_eq!(gui.status("POST", "/api/save", Some(json!({"path": 1}))), 400);
    assert_eq!(gui.status("PUT", "/api/network", Some(json!({"file": ["x"]}))), 400);
    assert_eq!(gui.status("GET", "/api/browse?path=%00", None), 400);
    assert_eq!(gui.request_with("GET", "/x%00y", None, None, &[]).status, 404);
}

#[test]
fn the_network_gives_the_units_of_its_signals() {
    let Some(openeac) = needs_openeac() else { return };
    let (gui, tmp) = (Gui::new(), TempDir::new());
    gui.ok(
        "POST",
        "/api/ecus",
        Some(json!({"manifest": door_manifest(&tmp, &openeac, "door.sock")})),
    );
    let units = &gui.ok("GET", "/api/state", None)["network"]["units"];
    assert_eq!(units["VehicleSpeed"], "km/h");
    assert_eq!(units["DoorTemp"], "degC");
    assert!(units.get("DoorOpen").is_none());
}

/// It sends the Last-Event-ID of a netsim that went further than this one.
#[test]
fn a_browser_back_from_another_netsim_is_reset_first() {
    let gui = Gui::new();
    let stream = gui.events(10_000);
    stream.wait(|s| s.events().len() >= 2);
    let events = stream.events();
    assert_eq!(events[0].0, "state");
    assert_eq!(events[1], ("batch".to_string(), json!([{"seq": 0, "type": "reset"}])));
}

/// Console lines are events of the history, as notes are (#15): a browser
/// gets every line it missed that netsim still keeps, and a "…" first when
/// some it missed are gone.
#[test]
fn a_reconnecting_browser_gets_the_console_lines_it_missed() {
    let workspace = Workspace::new(SimulationSetup::new(Vec::new()), None, Duration::from_secs(5), Vec::new());
    let console = |i: usize| {
        workspace.forward(&Event::Console {
            application: "door".into(),
            line: format!("line {i}"),
        });
    };
    let consoles = |seq: u64| -> Vec<Value> {
        workspace
            .history_since(seq)
            .iter()
            .map(|e| serde_json::from_str::<Value>(&e.json).unwrap())
            .filter(|e| e["type"] == "console")
            .collect()
    };
    let lines = |events: &[Value]| events.iter().map(|e| e["line"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let numbered = |range: std::ops::Range<usize>| range.map(|i| format!("line {i}")).collect::<Vec<_>>();
    (0..100).for_each(console);
    assert_eq!(lines(&consoles(20)), numbered(20..100)); // more than the old 50
    assert_eq!(lines(&consoles(0)), numbered(0..100));

    (100..CONSOLE_LINES + 100).for_each(console);
    let missed = consoles(50); // lines 50 to 99 are no longer kept
    assert_eq!(missed[0]["gap"], true);
    assert_eq!(missed.len(), CONSOLE_LINES); // the browser's bound keeps the gap
    assert_eq!(lines(&missed[1..]), numbered(101..CONSOLE_LINES + 100));
    assert_eq!(lines(&consoles(150)), numbered(150..CONSOLE_LINES + 100)); // nothing it missed is gone
}
