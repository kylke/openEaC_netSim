# SPDX-License-Identifier: Apache-2.0
"""The Simulation core: its router per bus, the states of its ECUs under test,
its events, and the Simulation file (spec/simulation-file.md)."""
import json
import os
import sys
import threading
import time

import pytest

from conftest import BODY_STAR, DOOR_STAR, frame_bytes, hello, needs_openeac, write_manifest
from netsim import BusChannel, RestOfBus
from netsim.simulation import SetupEcu, SimulationError, SimulationSetup, load_setup


def until(condition, timeout=5):
    deadline = time.monotonic() + timeout
    while not condition():
        assert time.monotonic() < deadline, "timed out"
        time.sleep(0.01)


class Events:
    def __init__(self, simulation):
        self.all = []
        simulation.subscribe(self.all.append)

    def of(self, kind):
        return [e for e in self.all if e["type"] == kind]

    def trace(self):
        return [e["entry"] for e in self.of("trace")]

    def notes(self):
        return [e["text"] for e in self.of("note")]


def start(simulation, *sides):
    """Starts the Simulation while each fake ECU side sends its hello once connected."""
    thread = threading.Thread(target=simulation.start)
    thread.start()
    for side in sides:
        side.send(hello())
    thread.join(10)
    assert not thread.is_alive()


def door_and_bcm(tmp_path, ecu_side, rest_of_bus=True):
    door, bcm = ecu_side("door.sock"), ecu_side("bcm.sock")
    setup = SimulationSetup(
        (
            SetupEcu(write_manifest(tmp_path, {"Body": door.path}, ecu="Door", name="door.ecu.json")),
            SetupEcu(write_manifest(tmp_path, {"Body": bcm.path}, ecu="Bcm", name="bcm.ecu.json")),
        ),
        network_file=DOOR_STAR,
        rest_of_bus=rest_of_bus,
    )
    _rename(tmp_path / "bcm.ecu.json", application="bcm")
    return door, bcm, setup.create(connect_timeout=5)


def _rename(path, **fields):
    data = json.loads(path.read_text())
    path.write_text(json.dumps(data | fields))


@needs_openeac
def test_the_router_forwards_between_ecus_under_test(tmp_path, ecu_side):
    door, bcm, simulation = door_and_bcm(tmp_path, ecu_side)
    events = Events(simulation)
    start(simulation, door, bcm)
    try:
        assert [e.state for e in simulation.ecus] == ["running", "running"]
        assert simulation.rest is not None and simulation.rest.frames == []  # every ECU of DOOR is under test
        door.send(frame_bytes(0x120, bytes.fromhex("0201231500000000"), time_us=100))
        bcm.send(frame_bytes(0x200, bytes.fromhex("02341200"), time_us=200))
        until(lambda: bcm.frames() and door.frames())
        assert bcm.frames() == [(0x120, bytes.fromhex("0201231500000000"))]  # to the other one only
        assert door.frames() == [(0x200, bytes.fromhex("02341200"))]
        until(lambda: len(events.trace()) == 2)
        rx = sorted(events.trace(), key=lambda e: e["id"])
        assert [(e["dir"], e["ecu"], e["name"], e["problem"]) for e in rx] == [
            ("rx", "Door", "DoorStatus", None),
            ("rx", "Bcm", "BcmCommand", None),
        ]
    finally:
        simulation.stop()
    assert simulation.state == "stopped" and [e.state for e in simulation.ecus] == ["stopped", "stopped"]


@needs_openeac
def test_the_rest_of_bus_goes_to_every_ecu_under_test_on_its_bus_and_once_to_the_trace(tmp_path, ecu_side):
    """The Door and a second ECU under test (also on Body, playing nothing the
    network sends): the Bcm's Frames reach both, and the Trace once."""
    door, other = ecu_side("door.sock"), ecu_side("other.sock")
    body = SimulationSetup(
        (
            SetupEcu(write_manifest(tmp_path, {"Body": door.path}, ecu="Door", name="door.ecu.json")),
            SetupEcu(write_manifest(tmp_path, {"Body": other.path}, ecu="Door", name="other.ecu.json")),
        ),
        network_file=DOOR_STAR,
    )
    with pytest.raises(SimulationError, match="ECU `Door` is under test twice"):
        body.create()
    simulation = SimulationSetup(body.ecus[:1], network_file=DOOR_STAR).create(connect_timeout=5)
    events = Events(simulation)
    start(simulation, door)
    try:
        until(lambda: len(door.frames()) >= 2)
    finally:
        simulation.stop()
    tx = [e for e in events.trace() if e["dir"] == "tx"]
    assert len(tx) == len(door.frames()) and all(e["name"] == "BcmCommand" and e["ecu"] is None for e in tx)


