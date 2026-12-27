// SPDX-License-Identifier: Apache-2.0
//! The netsim command (docs/user/cli.md), run as a process, against fake ECUs;
//! `netsim gui` is in gui.rs.

#[path = "../../netsim-core/tests/common/mod.rs"]
mod common;

use common::{body_star, change_json, door_star, needs_openeac, write_manifest, Act, FakeStep, StepEcu, TempDir};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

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
    let chassis = write_manifest(tmp.path(), &["Chassis"], "Door", None, "chassis.ecu.json");
    let o = netsim(&[
        "trace",
        "--network",
        body.to_str().unwrap(),
        "--manifest",
        chassis.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("bus `Chassis` is not in network BODY"));
    let gateway = write_manifest(tmp.path(), &["Body"], "Gateway", None, "gateway.ecu.json");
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
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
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
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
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

/// Starts netsim; `finish` collects what it printed.
fn spawn(args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args(args)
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

/// What an ECU sends in a Step: (its id, its data, its time in us).
type Sent = Vec<(u32, Vec<u8>, u32)>;

/// The ECU Manifest of a fake Door, which ends in the Step where `sends` gives
/// `None`. It gets the Step's number, from 1: at the end of the first, it is at 1 ms.
fn door(tmp: &TempDir, mut sends: impl FnMut(u64) -> Option<Sent> + Send + 'static) -> (StepEcu, String) {
    let act = move |s: &FakeStep| match sends(s.until_ns / 1_000_000) {
        Some(frames) => Act::Done(frames.into_iter().map(|(id, data, us)| (0, id, data, us)).collect()),
        None => Act::End(Vec::new()),
    };
    let door = StepEcu::new(tmp.path(), "door", act);
    let manifest = path(&door.manifest(tmp.path(), "door", "Door")).to_string();
    (door, manifest)
}

/// The ids and data an ECU got.
fn got(ecu: &StepEcu) -> Vec<(u32, Vec<u8>)> {
    let frames = ecu.steps().into_iter().flat_map(|s| s.got);
    frames.map(|(_, id, data)| (id, data)).collect()
}

const STATUS: [u8; 8] = [0x02, 0x01, 0x23, 0x15, 0, 0, 0, 0];

fn jsonl(o: &Output) -> Vec<serde_json::Value> {
    stdout(o).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn the_network_comes_from_the_manifest() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let (_door, manifest) = door(&tmp, |_| Some(vec![]));
    let network = serde_json::json!({"file": door_star(&openeac), "value": "DOOR"});
    change_json(Path::new(&manifest), serde_json::json!({ "network": network }));
    let o = finish(spawn(&["rest-of-bus", "--manifest", &manifest, "--quiet", "--duration", "0.01"]));
    let err = stderr(&o);
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(err.contains("network DOOR: oem, door-supplier"), "{err}");
    assert!(err.contains("the manifest has no command: attaching"), "{err}");
}

#[test]
fn an_ecu_that_cannot_be_reached() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    let o = netsim(&[
        "trace",
        "--network",
        path(&body_star(&openeac)),
        "--manifest",
        path(&door),
        "--attach",
        "--connect-timeout",
        "0.1",
    ]);
    assert_eq!(o.status.code(), Some(1));
    let expected = "door: cannot reach it through its step pipes: no hello within 0.1 s";
    assert!(stderr(&o).contains(expected), "{}", stderr(&o));
}

/// A manifest of an earlier netsim is refused, with what to do.
#[test]
fn a_manifest_of_the_earlier_format() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    change_json(&door, serde_json::json!({"format": "netsim-ecu/1"}));
    let o = netsim(&["rest-of-bus", "--network", path(&body_star(&openeac)), "--manifest", path(&door)]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("write it as 'netsim-ecu/2'"), "{}", stderr(&o));
}

