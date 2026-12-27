// SPDX-License-Identifier: Apache-2.0
//! The netsim command, run as a process, against fake ECU sides.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{body_star, change_json, door_star, frame_bytes, hello, needs_openeac, write_manifest, Act, EcuSide, StepEcu, TempDir};

fn netsim(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_netsim")).args(args).output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).unwrap()
}

#[test]
fn show_text() {
    let Some(openeac) = needs_openeac() else { return };
    let o = netsim(&["show", "--network", door_star(&openeac).to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.starts_with("network DOOR  language 1  contributors: oem, door-supplier\n"));
    assert!(out.contains("  Door  oem  claimed by door-supplier\n"));
    assert!(out.contains("  Body 0x120 DoorStatus  8 bytes  sender Door  periodic 100 ms\n"));
    assert!(out.contains("  Body 0x121 DoorWindow  2 bytes  sender Door  on_change\n"));
    assert!(out.contains("-> Door (timeout 200 ms)"));
    assert!(out.contains("raw*0.01 km/h") && out.contains("values 0=closed 1=open") && out.contains("degC"));
    let lines: Vec<&str> = out.lines().collect();
    let status = lines
        .iter()
        .position(|l| *l == "  Body 0x120 DoorStatus  8 bytes  sender Door  periodic 100 ms")
        .unwrap();
    assert!(status < lines.iter().position(|l| l.contains("0x200")).unwrap());
}

#[test]
fn show_json() {
    let Some(openeac) = needs_openeac() else { return };
    let o = netsim(&[
        "show",
        "--network",
        body_star(&openeac).to_str().unwrap(),
        "--value",
        "BODY",
        "--format",
        "json",
    ]);
    assert_eq!(o.status.code(), Some(0));
    let out: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(out["name"], "BODY");
    assert_eq!(out["network"]["contributors"], serde_json::json!(["oem"]));
    let status = &out["network"]["frames"][0];
    assert_eq!(
        (&status["name"], &status["unset"], &status["origin"]),
        (&"DoorStatus".into(), &serde_json::json!(["length"]), &"oem".into())
    );
}

#[test]
fn a_network_that_does_not_load() {
    let tmp = TempDir::new();
    let broken = tmp.write("broken.star", "NET = network(\n");
    let o = netsim(&["show", "--network", broken.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("the network does not load"));
}

#[test]
fn show_needs_a_network() {
    let o = netsim(&["show"]);
    assert_eq!((o.status.code(), stderr(&o).as_str()), (Some(2), "netsim: show needs --network\n"));
}

#[test]
fn no_command_is_a_usage_error() {
    let o = netsim(&[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("netsim: error: the following arguments are required: COMMAND"));
}

#[test]
fn unknown_bus_and_ecu_are_usage_errors() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let body = body_star(&openeac);
    let chassis = write_manifest(tmp.path(), &[("Chassis", "/nowhere")], "Door", None, "chassis.ecu.json");
    let o = netsim(&[
        "trace",
        "--network",
        body.to_str().unwrap(),
        "--manifest",
        chassis.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("bus `Chassis` is not in network BODY"));
    let gateway = write_manifest(tmp.path(), &[("Body", "/nowhere")], "Gateway", None, "gateway.ecu.json");
    let o = netsim(&[
        "rest-of-bus",
        "--network",
        body.to_str().unwrap(),
        "--manifest",
        gateway.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("ECU `Gateway` is not in network BODY"));
}

#[test]
fn a_bad_manifest_is_a_usage_error() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let bad = tmp.write("bad.ecu.json", "{\"format\": \"netsim-ecu/9\"}");
    let o = netsim(&[
        "trace",
        "--network",
        body_star(&openeac).to_str().unwrap(),
        "--manifest",
        bad.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("format 'netsim-ecu/9' is not known"));
}

#[test]
fn an_ecu_under_test_twice() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &[("Body", "/nowhere")], "Door", None, "door.ecu.json");
    let door = door.to_str().unwrap();
    let o = netsim(&[
        "trace",
        "--network",
        body_star(&openeac).to_str().unwrap(),
        "--manifest",
        door,
        "--manifest",
        door,
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("ECU `Door` is under test twice"));
}

#[test]
fn value_needs_a_network() {
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &[("Body", "/nowhere")], "Door", None, "door.ecu.json");
    let o = netsim(&["trace", "--value", "BODY", "--manifest", door.to_str().unwrap()]);
    assert_eq!(
        (o.status.code(), stderr(&o).as_str()),
        (Some(2), "netsim: --value names a value of --network\n")
    );
}

// Running a Simulation

const SECOND: Duration = Duration::from_secs(1);

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Starts netsim in host time, with ECUs on Bus Channels; `finish` collects what it printed.
fn spawn(args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args(args)
        .arg("--host-time")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Waits for it to exit (at most 5 s).
fn finish(child: Child) -> Output {
    let pid = child.id();
    let (done, output) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(child.wait_with_output().unwrap());
    });
    output.recv_timeout(5 * SECOND).unwrap_or_else(|_| {
        let _ = Command::new("kill").args(["-KILL", &pid.to_string()]).status();
        panic!("netsim did not exit within 5 s")
    })
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn door_manifest(tmp: &TempDir, side: &EcuSide) -> String {
    path(&write_manifest(
        tmp.path(),
        &[("Body", path(&side.path))],
        "Door",
        None,
        "door.ecu.json",
    ))
    .to_string()
}

fn jsonl(o: &Output) -> Vec<serde_json::Value> {
    stdout(o).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn the_network_comes_from_the_manifest() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let door = write_manifest(
        tmp.path(),
        &[("Body", path(&side.path))],
        "Door",
        Some((&door_star(&openeac), Some("DOOR"))),
        "door.ecu.json",
    );
    let child = spawn(&["rest-of-bus", "--manifest", path(&door), "--quiet"]);
    side.send(&hello(2, 0));
    sleep_ms(120);
    side.close();
    let o = finish(child);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("network DOOR: oem, door-supplier"), "{err}");
    assert!(err.contains("the manifest has no command: attaching"), "{err}");
}

#[test]
fn a_channel_that_cannot_be_reached() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let none = tmp.join("none.sock");
    let door = write_manifest(tmp.path(), &[("Body", path(&none))], "Door", None, "door.ecu.json");
    let o = netsim(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        path(&door),
        "--attach",
        "--host-time",
        "--connect-timeout",
        "0.1",
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("cannot connect"), "{}", stderr(&o));
}

