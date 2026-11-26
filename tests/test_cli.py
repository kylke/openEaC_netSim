# SPDX-License-Identifier: Apache-2.0
"""The netsim command, run in-process against a fake ECU side."""
import json
import os
import sys
import threading
import time

import pytest

from conftest import BODY_STAR, DOOR_STAR, frame_bytes, hello, needs_openeac, write_manifest
from netsim.cli import main

pytestmark = needs_openeac


def run_in_thread(argv):
    result = {}
    thread = threading.Thread(target=lambda: result.setdefault("code", main(argv)), daemon=True)
    thread.start()
    return thread, result


def test_show_text(capsys):
    assert main(["show", "--network", DOOR_STAR]) == 0
    out = capsys.readouterr().out
    assert out.startswith("network DOOR  language 1  contributors: oem, door-supplier\n")
    assert "  Door  oem  claimed by door-supplier\n" in out
    assert "  Body 0x120 DoorStatus  8 bytes  sender Door  periodic 100 ms\n" in out
    assert "  Body 0x121 DoorWindow  2 bytes  sender Door  on_change\n" in out
    assert "-> Door (timeout 200 ms)" in out
    assert "raw*0.01 km/h" in out and "values 0=closed 1=open" in out and "degC" in out
    lines = out.splitlines()
    assert lines.index("  Body 0x120 DoorStatus  8 bytes  sender Door  periodic 100 ms") < [
        i for i, line in enumerate(lines) if "0x200" in line
    ][0]


def test_show_json(capsys):
    assert main(["show", "--network", BODY_STAR, "--value", "BODY", "--format", "json"]) == 0
    out = json.loads(capsys.readouterr().out)
    assert out["name"] == "BODY" and out["network"]["contributors"] == ["oem"]
    status = out["network"]["frames"][0]
    assert status["name"] == "DoorStatus" and status["unset"] == ["length"] and status["origin"] == "oem"


def test_a_network_that_does_not_load(tmp_path, capsys):
    broken = tmp_path / "broken.star"
    broken.write_text("NET = network(\n")
    assert main(["show", "--network", str(broken)]) == 2
    assert "the network does not load" in capsys.readouterr().err


def test_unknown_bus_and_ecu_are_usage_errors(tmp_path, capsys):
    chassis = write_manifest(tmp_path, {"Chassis": "/nowhere"}, name="chassis.ecu.json")
    assert main(["trace", "--network", BODY_STAR, "--manifest", chassis]) == 2
    assert "bus `Chassis` is not in network BODY" in capsys.readouterr().err
    gateway = write_manifest(tmp_path, {"Body": "/nowhere"}, ecu="Gateway", name="gateway.ecu.json")
    assert main(["rest-of-bus", "--network", BODY_STAR, "--manifest", gateway]) == 2
    assert "ECU `Gateway` is not in network BODY" in capsys.readouterr().err


def test_a_bad_manifest_is_a_usage_error(tmp_path, capsys):
    bad = tmp_path / "bad.ecu.json"
    bad.write_text('{"format": "netsim-ecu/9"}')
    assert main(["trace", "--network", BODY_STAR, "--manifest", str(bad)]) == 2
    assert "format 'netsim-ecu/9' is not known" in capsys.readouterr().err


def test_an_ecu_under_test_twice(tmp_path, capsys):
    door = write_manifest(tmp_path, {"Body": "/nowhere"})
    assert main(["trace", "--network", BODY_STAR, "--manifest", door, "--manifest", door]) == 2
    assert "ECU `Door` is under test twice" in capsys.readouterr().err


def test_the_network_comes_from_the_manifest(ecu_side, tmp_path, capsys):
    side = ecu_side()
    door = write_manifest(tmp_path, {"Body": side.path}, network=DOOR_STAR, value="DOOR")
    thread, result = run_in_thread(["rest-of-bus", "--manifest", door, "--quiet"])
    side.send(hello())
    time.sleep(0.12)
    side.close()
    thread.join(5)
    assert result["code"] == 0
    err = capsys.readouterr().err
    assert "network DOOR: oem, door-supplier" in err
    assert "the manifest has no command: attaching" in err


def test_no_network_at_all(tmp_path, capsys):
    door = write_manifest(tmp_path, {"Body": "/nowhere"})
    assert main(["trace", "--manifest", door]) == 2
    assert "no network" in capsys.readouterr().err


def test_a_channel_that_cannot_be_reached(tmp_path, capsys):
    door = write_manifest(tmp_path, {"Body": f"{tmp_path}/none.sock"})
    code = main(["trace", "--network", BODY_STAR, "--manifest", door, "--attach", "--connect-timeout", "0.1"])
    assert code == 1
    assert "cannot connect" in capsys.readouterr().err