#[test]
fn a_manifest_is_required() {
    let Some(openeac) = needs_openeac() else { return };
    let o = netsim(&["trace", "--network", path(&body_star(&openeac))]);
    assert_eq!(o.status.code(), Some(2));
}

/// The manifest's command runs from its folder; the ECU's console goes to
/// stderr; netsim stops when the ECU exits.
#[test]
fn rest_of_bus_starts_the_ecu_from_its_manifest() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let ended = tmp.join("ended");
    let ecu = StepEcu::new(tmp.path(), "door", move |s| match s.until_ns {
        1_000_000 => Act::Done(vec![(0, 0x120, STATUS.to_vec(), 700)]),
        2_000_000 => {
            std::fs::write(&ended, "").unwrap();
            Act::End(Vec::new())
        }
        other => panic!("{other}"),
    });
    let script = "[ -e door.ecu.json ] && echo door ready; while [ ! -e ended ]; do sleep 0.01; done";
    let manifest = ecu.started_manifest(tmp.path(), "door", "Door", script);
    change_json(&manifest, serde_json::json!({"network": {"file": door_star(&openeac)}}));
    let o = finish(spawn(&["rest-of-bus", "--manifest", path(&manifest)]));
    let (out, err) = (stdout(&o), stderr(&o));
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(
        out.contains("sim        700 us  rx Body 0x120 DoorStatus  DoorOpen=closed"),
        "{out}"
    );
    assert!(out.contains(" tx Body 0x200 BcmCommand"), "{out}");
    assert!(err.contains("door| door ready"), "{err}");
    assert!(err.contains("door: step protocol version 1, CAN controllers 0"), "{err}");
    assert!(err.contains("door: exited with status 0"), "{err}");
}

#[test]
fn an_ecu_that_cannot_be_started() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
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
    let (_door, manifest) = door(&tmp, |step| match step {
        1 => Some(vec![(0x120, STATUS.to_vec(), 102)]),
        2 => Some(vec![
            (0x121, vec![0x00, 0x02], 1_102),
            (0x555, vec![0xab], 1_103),
            (0x120, vec![0x01], 1_104),
        ]),
        _ => None,
    });
    let network = body_star(&openeac);
    let o = finish(spawn(&["trace", "--network", path(&network), "--manifest", &manifest]));
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        stdout(&o).lines().collect::<Vec<_>>(),
        [
            "sim        100 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC",
            "sim       1100 us  rx Body 0x121 DoorWindow  WindowPos=512",
            "sim       1101 us  rx Body 0x555  ab  [unknown]",
            "sim       1102 us  rx Body 0x120 DoorStatus  DoorOpen=open DoorLocked=0 DoorAngle=0 DoorTemp=0 degC  [length 1, expected 8]",
        ]
    );
    let err = stderr(&o);
    assert!(err.contains("network BODY: oem"), "{err}");
    assert!(
        err.contains("door: joined at 0.000002 s of its clock: step protocol version 1"),
        "{err}"
    );
    assert!(err.contains("door: its step pipes closed"), "{err}");
}