#[test]
fn a_manifest_is_required() {
    let Some(openeac) = needs_openeac() else { return };
    let o = netsim(&["trace", "--network", path(&body_star(&openeac))]);
    assert_eq!(o.status.code(), Some(2));
}

/// The stand-in ECU of `rest_of_bus_starts_the_ecu_from_its_manifest`: this
/// test binary, run by netsim from the manifest's folder. It serves
/// door.can0.sock, says it is ready, sends its hello and a DoorStatus, and
/// exits 0.3 s later. Ignored, and only acts next to its marker file.
#[test]
#[ignore]
fn stand_in_ecu() {
    if !Path::new("stand-in.marker").exists() {
        return;
    }
    let server = std::os::unix::net::UnixListener::bind("door.can0.sock").unwrap();
    let (mut client, _) = server.accept().unwrap();
    println!("\ndoor ready"); // on a line of its own: the test harness wrote part of one
    std::io::stdout().flush().unwrap();
    client
        .write_all(&[hello(2, 0), frame_bytes(0x120, &[0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0], 100_000)].concat())
        .unwrap();
    sleep_ms(300);
}

/// The manifest's command runs from its folder; the ECU's console goes to
/// stderr; netsim stops when the ECU exits.
#[test]
fn rest_of_bus_starts_the_ecu_from_its_manifest() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    tmp.write("stand-in.marker", "");
    let door = write_manifest(
        tmp.path(),
        &[("Body", "door.can0.sock")],
        "Door",
        Some((&door_star(&openeac), None)),
        "door.ecu.json",
    );
    let me = std::env::current_exe().unwrap();
    change_json(
        &door,
        serde_json::json!({"command": [path(&me), "--exact", "stand_in_ecu", "--ignored", "--nocapture", "--test-threads=1"]}),
    );
    let o = finish(spawn(&["rest-of-bus", "--manifest", path(&door), "--connect-timeout", "10"]));
    let (out, err) = (stdout(&o), stderr(&o));
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(
        out.contains("ecu     100000 us  rx Body 0x120 DoorStatus  DoorOpen=closed"),
        "{out}"
    );
    assert!(out.contains(" tx Body 0x200 BcmCommand"), "{out}");
    assert!(err.contains("door| door ready"), "{err}");
    assert!(err.contains("Bus Channel Body: controller 0, protocol version 2"), "{err}");
    assert!(!tmp.join("door.can0.sock").exists()); // removed when the ECU stops
}