@needs_openeac
def test_one_ecu_under_test_ending_leaves_the_others_running(tmp_path, ecu_side):
    door, bcm, simulation = door_and_bcm(tmp_path, ecu_side, rest_of_bus=False)
    events = Events(simulation)
    start(simulation, door, bcm)
    try:
        bcm.close()
        until(lambda: simulation.ecus[1].state == "closed")
        assert simulation.ecus[0].state == "running"
        assert not simulation.wait(0.1)  # the Door still runs
        door.send(frame_bytes(0x120, bytes(8)))  # forwarded to nobody: no error
        until(lambda: events.trace())
        door.close()
        assert simulation.wait(5)
    finally:
        simulation.stop()
    states = [(e["application"], e["state"]) for e in events.of("ecu")]
    assert ("bcm", "closed") in states and ("door", "closed") in states
    assert "bcm: Bus Channel Body closed: its Frames are no longer sent" in events.notes()  # no Rest of Bus to name
    assert "door: Bus Channel Body closed" in events.notes()  # the last one: nothing more to say


@needs_openeac
def test_an_ecu_under_test_that_ends_mid_run_falls_silent(tmp_path, ecu_side):
    """Its Frames stop, as on a real bus where it died: the Rest of Bus does
    not take it over (#10), and a note and its state say so."""
    door, bcm, simulation = door_and_bcm(tmp_path, ecu_side)  # with the Rest of Bus
    events = Events(simulation)
    start(simulation, door, bcm)
    try:
        assert [e.info()["frames_sent_by"] for e in simulation.ecus] == ["ecu", "ecu"]
        bcm.close()
        until(lambda: simulation.ecus[1].state == "closed")
        # nobody takes its Frames over: the Rest of Bus still leaves the Bcm out
        assert "Bcm" in simulation.rest.ecus and all(f["sender"] != "Bcm" for f in simulation.rest.frames)
        sent = len(door.frames())
        time.sleep(0.3)  # a BcmCommand would be due every 50 ms
        assert len(door.frames()) == sent
        assert [(e.info()["frames_sent_by"], e.info()["ended_mid_run"]) for e in simulation.ecus] == [("ecu", False), (None, True)]
        assert "bcm: Bus Channel Body closed: its Frames are no longer sent (the Rest of Bus does not take over an ECU under test that ends)" in events.notes()
    finally:
        simulation.stop()
    assert [e.info()["frames_sent_by"] for e in simulation.ecus] == [None, None]  # stopped: nothing sends


STAND_IN_DIES = "import sys; print('no socket for you', flush=True); sys.exit(4)"


@needs_openeac
def test_an_ecu_that_exits_before_serving_its_socket_fails_at_once(tmp_path):
    manifest = write_manifest(tmp_path, {"Body": "door.sock"}, command=[sys.executable, "-c", STAND_IN_DIES])
    simulation = SimulationSetup((SetupEcu(manifest),), network_file=DOOR_STAR).create(connect_timeout=30)
    events = Events(simulation)
    started = time.monotonic()
    simulation.start()
    try:
        assert time.monotonic() - started < 5  # not the 30 s connect timeout
        (door,) = simulation.ecus
        assert door.state == "failed" and door.failure == "start"
        assert "cannot connect to its Bus Channels" in door.reason and "ended before serving its socket" in door.reason
        assert simulation.wait(1)
    finally:
        simulation.stop()
    assert any(e["type"] == "console" and e["line"] == "no socket for you" for e in events.all)