def test_a_manifest_is_required():
    with pytest.raises(SystemExit) as exit:
        main(["trace", "--network", BODY_STAR])
    assert exit.value.code == 2


STAND_IN = """
import socket, sys, time
from netsim.channel import cobs_encode, frame_record
server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
server.bind(sys.argv[1])
server.listen(1)
client, _ = server.accept()
print("door ready", flush=True)
client.sendall(cobs_encode(bytes([0, 2, 0])) + cobs_encode(frame_record(0x120, bytes.fromhex("0201231500000000"), time_us=100000)))
time.sleep(0.3)
"""


def test_rest_of_bus_starts_the_ecu_from_its_manifest(tmp_path, capsys):
    """The manifest's command runs from its folder; the ECU's console goes to
    stderr; netsim stops when the ECU exits."""
    (tmp_path / "stand_in.py").write_text(STAND_IN)
    door = write_manifest(tmp_path, {"Body": "door.can0.sock"}, network=DOOR_STAR, command=[sys.executable, "stand_in.py", "door.can0.sock"])
    assert main(["rest-of-bus", "--manifest", door, "--connect-timeout", "10"]) == 0
    captured = capsys.readouterr()
    assert "ecu     100000 us  rx Body 0x120 DoorStatus  DoorOpen=closed" in captured.out
    assert " tx Body 0x200 BcmCommand" in captured.out
    assert "door| door ready" in captured.err
    assert "Bus Channel Body: controller 0, protocol version 2" in captured.err
    assert not (tmp_path / "door.can0.sock").exists()  # removed when the ECU stops


def test_an_ecu_that_cannot_be_started(tmp_path, capsys):
    door = write_manifest(tmp_path, {"Body": "door.can0.sock"}, command=["./missing-run"])
    assert main(["trace", "--network", BODY_STAR, "--manifest", door]) == 1
    assert "door: cannot start: No such file or directory" in capsys.readouterr().err


def test_trace_decodes_what_the_ecu_sends(ecu_side, tmp_path, capsys):
    side = ecu_side()
    thread, result = run_in_thread(["trace", "--network", BODY_STAR, "--manifest", write_manifest(tmp_path, {"Body": side.path})])
    side.send(hello())
    side.send(frame_bytes(0x120, bytes.fromhex("0201231500000000"), time_us=100000))
    side.send(frame_bytes(0x121, bytes.fromhex("0002"), time_us=1000000))
    side.send(frame_bytes(0x555, b"\xab", time_us=1000001))
    side.send(frame_bytes(0x120, b"\x01", time_us=1000002))
    time.sleep(0.2)
    side.close()
    thread.join(5)
    assert result["code"] == 0
    captured = capsys.readouterr()
    assert captured.out.splitlines() == [
        "ecu     100000 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC",
        "ecu    1000000 us  rx Body 0x121 DoorWindow  WindowPos=512",
        "ecu    1000001 us  rx Body 0x555  ab  [unknown]",
        "ecu    1000002 us  rx Body 0x120 DoorStatus  DoorOpen=open DoorLocked=0 DoorAngle=0 DoorTemp=0 degC  [length 1, expected 8]",
    ]
    assert "network BODY: oem" in captured.err
    assert "Bus Channel Body: controller 0, protocol version 2" in captured.err
    assert "Bus Channel Body closed" in captured.err


def test_rest_of_bus_plays_the_bcm_and_traces_both_ways(ecu_side, tmp_path, capsys):
    side = ecu_side()
    thread, result = run_in_thread(
        ["rest-of-bus", "--network", DOOR_STAR, "--manifest", write_manifest(tmp_path, {"Body": side.path}), "--format", "jsonl"]
    )
    side.send(hello())
    side.send(frame_bytes(0x120, bytes.fromhex("0201231500000000"), time_us=100000))
    side.send(frame_bytes(0x200, bytes.fromhex("00000000"), time_us=100001))  # the Bcm's Frame, from the ECU
    time.sleep(0.23)
    side.close()
    thread.join(5)
    assert result["code"] == 0
    sent = side.frames()
    assert 4 <= len(sent) <= 6 and {can_id for can_id, _ in sent} == {0x200}
    entries = [json.loads(line) for line in capsys.readouterr().out.splitlines()]
    rx = [e for e in entries if e["dir"] == "rx"]
    tx = [e for e in entries if e["dir"] == "tx"]
    assert rx[0]["name"] == "DoorStatus" and rx[0]["time_us"] == 100000 and rx[0]["problem"] is None
    assert rx[0]["physical"]["DoorOpen"] == "closed" and rx[0]["signals"]["DoorAngle"] == 0x123
    assert rx[1]["problem"] == "sent by Bcm in the network"
    assert tx and all(e["name"] == "BcmCommand" and e["time_us"] is None for e in tx)
    assert tx[0]["physical"] == {"LockRequest": 0, "VehicleSpeed": 0}