#[test]
fn an_ecu_that_cannot_be_started() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &[("Body", "door.can0.sock")], "Door", None, "door.ecu.json");
    change_json(&door, serde_json::json!({"command": ["./missing-run"]}));
    let o = finish(spawn(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        path(&door),
    ]));
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("door: cannot start: No such file or directory"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn trace_decodes_what_the_ecu_sends() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let child = spawn(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        &door_manifest(&tmp, &side),
    ]);
    side.send(&hello(2, 0));
    side.send(&frame_bytes(0x120, &[0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0], 100_000));
    side.send(&frame_bytes(0x121, &[0x00, 0x02], 1_000_000));
    side.send(&frame_bytes(0x555, &[0xab], 1_000_001));
    side.send(&frame_bytes(0x120, &[0x01], 1_000_002));
    sleep_ms(200);
    side.close();
    let o = finish(child);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        stdout(&o).lines().collect::<Vec<_>>(),
        [
            "ecu     100000 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC",
            "ecu    1000000 us  rx Body 0x121 DoorWindow  WindowPos=512",
            "ecu    1000001 us  rx Body 0x555  ab  [unknown]",
            "ecu    1000002 us  rx Body 0x120 DoorStatus  DoorOpen=open DoorLocked=0 DoorAngle=0 DoorTemp=0 degC  [length 1, expected 8]",
        ]
    );
    let err = stderr(&o);
    assert!(err.contains("network BODY: oem"), "{err}");
    assert!(err.contains("Bus Channel Body: controller 0, protocol version 2"), "{err}");
    assert!(err.contains("Bus Channel Body closed"), "{err}");
}

#[test]
fn rest_of_bus_plays_the_bcm_and_traces_both_ways() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let child = spawn(&[
        "rest-of-bus",
        "--network",
        path(&door_star(&openeac)),
        "--manifest",
        &door_manifest(&tmp, &side),
        "--format",
        "jsonl",
    ]);
    side.send(&hello(2, 0));
    side.send(&frame_bytes(0x120, &[0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0], 100_000));
    side.send(&frame_bytes(0x200, &[0, 0, 0, 0], 100_001)); // the Bcm's Frame, from the ECU
    sleep_ms(230);
    side.close();
    let o = finish(child);
    assert_eq!(o.status.code(), Some(0));
    let sent = side.frames();
    assert!((4..=6).contains(&sent.len()) && sent.iter().all(|(id, _)| *id == 0x200), "{sent:?}");
    let entries = jsonl(&o);
    let rx: Vec<_> = entries.iter().filter(|e| e["dir"] == "rx").collect();
    let tx: Vec<_> = entries.iter().filter(|e| e["dir"] == "tx").collect();
    assert!(rx[0]["name"] == "DoorStatus" && rx[0]["time_us"] == 100_000 && rx[0]["problem"].is_null());
    assert!(rx[0]["physical"]["DoorOpen"] == "closed" && rx[0]["signals"]["DoorAngle"] == 0x123);
    assert_eq!(rx[1]["problem"], "sent by Bcm in the network");
    assert!(!tx.is_empty() && tx.iter().all(|e| e["name"] == "BcmCommand" && e["time_us"].is_null()));
    // VehicleSpeed is 0.0 (a factor of 0.01), as Python writes it
    assert_eq!(
        (
            tx[0]["physical"]["LockRequest"].as_f64(),
            tx[0]["physical"]["VehicleSpeed"].as_f64()
        ),
        (Some(0.0), Some(0.0))
    );
    assert_eq!(tx[0]["physical"].as_object().unwrap().len(), 2);
}

#[test]
fn rest_of_bus_quiet() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let child = spawn(&[
        "rest-of-bus",
        "--network",
        path(&door_star(&openeac)),
        "--manifest",
        &door_manifest(&tmp, &side),
        "--quiet",
    ]);
    side.send(&hello(2, 0));
    sleep_ms(120);
    side.close();
    let o = finish(child);
    assert_eq!(o.status.code(), Some(0));
    assert!(!side.frames().is_empty());
    assert_eq!(stdout(&o), "");
}

#[test]
fn an_unknown_protocol_version_exits_3() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let child = spawn(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        &door_manifest(&tmp, &side),
    ]);
    side.send(&hello(3, 0));
    let o = finish(child);
    assert_eq!(o.status.code(), Some(3));
    assert!(stderr(&o).contains("protocol version 3, this tool knows 1, 2"), "{}", stderr(&o));
}