@needs_openeac
def test_stop_aborts_a_start_waiting_for_a_socket(tmp_path):
    manifest = write_manifest(tmp_path, {"Body": str(tmp_path / "never.sock")})
    simulation = SimulationSetup((SetupEcu(manifest, attach=True),), network_file=DOOR_STAR).create(connect_timeout=30)
    thread = threading.Thread(target=simulation.start)
    thread.start()
    until(lambda: simulation.ecus[0].state == "starting")
    started = time.monotonic()
    simulation.stop()
    thread.join(5)
    assert not thread.is_alive() and time.monotonic() - started < 5
    assert simulation.state == "stopped"


@needs_openeac
def test_a_simulation_can_start_again(tmp_path, ecu_side):
    door = ecu_side("door.sock")
    simulation = SimulationSetup((SetupEcu(write_manifest(tmp_path, {"Body": door.path})),), network_file=DOOR_STAR).create(connect_timeout=5)
    start(simulation, door)
    with pytest.raises(SimulationError, match="is running"):
        simulation.start()
    simulation.stop()
    door.close()
    os.unlink(door.path)
    again = ecu_side("door.sock")  # the ECU started anew, on the same socket
    start(simulation, again)
    try:
        assert simulation.state == "running" and simulation.ecus[0].state == "running"
    finally:
        simulation.stop()


@needs_openeac
def test_the_info_of_a_simulation(tmp_path):
    manifest = write_manifest(tmp_path, {"Body": "door.sock"})
    simulation = SimulationSetup((SetupEcu(manifest),), network_file=BODY_STAR).create()
    info = simulation.info()
    assert info["state"] == "stopped" and info["network"]["name"] == "BODY" and info["rest_of_bus"]
    assert info["ecus"] == [
        {
            "application": "door",
            "ecu": "Door",
            "manifest": manifest,
            "attach": True,  # no command
            "buses": ["Body"],
            "state": "stopped",
            "reason": None,
            "failure": None,
            "frames_sent_by": None,
            "ended_mid_run": False,
        }
    ]


# The network of a Simulation


@needs_openeac
def test_the_network_comes_from_the_manifests_when_they_agree(tmp_path):
    a = write_manifest(tmp_path, {"Body": "a.sock"}, ecu="Door", network=DOOR_STAR, value="DOOR", name="a.ecu.json")
    b = write_manifest(tmp_path, {"Body": "b.sock"}, ecu="Bcm", network=DOOR_STAR, value="DOOR", name="b.ecu.json")
    _rename(tmp_path / "b.ecu.json", application="bcm")
    assert SimulationSetup((SetupEcu(a), SetupEcu(b))).create().network.name == "DOOR"


@needs_openeac
def test_manifests_naming_different_networks_need_the_simulations(tmp_path):
    a = write_manifest(tmp_path, {"Body": "a.sock"}, ecu="Door", network=DOOR_STAR, name="a.ecu.json")
    b = write_manifest(tmp_path, {"Body": "b.sock"}, ecu="Bcm", network=BODY_STAR, name="b.ecu.json")
    _rename(tmp_path / "b.ecu.json", application="bcm")
    with pytest.raises(SimulationError, match="name different networks"):
        SimulationSetup((SetupEcu(a), SetupEcu(b))).create()
    assert SimulationSetup((SetupEcu(a), SetupEcu(b)), network_file=BODY_STAR).create().network.name == "BODY"


def test_no_network_at_all(tmp_path):
    a = write_manifest(tmp_path, {"Body": "a.sock"})
    with pytest.raises(SimulationError, match="no network"):
        SimulationSetup((SetupEcu(a),)).create()


def test_a_network_file_that_is_missing(tmp_path):
    a = write_manifest(tmp_path, {"Body": "a.sock"}, network=tmp_path / "none.star")
    with pytest.raises(SimulationError, match="none.star: No such file"):
        SimulationSetup((SetupEcu(a),)).create()


# The Simulation file