#[test]
fn rest_of_bus_plays_the_bcm_and_traces_both_ways() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let (door, manifest) = door(&tmp, |step| match step {
        1 => Some(vec![
            (0x120, STATUS.to_vec(), 102),
            (0x200, vec![0; 4], 103), // the Bcm's Frame, from the ECU
        ]),
        230 => None,
        _ => Some(vec![]),
    });
    let network = door_star(&openeac);
    let args = ["rest-of-bus", "--network", path(&network), "--manifest", &manifest];
    let o = finish(spawn(&[&args[..], &["--format", "jsonl"]].concat()));
    assert_eq!(o.status.code(), Some(0));
    let sent = got(&door);
    assert!(sent.len() == 5 && sent.iter().all(|(id, _)| *id == 0x200), "{sent:?}"); // every 50 ms
    let entries = jsonl(&o);
    let rx: Vec<_> = entries.iter().filter(|e| e["dir"] == "rx").collect();
    let tx: Vec<_> = entries.iter().filter(|e| e["dir"] == "tx").collect();
    assert!(rx[0]["name"] == "DoorStatus" && rx[0]["time_us"] == 102 && rx[0]["sim_us"] == 100);
    assert!(rx[0]["problem"].is_null() && rx[0]["physical"]["DoorOpen"] == "closed" && rx[0]["signals"]["DoorAngle"] == 0x123);
    assert_eq!(rx[1]["problem"], "sent by Bcm in the network");
    assert!(tx.len() == 5 && tx.iter().all(|e| e["name"] == "BcmCommand" && e["time_us"].is_null()));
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
    let (door, manifest) = door(&tmp, |_| Some(vec![]));
    let network = door_star(&openeac);
    let args = ["rest-of-bus", "--network", path(&network), "--manifest", &manifest];
    let o = finish(spawn(&[&args[..], &["--quiet", "--duration", "0.12"]].concat()));
    assert_eq!(o.status.code(), Some(0));
    assert!(!got(&door).is_empty());
    assert_eq!(stdout(&o), "");
}

/// A fake Door of the version 9 of the step protocol.
fn door_of_another_version(tmp: &TempDir) -> String {
    let door = StepEcu::with_hello(tmp.path(), "door", 9, 1, 0, |_| Act::Done(Vec::new()));
    path(&door.manifest(tmp.path(), "door", "Door")).to_string()
}

#[test]
fn an_unknown_protocol_version_exits_3() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let manifest = door_of_another_version(&tmp);
    let network = body_star(&openeac);
    let o = finish(spawn(&["trace", "--network", path(&network), "--manifest", &manifest]));
    assert_eq!(o.status.code(), Some(3));
    assert!(stderr(&o).contains("step protocol version 9, this tool knows 1"), "{}", stderr(&o));
}

/// docs/user/cli.md, Exit status: "When several apply, 3 wins over 1": one
/// ECU under test cannot be started (1), the other speaks an unknown version (3).
#[test]
fn an_unknown_version_wins_over_an_ecu_that_cannot_be_started() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = door_of_another_version(&tmp);
    let bcm = write_manifest(tmp.path(), &["Body"], "Bcm", None, "bcm.ecu.json");
    change_json(&bcm, serde_json::json!({"application": "bcm", "command": ["./missing-run"]}));
    let network = body_star(&openeac);
    let ecus = ["--manifest", path(&bcm), "--manifest", &door];
    let o = finish(spawn(&[&["trace", "--network", path(&network)][..], &ecus].concat()));
    let err = stderr(&o);
    assert!(err.contains("bcm: cannot start: No such file or directory"), "{err}");
    assert!(err.contains("step protocol version 9, this tool knows 1"), "{err}");
    assert_eq!(o.status.code(), Some(3), "{err}");
}

#[test]
fn save_then_run_the_simulation() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let (door, manifest) = door(&tmp, |step| {
        Some(if step % 100 == 1 {
            vec![(0x120, STATUS.to_vec(), step as u32 * 1000 - 500)]
        } else {
            vec![]
        })
    });
    let saved = tmp.join("door.sim.json");
    let network = door_star(&openeac);
    let args = ["rest-of-bus", "--network", path(&network), "--manifest", &manifest];
    let o = finish(spawn(
        &[&args[..], &["--save", path(&saved), "--quiet", "--duration", "0.1"]].concat(),
    ));
    assert_eq!(o.status.code(), Some(0));
    let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    assert_eq!(file["ecus"], serde_json::json!([{"manifest": "door.ecu.json", "attach": false}]));
    assert!(stderr(&o).contains(&format!("saved the Simulation in {}", saved.display())));

    let before = got(&door).len();
    let o = finish(spawn(&["run", path(&saved), "--format", "jsonl", "--duration", "0.12"]));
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
    assert!(got(&door).len() > before);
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
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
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