/// docs/user/cli.md, Exit status: "When several apply, 3 wins over 1": one
/// ECU under test cannot be started (1), the other speaks an unknown version (3).
#[test]
fn an_unknown_version_wins_over_an_ecu_that_cannot_be_started() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let bcm = write_manifest(tmp.path(), &[("Body", "bcm.can0.sock")], "Bcm", None, "bcm.ecu.json");
    change_json(&bcm, serde_json::json!({"application": "bcm", "command": ["./missing-run"]}));
    let child = spawn(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        path(&bcm),
        "--manifest",
        &door_manifest(&tmp, &side),
    ]);
    side.send(&hello(3, 0));
    let o = finish(child);
    let err = stderr(&o);
    assert!(err.contains("bcm: cannot start: No such file or directory"), "{err}");
    assert!(err.contains("protocol version 3, this tool knows 1, 2"), "{err}");
    assert_eq!(o.status.code(), Some(3), "{err}");
}

/// Nothing within 1 s: netsim asks for a hello and says only what it knows (a
/// running ECU with nothing to send, or one slow to start).
#[test]
fn trace_of_a_silent_ecu_that_answers_the_hello_request() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let child = spawn(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        &door_manifest(&tmp, &side),
    ]);
    let deadline = Instant::now() + 5 * SECOND;
    while side.hello_requests() == 0 && Instant::now() < deadline {
        sleep_ms(20);
    }
    side.send(&hello(2, 0));
    sleep_ms(100);
    side.close();
    let o = finish(child);
    assert_eq!(o.status.code(), Some(0));
    let err = stderr(&o);
    assert!(
        err.contains("Bus Channel Body: nothing within 1 s, asked for a hello: controller 0, protocol version 2"),
        "{err}"
    );
}

#[test]
fn a_channel_closed_at_once_is_only_reported_closed() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let child = spawn(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        &door_manifest(&tmp, &side),
    ]);
    assert!(side.connected(5 * SECOND));
    side.close();
    let o = finish(child);
    assert_eq!(o.status.code(), Some(0));
    let err = stderr(&o);
    assert!(err.contains("Bus Channel Body closed"), "{err}");
    assert!(!err.contains("joined") && !err.contains("assuming"), "{err}");
}

#[test]
fn save_then_run_the_simulation() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let side = EcuSide::new(tmp.join("can0.sock"));
    let door = door_manifest(&tmp, &side);
    let saved = tmp.join("door.sim.json");
    let child = spawn(&[
        "rest-of-bus",
        "--network",
        path(&door_star(&openeac)),
        "--manifest",
        &door,
        "--save",
        path(&saved),
        "--quiet",
    ]);
    side.send(&hello(2, 0));
    sleep_ms(100);
    side.close();
    let o = finish(child);
    assert_eq!(o.status.code(), Some(0));
    let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    assert_eq!(file["ecus"], serde_json::json!([{"manifest": "door.ecu.json", "attach": false}]));
    assert!(stderr(&o).contains(&format!("saved the Simulation in {}", saved.display())));

    drop(side); // removes its socket
    let again = EcuSide::new(tmp.join("can0.sock"));
    let child = spawn(&["run", path(&saved), "--format", "jsonl"]);
    again.send(&hello(2, 0));
    again.send(&frame_bytes(0x120, &[0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0], 5));
    sleep_ms(120);
    again.close();
    let o = finish(child);
    assert_eq!(o.status.code(), Some(0));
    let mut kinds: Vec<(String, String)> = jsonl(&o)
        .iter()
        .map(|e| (e["dir"].as_str().unwrap().to_string(), e["name"].as_str().unwrap().to_string()))
        .collect();
    kinds.sort();
    kinds.dedup();
    assert_eq!(
        kinds,
        [
            ("rx".to_string(), "DoorStatus".to_string()),
            ("tx".to_string(), "BcmCommand".to_string())
        ]
    );
    assert!(!again.frames().is_empty());
}

#[test]
fn run_a_missing_simulation_file() {
    let tmp = TempDir::new();
    let o = netsim(&["run", path(&tmp.join("none.sim.json"))]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("No such file"), "{}", stderr(&o));
}

#[test]
fn save_writes_nothing_for_a_simulation_that_is_refused() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &[("Body", "/nowhere")], "Door", None, "door.ecu.json");
    let saved = tmp.join("door.sim.json");
    let o = netsim(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        path(&door),
        "--manifest",
        path(&door),
        "--save",
        path(&saved),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!saved.exists());
}