def test_a_simulation_file_round_trips_with_relative_paths(tmp_path):
    (tmp_path / "ecus").mkdir()
    manifest = write_manifest(tmp_path / "ecus", {"Body": "door.sock"})
    setup = SimulationSetup((SetupEcu(manifest, attach=True),), network_file=str(tmp_path / "net" / "body.star"), network_value="BODY", rest_of_bus=False)
    path = tmp_path / "door.sim.json"
    setup.save(path)
    assert json.loads(path.read_text()) == {
        "format": "netsim-simulation/1",
        "network": {"file": "net/body.star", "value": "BODY"},
        "ecus": [{"manifest": "ecus/door.ecu.json", "attach": True}],
        "rest_of_bus": False,
    }
    assert load_setup(path) == setup


def test_only_format_and_ecus_are_required(tmp_path):
    path = tmp_path / "door.sim.json"
    path.write_text(json.dumps({"format": "netsim-simulation/1", "ecus": [{"manifest": "door.ecu.json"}]}))
    assert load_setup(path) == SimulationSetup((SetupEcu(str(tmp_path / "door.ecu.json")),))


@pytest.mark.parametrize(
    "data,message",
    [
        ({"format": "netsim-simulation/2", "ecus": []}, "format 'netsim-simulation/2' is not known"),
        ({"format": "netsim-simulation/1", "ecus": []}, "ecus must be a non-empty list"),
        ({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "speed": 2}, "unknown key 'speed'"),
        ({"format": "netsim-simulation/1", "ecus": [{"manifest": "a", "atach": True}]}, r"unknown ecus\[0\] key 'atach'"),
        ({"format": "netsim-simulation/1", "ecus": [{"manifest": "a", "attach": "yes"}]}, "attach must be true or false"),
        ({"format": "netsim-simulation/1", "ecus": [{}]}, "must be an object with a manifest"),
        ({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "network": {"value": "X"}}, "network must be an object with a file"),
        ({"format": "netsim-simulation/1", "ecus": [{"manifest": "a"}], "rest_of_bus": 1}, "rest_of_bus must be true or false"),
    ],
)
def test_refused(tmp_path, data, message):
    path = tmp_path / "bad.sim.json"
    path.write_text(json.dumps(data))
    with pytest.raises(SimulationError, match=message):
        load_setup(path)


# What the Simulation needs from the parts below it


@needs_openeac
def test_the_rest_of_bus_leaves_out_every_ecu_under_test(door_network):
    assert {f["sender"] for f in RestOfBus(door_network, "Door", {"Body": None}).frames} == {"Bcm"}
    assert RestOfBus(door_network, {"Door", "Bcm"}, {"Body": None}).frames == []


def test_a_listening_channel_keeps_no_frames(ecu_side):
    side = ecu_side()
    seen = []
    channel = BusChannel(side.path, on_received=seen.append, queue_received=False)
    side.send(hello() + frame_bytes(0x120, b"\x01"))
    until(lambda: seen)
    assert channel.receive(timeout=0.05) is None
    channel.close()


def test_connecting_gives_up_when_the_ecu_side_is_gone(tmp_path):
    started = time.monotonic()
    with pytest.raises(ConnectionError, match="ended before serving its socket"):
        BusChannel(str(tmp_path / "none.sock"), connect_timeout=30, alive=lambda: False)
    assert time.monotonic() - started < 1


def test_a_path_sharing_only_the_root_is_saved_absolute(tmp_path):
    setup = SimulationSetup((SetupEcu("/opt/ecus/door.ecu.json"),))
    path = tmp_path / "door.sim.json"
    setup.save(path)
    assert json.loads(path.read_text())["ecus"][0]["manifest"] == "/opt/ecus/door.ecu.json"
    assert load_setup(path) == setup


# What the review of #7 found