/// SIGTERM while start() waits for an ECU that never runs (the timeout is 60 s)
/// stops netsim at once.
#[test]
fn sigterm_while_starting_stops_netsim() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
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

/// The library knows nothing of the GUI: no HTTP crate in netsim-core.
#[test]
fn the_library_never_imports_the_gui() {
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../netsim-core/Cargo.toml")).unwrap();
    let dependencies = manifest.split("[dependencies]").nth(1).unwrap().split("\n[").next().unwrap();
    for gui_crate in ["axum", "tokio", "hyper", "futures"] {
        assert!(!dependencies.contains(gui_crate), "netsim-core depends on {gui_crate}");
    }
}

/// Two runs print the same, whatever the computer does.
#[test]
fn two_runs_print_the_same_trace() {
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
fn a_step_size_is_a_whole_number_of_microseconds() {
    let o = netsim(&["rest-of-bus", "--manifest", "m", "--step-size", "0.0001"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("give a whole number of microseconds"), "{}", stderr(&o));
}

// `--connect-timeout S` that is not a number of seconds: refused before anything
// is started or served

fn refused(o: &Output) {
    assert_eq!(
        (o.status.code(), String::from_utf8_lossy(&o.stderr).as_ref()),
        (Some(2), "netsim: --connect-timeout must be a number of seconds\n")
    );
    assert!(o.stdout.is_empty());
}

#[test]
fn a_negative_or_endless_connect_timeout_is_refused() {
    for timeout in ["-1", "inf", "nan"] {
        let option = format!("--connect-timeout={timeout}");
        for command in ["trace", "rest-of-bus"] {
            refused(&netsim(&[command, "--manifest", "/nowhere/door.ecu.json", &option]));
        }
        refused(&netsim(&["gui", "--no-browser", "--port", "0", &option]));
    }
}

#[test]
fn a_connect_timeout_that_is_not_a_number_is_a_usage_error() {
    let o = netsim(&["trace", "--manifest", "/nowhere/door.ecu.json", "--connect-timeout", "soon"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--connect-timeout"));
}

// `--save`: `rest-of-bus` with the Rest of Bus, `trace` without it, each ECU's
// attach as given. It saves before the ECUs are reached

fn saved(command: &str, attach: bool) -> Option<serde_json::Value> {
    let openeac = needs_openeac()?;
    let tmp = TempDir::new();
    // No ECU has these pipes: the run cannot reach it, after saving.
    let door = write_manifest(tmp.path(), &["Body"], "Door", None, "door.ecu.json");
    let file = tmp.join("door.sim.json");
    let path = |p: &std::path::Path| p.to_str().unwrap().to_string();
    let mut args = vec![
        command.to_string(),
        "--network".into(),
        path(&door_star(&openeac)),
        "--manifest".into(),
        path(&door),
    ];
    if attach {
        args.push("--attach".into());
    }
    args.extend([
        "--connect-timeout".into(),
        "0.1".into(),
        "--quiet".into(),
        "--save".into(),
        path(&file),
    ]);
    let o = Command::new(env!("CARGO_BIN_EXE_netsim")).args(&args).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", String::from_utf8_lossy(&o.stderr));
    Some(serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap())
}

#[test]
fn rest_of_bus_saves_a_simulation_with_the_rest_of_bus() {
    let Some(file) = saved("rest-of-bus", true) else { return };
    assert_eq!(file["rest_of_bus"], true);
    assert_eq!(file["ecus"], serde_json::json!([{"manifest": "door.ecu.json", "attach": true}]));
}

#[test]
fn trace_saves_a_simulation_without_the_rest_of_bus() {
    let Some(file) = saved("trace", false) else { return };
    assert_eq!(file["rest_of_bus"], false);
    assert_eq!(file["ecus"], serde_json::json!([{"manifest": "door.ecu.json", "attach": false}]));
}

// Every Frame is printed: the Simulation waits for whatever reads stdout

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