def test_rest_of_bus_quiet(ecu_side, tmp_path, capsys):
    side = ecu_side()
    thread, result = run_in_thread(["rest-of-bus", "--network", DOOR_STAR, "--manifest", write_manifest(tmp_path, {"Body": side.path}), "--quiet"])
    side.send(hello())
    time.sleep(0.12)
    side.close()
    thread.join(5)
    assert result["code"] == 0 and side.frames()
    assert capsys.readouterr().out == ""


def test_an_unknown_protocol_version_exits_3(ecu_side, tmp_path, capsys):
    side = ecu_side()
    thread, result = run_in_thread(["trace", "--network", BODY_STAR, "--manifest", write_manifest(tmp_path, {"Body": side.path})])
    side.send(hello(version=3))
    thread.join(5)
    assert result["code"] == 3
    assert "protocol version 3, this tool knows 1, 2" in capsys.readouterr().err


def test_trace_of_a_silent_ecu_that_answers_the_hello_request(ecu_side, tmp_path, capsys):
    """Nothing within 1 s: netsim asks for a hello and says only what it knows
    (a running ECU with nothing to send, or one slow to start)."""
    side = ecu_side()
    thread, result = run_in_thread(["trace", "--network", BODY_STAR, "--manifest", write_manifest(tmp_path, {"Body": side.path})])
    deadline = time.monotonic() + 5
    while side.hello_requests() == 0 and time.monotonic() < deadline:
        time.sleep(0.02)
    side.send(hello(controller=0))
    time.sleep(0.1)
    side.close()
    thread.join(5)
    assert result["code"] == 0
    assert "Bus Channel Body: nothing within 1 s, asked for a hello: controller 0, protocol version 2" in capsys.readouterr().err


def test_a_channel_closed_at_once_is_only_reported_closed(ecu_side, tmp_path, capsys):
    side = ecu_side()
    thread, result = run_in_thread(["trace", "--network", BODY_STAR, "--manifest", write_manifest(tmp_path, {"Body": side.path})])
    assert side.connected.wait(5)
    side.close()
    thread.join(5)
    assert result["code"] == 0
    err = capsys.readouterr().err
    assert "Bus Channel Body closed" in err
    assert "joined" not in err and "assuming" not in err


def test_save_then_run_the_simulation(ecu_side, tmp_path, capsys):
    side = ecu_side()
    door = write_manifest(tmp_path, {"Body": side.path})
    saved = tmp_path / "door.sim.json"
    thread, result = run_in_thread(["rest-of-bus", "--network", DOOR_STAR, "--manifest", door, "--save", str(saved), "--quiet"])
    side.send(hello())
    time.sleep(0.1)
    side.close()
    thread.join(5)
    assert result["code"] == 0
    assert json.loads(saved.read_text())["ecus"] == [{"manifest": "door.ecu.json", "attach": False}]
    assert f"saved the Simulation in {saved}" in capsys.readouterr().err

    os.unlink(side.path)
    again = ecu_side()
    thread, result = run_in_thread(["run", str(saved), "--format", "jsonl"])
    again.send(hello())
    again.send(frame_bytes(0x120, bytes.fromhex("0201231500000000"), time_us=5))
    time.sleep(0.12)
    again.close()
    thread.join(5)
    assert result["code"] == 0
    entries = [json.loads(line) for line in capsys.readouterr().out.splitlines()]
    assert {(e["dir"], e["name"]) for e in entries} == {("rx", "DoorStatus"), ("tx", "BcmCommand")}
    assert again.frames()


def test_run_a_missing_simulation_file(tmp_path, capsys):
    assert main(["run", str(tmp_path / "none.sim.json")]) == 2
    assert "No such file" in capsys.readouterr().err


def test_save_writes_nothing_for_a_simulation_that_is_refused(tmp_path, capsys):
    door = write_manifest(tmp_path, {"Body": "/nowhere"})
    saved = tmp_path / "door.sim.json"
    assert main(["trace", "--network", BODY_STAR, "--manifest", door, "--manifest", door, "--save", str(saved)]) == 2
    assert not saved.exists()


def test_sigterm_while_starting_stops_netsim(tmp_path):
    """The handler runs inside start(), on the main thread: it must not wait
    for start() to finish (the socket never appears, the timeout is 60 s)."""
    import signal
    import subprocess

    door = write_manifest(tmp_path, {"Body": str(tmp_path / "never.sock")})
    netsim = subprocess.Popen(
        [sys.executable, "-m", "netsim.cli", "trace", "--network", BODY_STAR, "--manifest", door, "--attach", "--connect-timeout", "60"],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    time.sleep(1.5)
    netsim.send_signal(signal.SIGTERM)
    try:
        netsim.wait(timeout=5)
    finally:
        netsim.kill()
    assert netsim.returncode is not None