@needs_openeac
def test_an_ecu_that_does_not_read_delays_only_itself(tmp_path, ecu_side):
    """The Bcm accepts its connection, sends its hello, then never reads (paused
    in a debugger): the Door's Frames still reach the Trace."""
    import socket as sockets

    door = ecu_side("door.sock")
    stalled_path = str(tmp_path / "bcm.sock")
    server = sockets.socket(sockets.AF_UNIX, sockets.SOCK_STREAM)
    server.bind(stalled_path)
    server.listen(1)
    accepted = []

    def accept():
        client, _ = server.accept()
        client.setsockopt(sockets.SOL_SOCKET, sockets.SO_RCVBUF, 1024)
        client.sendall(hello())
        accepted.append(client)  # never read

    threading.Thread(target=accept, daemon=True).start()
    setup = SimulationSetup(
        (
            SetupEcu(write_manifest(tmp_path, {"Body": door.path}, ecu="Door", name="door.ecu.json")),
            SetupEcu(write_manifest(tmp_path, {"Body": stalled_path}, ecu="Bcm", name="bcm.ecu.json")),
        ),
        network_file=DOOR_STAR,
    )
    _rename(tmp_path / "bcm.ecu.json", application="bcm")
    simulation = setup.create(connect_timeout=5)
    events = Events(simulation)
    start(simulation, door)
    try:
        for i in range(3000):
            door.send(frame_bytes(0x120, bytes(8), time_us=i))
        until(lambda: len([e for e in events.trace() if e["dir"] == "rx"]) == 3000, timeout=10)
        until(lambda: "bcm: Bus Channel Body: not reading: Frames to it are dropped" in events.notes())
    finally:
        simulation.stop()
        server.close()
        for client in accepted:
            client.close()


@needs_openeac
def test_an_ecu_under_test_that_cannot_start_is_played_by_the_rest_of_bus(tmp_path, ecu_side):
    door = ecu_side("door.sock")
    setup = SimulationSetup(
        (
            SetupEcu(write_manifest(tmp_path, {"Body": door.path}, ecu="Door", name="door.ecu.json")),
            SetupEcu(write_manifest(tmp_path, {"Body": "bcm.sock"}, ecu="Bcm", command=["./missing-run"], name="bcm.ecu.json")),
        ),
        network_file=DOOR_STAR,
    )
    _rename(tmp_path / "bcm.ecu.json", application="bcm")
    simulation = setup.create(connect_timeout=5)
    events = Events(simulation)
    start(simulation, door)
    try:
        assert [e.state for e in simulation.ecus] == ["running", "failed"]
        until(lambda: door.frames())
        assert {can_id for can_id, _ in door.frames()} == {0x200}  # the Bcm's BcmCommand
        assert "bcm: not running: the Rest of Bus plays ECU Bcm" in events.notes()
        assert simulation.ecus[1].info()["frames_sent_by"] == "rest_of_bus"
    finally:
        simulation.stop()
    assert all(e["host_us"] >= 0 for e in events.trace())  # one start for the Trace's host time


@needs_openeac
def test_an_ecu_that_cannot_start_is_not_played_where_no_ecu_under_test_runs(tmp_path):
    """The Rest of Bus plays only buses with an ECU under test running."""
    manifest = write_manifest(tmp_path, {"Body": "bcm.sock"}, ecu="Bcm", command=["./missing-run"], name="bcm.ecu.json")
    simulation = SimulationSetup((SetupEcu(manifest),), network_file=DOOR_STAR).create(connect_timeout=5)
    events = Events(simulation)
    simulation.start()
    try:
        (bcm,) = simulation.ecus
        assert bcm.state == "failed" and bcm.info()["frames_sent_by"] is None
        assert "bus Body has no ECU under test running: its Frames are not played" in events.notes()
        assert not any("the Rest of Bus plays" in n for n in events.notes())
    finally:
        simulation.stop()


def test_an_ecu_whose_launcher_returns_at_once_is_still_waited_for(tmp_path):
    """Ecu (the Black-box Tests' API) keeps waiting connect_timeout for the
    socket when the command exits at once, unless exits_with_ecu is given."""
    from conftest import FakeEcuSide
    from netsim import Ecu

    path = str(tmp_path / "door.sock")
    sides = []

    def serve_later():
        time.sleep(0.3)
        side = FakeEcuSide(path)
        sides.append(side)
        side.send(hello())

    threading.Thread(target=serve_later, daemon=True).start()
    with Ecu([sys.executable, "-c", "pass"], {"Body": path}, connect_timeout=5) as ecu:
        assert ecu.channels["Body"].hello == (2, 0)
    for side in sides:
        side.close()