/// SIGTERM while start() waits for a socket that never appears (the timeout
/// is 60 s) stops netsim at once.
#[test]
fn sigterm_while_starting_stops_netsim() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let never = tmp.join("never.sock");
    let door = write_manifest(tmp.path(), &[("Body", path(&never))], "Door", None, "door.ecu.json");
    let child = spawn(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        path(&door),
        "--attach",
        "--connect-timeout",
        "60",
    ]);
    sleep_ms(1500);
    Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
    let o = finish(child);
    assert!(o.status.code().is_some(), "{:?}", o.status);
}

// --- netsim gui, as a process (the server's other tests are src/gui/tests.rs) -

#[test]
fn netsim_gui_prints_its_url_and_stops_on_sigterm() {
    use std::io::{BufRead, BufReader, Read};
    let tmp = TempDir::new();
    let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args(["gui", "--port", "0", "--no-browser"])
        .current_dir(tmp.path())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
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
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert_eq!(status.code(), Some(0));
            break;
        }
        assert!(Instant::now() < deadline, "netsim gui did not stop");
        sleep_ms(20);
    }
}

/// The library knows nothing of the GUI: no HTTP crate in netsim-core.
#[test]
fn the_library_never_imports_the_gui() {
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../netsim-core/Cargo.toml")).unwrap();
    let dependencies = manifest.split("[dependencies]").nth(1).unwrap().split("\n[").next().unwrap();
    for gui_crate in ["axum", "tokio", "hyper", "futures"] {
        assert!(!dependencies.contains(gui_crate), "netsim-core depends on {gui_crate}");
    }
}

/// Two runs in simulation time print the same, whatever the computer does.
#[test]
fn simulation_time_prints_the_same_trace_twice() {
    let Some(openeac) = needs_openeac() else { return };
    let run = || {
        let tmp = TempDir::new();
        let door = StepEcu::new(tmp.path(), "door", |s| {
            let sends = s.until_ns / 1_000_000 % 100 == 10;
            let us = (s.until_ns / 1000) as u32 - 300;
            Act::Done(if sends {
                vec![(0, 0x120, vec![2, 1, 0x23, 0x15, 0, 0, 0, 0], us)]
            } else {
                vec![]
            })
        });
        let manifest = door.manifest(tmp.path(), "door", "Door");
        let network = door_star(&openeac);
        let args = [
            "rest-of-bus",
            "--manifest",
            manifest.to_str().unwrap(),
            "--network",
            network.to_str().unwrap(),
        ];
        let time = ["--step-size", "0.5", "--duration", "0.12"];
        let o = netsim(&[&args[..], &time[..]].concat());
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(stderr(&o).contains("netsim: ran 0.120 s of simulation time in "), "{}", stderr(&o));
        assert_eq!(door.steps().len(), 240);
        stdout(&o)
    };
    let out = run();
    let lines: Vec<&str> = out.lines().map(|l| &l[..17]).collect();
    // 0.5 ms Steps: two of them end in the 10th and the 110th ms
    let times = [1_000, 9_700, 10_200, 51_000, 101_000, 109_700, 110_200];
    assert_eq!(lines, times.map(|t| format!("sim {t:>10} us")), "{out}");
    assert_eq!(run(), out);
}

#[test]
fn simulation_time_options_do_not_go_with_host_time() {
    for option in [&["--duration", "1"][..], &["--step-size", "1"], &["--real-time"]] {
        let o = netsim(&[&["rest-of-bus", "--manifest", "door.ecu.json", "--host-time"][..], option].concat());
        assert_eq!(o.status.code(), Some(2));
        assert!(stderr(&o).contains("--host-time"), "{}", stderr(&o));
    }
    let o = netsim(&["rest-of-bus", "--manifest", "m", "--step-size", "0.0001"]);
    assert!(stderr(&o).contains("give a whole number of microseconds"), "{}", stderr(&o));
}

/// Simulation time is the default (adr/0007): a manifest made for host time
/// only is refused, with what to add.
#[test]
fn an_ecu_manifest_without_a_step_is_refused_with_what_to_add() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &[("Body", "/nowhere")], "Door", None, "door.ecu.json");
    let o = netsim(&["rest-of-bus", "--network", path(&body_star(&openeac)), "--manifest", path(&door)]);
    assert_eq!(o.status.code(), Some(2));
    let expected = "door cannot run in simulation time: its ECU Manifest has no `step`. Add one, which says how to run it one \
                    Step at a time (spec/ecu-manifest.md, Simulation time), or run in host time";
    assert!(stderr(&o).contains(expected), "{}", stderr(&o));
}
