# SPDX-License-Identifier: Apache-2.0
"""The GUI's server (adr/0003), through HTTP as the browser uses it, against a
fake ECU side: who may call, editing the Workspace, running it, the events."""
import http.client
import json
import os
import threading
import time

import pytest

from conftest import BODY_STAR, DOOR_STAR, frame_bytes, hello, needs_openeac, write_manifest
from netsim.gui import Workspace
from netsim.gui.server import Server


@pytest.fixture
def gui(tmp_path):
    static = tmp_path / "static"
    (static / "assets").mkdir(parents=True)
    (static / "index.html").write_text("<!doctype html><title>netsim</title>")
    (static / "assets" / "app-1234.js").write_text("console.log(1)")
    workspace = Workspace(connect_timeout=5)
    server = Server(workspace, port=0, token="secret", static=str(static))
    threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()
    yield Client(server)
    workspace.close()
    server.close()


class Client:
    def __init__(self, server):
        self.server = server
        self.port = server.server_port

    def request(self, method, path, body=None, token="secret", headers=None):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        all_headers = {"X-Netsim-Token": token} if token else {}
        if body is not None:
            all_headers["Content-Type"] = "application/json"
        all_headers |= headers or {}
        connection.request(method, path, body=json.dumps(body) if body is not None else None, headers=all_headers)
        response = connection.getresponse()
        data = response.read()
        connection.close()
        kind = response.getheader("Content-Type", "")
        return response.status, json.loads(data) if kind.startswith("application/json") else data

    def ok(self, method, path, body=None):
        status, data = self.request(method, path, body)
        assert status == 200, data
        return data

    def events(self, after=0):
        return EventStream(self.port, after)


class EventStream:
    """Reads the Server-Sent Events of /api/events on a thread."""

    def __init__(self, port, after):
        self.events = []  # (kind, data)
        self.connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
        self.connection.request("GET", f"/api/events?token=secret&after={after}")
        self.response = self.connection.getresponse()
        assert self.response.status == 200
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        kind = data = None
        try:
            for raw in self.response:
                line = raw.decode().rstrip("\n")
                if line.startswith("event: "):
                    kind = line[7:]
                elif line.startswith("data: "):
                    data = json.loads(line[6:])
                elif line == "" and kind is not None:
                    self.events.append((kind, data))
                    kind = data = None
        except (OSError, ValueError):
            pass

    def all(self):
        return [e for kind, batch in self.events if kind == "batch" for e in batch]

    def wait(self, condition, timeout=5):
        deadline = time.monotonic() + timeout
        while not condition(self):
            assert time.monotonic() < deadline, self.events
            time.sleep(0.01)

    def close(self):
        self.connection.close()


# Who may call


def test_the_api_needs_the_token(gui):
    assert gui.request("GET", "/api/state", token=None)[0] == 401
    assert gui.request("GET", "/api/state", token="wrong")[0] == 401
    assert gui.request("GET", "/api/state?token=secret", token=None)[0] == 200


def test_another_host_or_origin_is_refused(gui):
    """A page of another site (an Origin) or a name pointed at 127.0.0.1 (DNS
    rebinding: another Host) gets nothing, not even the front end."""
    assert gui.request("GET", "/api/state", headers={"Host": "evil.example:80"})[0] == 403
    assert gui.request("GET", "/", headers={"Host": "evil.example"})[0] == 403
    assert gui.request("POST", "/api/start", {}, headers={"Origin": "https://evil.example"})[0] == 403
    assert gui.request("GET", "/api/state", headers={"Origin": f"http://localhost:{gui.port}"})[0] == 200


def test_a_body_must_be_json(gui):
    status, data = gui.request("POST", "/api/ecus", headers={"Content-Type": "text/plain"})
    assert status == 415


def test_the_server_url_carries_the_token_in_its_fragment(gui):
    assert gui.server.url == f"http://127.0.0.1:{gui.port}/#token=secret"


# The front end


def test_the_front_end_is_served(gui):
    status, body = gui.request("GET", "/", token=None)
    assert status == 200 and b"<title>netsim</title>" in body
    assert gui.request("GET", "/assets/app-1234.js", token=None)[0] == 200
    assert gui.request("GET", "/assets/none.js", token=None)[0] == 404
    assert gui.request("GET", "/../../etc/passwd", token=None)[0] in (403, 404)


def test_without_a_built_front_end_the_page_says_how_to_build_it(tmp_path):
    workspace = Workspace()
    server = Server(workspace, port=0, token="t", static=str(tmp_path / "none"))
    threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()
    try:
        status, body = Client(server).request("GET", "/", token=None)
        assert status == 200 and b"npm ci --ignore-scripts &amp;&amp; npm run build" in body
    finally:
        server.close()


# Editing


@needs_openeac
def test_adding_an_ecu_under_test_shows_its_network(gui, tmp_path):
    manifest = write_manifest(tmp_path, {"Body": "door.sock"}, network=DOOR_STAR)
    state = gui.ok("GET", "/api/state")
    assert state["setup"]["ecus"] == [] and state["problem"] == "a Simulation needs at least one ECU under test"
    state = gui.ok("POST", "/api/ecus", {"manifest": manifest})
    (ecu,) = state["setup"]["ecus"]
    assert (ecu["application"], ecu["ecu"], ecu["buses"], ecu["attach"]) == ("door", "Door", ["Body"], False)
    assert state["problem"] is None and state["network"]["name"] == "DOOR"
    assert {"bus": "Body", "id": 0x120, "name": "DoorStatus", "sender": "Door", "length": 8} in state["network"]["frames"]
    state = gui.ok("PUT", "/api/network", {"file": BODY_STAR, "value": "BODY"})
    assert state["network"]["name"] == "BODY"
    state = gui.ok("PATCH", "/api/ecus/0", {"attach": True})
    assert state["setup"]["ecus"][0]["attach"] is True
    status, data = gui.request("POST", "/api/ecus", {"manifest": manifest})
    assert status == 400 and "already under test" in data["error"]
    state = gui.ok("DELETE", "/api/ecus/0")
    assert state["setup"]["ecus"] == []


def test_a_bad_manifest_is_refused(gui, tmp_path):
    bad = tmp_path / "bad.ecu.json"
    bad.write_text("{}")
    status, data = gui.request("POST", "/api/ecus", {"manifest": str(bad)})
    assert status == 400 and "format None is not known" in data["error"]


@needs_openeac
def test_save_then_open(gui, tmp_path):
    manifest = write_manifest(tmp_path, {"Body": "door.sock"}, network=DOOR_STAR)
    gui.ok("POST", "/api/ecus", {"manifest": manifest})
    saved = str(tmp_path / "door.sim.json")
    assert gui.ok("POST", "/api/save", {"path": saved})["file"] == saved
    gui.ok("DELETE", "/api/ecus/0")
    state = gui.ok("POST", "/api/open", {"path": saved})
    assert [e["manifest"] for e in state["setup"]["ecus"]] == [manifest] and state["file"] == saved


def test_browse_shows_folders_and_netsim_files(gui, tmp_path):
    tmp_path = tmp_path / "files"
    tmp_path.mkdir()
    (tmp_path / "sub").mkdir()
    for name in ("door.ecu.json", "door.sim.json", "body.star", "notes.txt", ".hidden.ecu.json"):
        (tmp_path / name).write_text("")
    listing = gui.ok("GET", f"/api/browse?path={tmp_path}")
    assert listing["path"] == str(tmp_path) and listing["parent"] == str(tmp_path.parent)
    assert [(e["name"], e["kind"]) for e in listing["entries"]] == [
        ("sub", "folder"),
        ("body.star", "network"),
        ("door.ecu.json", "manifest"),
        ("door.sim.json", "simulation"),
    ]
    assert gui.request("GET", f"/api/browse?path={tmp_path}/none")[0] == 400


# Running


@needs_openeac
def test_start_shows_the_trace_live_and_to_a_late_browser(gui, tmp_path, ecu_side):
    side = ecu_side()
    gui.ok("POST", "/api/ecus", {"manifest": write_manifest(tmp_path, {"Body": side.path}, network=DOOR_STAR)})
    early = gui.events()
    early.wait(lambda s: s.events and s.events[0][0] == "state")
    gui.ok("POST", "/api/start")
    side.send(hello())
    side.send(frame_bytes(0x120, bytes.fromhex("0201231500000000"), time_us=100))
    early.wait(lambda s: any(e["type"] == "trace" and e["entry"]["name"] == "DoorStatus" for e in s.all()))
    early.wait(lambda s: any(e["type"] == "trace" and e["entry"]["dir"] == "tx" for e in s.all()))
    states = [e["state"]["simulation"]["state"] for e in early.all() if e["type"] == "state" and e["state"]["simulation"]]
    assert "running" in states
    seqs = [e["seq"] for e in early.all()]
    assert seqs == sorted(seqs) and len(seqs) == len(set(seqs))

    late = gui.events()  # a browser opened now gets the history
    late.wait(lambda s: any(e["type"] == "trace" and e["entry"]["name"] == "DoorStatus" for e in s.all()))
    assert late.events[0][0] == "state" and late.events[0][1]["running"]

    status, body = gui.request("GET", "/api/trace.jsonl")
    assert status == 200 and json.loads(body.splitlines()[0])["dir"] in ("rx", "tx")

    status, data = gui.request("POST", "/api/ecus", {"manifest": "x"})
    assert status == 400 and "stop the Simulation first" in data["error"]
    gui.ok("POST", "/api/stop")
    early.wait(lambda s: any(e["type"] == "simulation" and e["state"] == "stopped" for e in s.all()))
    early.close()
    late.close()


@needs_openeac
def test_a_reconnecting_browser_gets_only_what_it_missed(gui, tmp_path, ecu_side):
    side = ecu_side()
    gui.ok("POST", "/api/ecus", {"manifest": write_manifest(tmp_path, {"Body": side.path}, network=DOOR_STAR)})
    gui.ok("PUT", "/api/rest-of-bus", {"enabled": False})
    gui.ok("POST", "/api/start")
    side.send(hello())
    for i in range(3):
        side.send(frame_bytes(0x120, bytes(8), time_us=i))
    first = gui.events()
    first.wait(lambda s: len([e for e in s.all() if e["type"] == "trace"]) == 3)
    seen = max(e["seq"] for e in first.all())
    first.close()
    side.send(frame_bytes(0x120, bytes(8), time_us=99))
    again = gui.events(after=seen)
    again.wait(lambda s: [e["entry"]["time_us"] for e in s.all() if e["type"] == "trace"] == [99])
    again.close()


def test_start_with_a_problem_says_it(gui):
    status, data = gui.request("POST", "/api/start", {})
    assert status == 400 and "at least one ECU under test" in data["error"]


def test_netsim_gui_prints_its_url_and_stops_on_sigterm(tmp_path):
    import re
    import signal
    import subprocess
    import sys

    gui = subprocess.Popen(
        [sys.executable, "-m", "netsim.cli", "gui", "--port", "0", "--no-browser"], stderr=subprocess.PIPE, text=True, cwd=tmp_path
    )
    try:
        line = gui.stderr.readline()
        match = re.match(r"netsim: GUI at http://127\.0\.0\.1:(\d+)/#token=(\S+)$", line)
        assert match, line
        connection = http.client.HTTPConnection("127.0.0.1", int(match[1]), timeout=5)
        connection.request("GET", "/api/state", headers={"X-Netsim-Token": match[2]})
        assert connection.getresponse().status == 200
        connection.close()
        gui.send_signal(signal.SIGTERM)
        assert gui.wait(timeout=10) == 0
    finally:
        gui.kill()


def test_the_library_never_imports_the_gui():
    import subprocess
    import sys

    code = "import sys, netsim, netsim.cli; print('netsim.gui' in sys.modules)"
    assert subprocess.run([sys.executable, "-c", code], capture_output=True, text=True).stdout.strip() == "False"


# What the review of #8 found


def test_listeners_get_events_in_seq_order_from_several_threads():
    workspace = Workspace()
    seen = []

    def slow_on_odd(event):  # widens the moment between numbering an event and delivering it
        if event["seq"] % 2:
            time.sleep(0.0005)
        seen.append(event["seq"])

    workspace.subscribe(slow_on_odd)
    barrier = threading.Barrier(8)

    def emit():
        barrier.wait()
        for _ in range(300):
            workspace._emit({"type": "note", "application": None, "text": "x"})

    threads = [threading.Thread(target=emit) for _ in range(8)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert seen == sorted(seen) and len(seen) == 2400


SLOW_ECU = """
import os, socket, sys, time
open("pid", "w").write(str(os.getpid()))
time.sleep(0.5)  # slow to serve its socket
server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
server.bind("door.sock")
server.listen(1)
client, _ = server.accept()
client.sendall(bytes([0x01, 0x01, 0x02, 0x02, 0x00]))  # hello: version 2, controller 0
time.sleep(30)
"""


def _alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


@needs_openeac
def test_stop_right_after_start_stops_the_simulation(tmp_path):
    import sys

    (tmp_path / "slow.py").write_text(SLOW_ECU)
    manifest = write_manifest(tmp_path, {"Body": "door.sock"}, network=DOOR_STAR, command=[sys.executable, "slow.py"])
    workspace = Workspace(connect_timeout=10)
    workspace.add_ecu(manifest)
    workspace.start()
    with pytest.raises(Exception, match="already running"):
        workspace.start()  # a second click does not make a second Simulation
    deadline = time.monotonic() + 5
    while not (tmp_path / "pid").exists():
        assert time.monotonic() < deadline
        time.sleep(0.01)
    workspace.stop()
    workspace.close()
    assert not workspace.running()
    assert not _alive(int((tmp_path / "pid").read_text()))


@needs_openeac
def test_the_simulation_stops_once_no_ecu_under_test_runs(gui, tmp_path, ecu_side):
    side = ecu_side()
    gui.ok("POST", "/api/ecus", {"manifest": write_manifest(tmp_path, {"Body": side.path}, network=DOOR_STAR)})
    gui.ok("POST", "/api/start")
    side.send(hello())
    deadline = time.monotonic() + 5
    while gui.ok("GET", "/api/state")["simulation"]["state"] != "running":
        assert time.monotonic() < deadline
        time.sleep(0.02)
    side.close()
    while gui.ok("GET", "/api/state")["running"]:
        assert time.monotonic() < deadline
        time.sleep(0.02)
    state = gui.ok("GET", "/api/state")
    assert state["simulation"]["state"] == "stopped" and state["simulation"]["ecus"][0]["state"] == "closed"
    gui.ok("PUT", "/api/rest-of-bus", {"enabled": False})  # editing works again


def test_a_reused_connection_survives_a_body_that_was_not_needed(gui):
    connection = http.client.HTTPConnection("127.0.0.1", gui.port, timeout=5)
    headers = {"X-Netsim-Token": "secret", "Content-Type": "application/json"}
    statuses = []
    for method, path, body, token in (
        ("POST", "/api/stop", "{}", "secret"),  # a route that reads no body
        ("DELETE", "/api/ecus/0", '{"x": 1}', "secret"),  # an error before the body is looked at
        ("POST", "/api/start", "{}", "wrong"),  # refused before the route
    ):
        connection.request(method, path, body=body, headers=headers | {"X-Netsim-Token": token})
        response = connection.getresponse()
        response.read()
        statuses.append(response.status)
    assert statuses == [200, 400, 401]
    connection.request("GET", "/api/state", headers=headers)
    assert connection.getresponse().status == 200
    connection.close()


@needs_openeac
def test_a_browser_back_after_a_restart_starts_its_trace_anew(gui, tmp_path, ecu_side):
    side = ecu_side()
    gui.ok("POST", "/api/ecus", {"manifest": write_manifest(tmp_path, {"Body": side.path}, network=DOOR_STAR)})
    gui.ok("PUT", "/api/rest-of-bus", {"enabled": False})
    gui.ok("POST", "/api/start")
    side.send(hello())
    side.send(frame_bytes(0x120, bytes(8), time_us=1))
    first = gui.events()
    first.wait(lambda s: any(e["type"] == "trace" for e in s.all()))
    seen = max(e["seq"] for e in first.all())
    first.close()
    gui.ok("POST", "/api/stop")
    deadline = time.monotonic() + 5
    while gui.ok("GET", "/api/state")["running"]:
        assert time.monotonic() < deadline
        time.sleep(0.02)
    side.close()
    os.unlink(side.path)
    again_side = ecu_side()
    gui.ok("POST", "/api/start")
    again_side.send(hello())
    again_side.send(frame_bytes(0x120, bytes(8), time_us=2))
    again = gui.events(after=seen)
    again.wait(lambda s: any(e["type"] == "trace" for e in s.all()))
    kinds = [e["type"] for e in again.all()]
    assert kinds.index("reset") < kinds.index("trace")
    assert [e["entry"]["time_us"] for e in again.all() if e["type"] == "trace"] == [2]
    again.close()


def test_malformed_requests_get_an_answer(gui):
    connection = http.client.HTTPConnection("127.0.0.1", gui.port, timeout=5)
    connection.putrequest("POST", "/api/save")
    for name, value in (("X-Netsim-Token", "secret"), ("Content-Type", "application/json"), ("Content-Length", "-1")):
        connection.putheader(name, value)
    connection.endheaders()
    assert connection.getresponse().status == 400
    connection.close()
    assert gui.request("POST", "/api/save", {"path": 1})[0] == 400
    assert gui.request("PUT", "/api/network", {"file": ["x"]})[0] == 400
    assert gui.request("GET", "/api/browse?path=%00")[0] == 400
    assert gui.request("GET", "/x%00y", token=None)[0] == 404


@needs_openeac
def test_the_network_gives_the_units_of_its_signals(gui, tmp_path):
    gui.ok("POST", "/api/ecus", {"manifest": write_manifest(tmp_path, {"Body": "door.sock"}, network=DOOR_STAR)})
    units = gui.ok("GET", "/api/state")["network"]["units"]
    assert units["VehicleSpeed"] == "km/h" and units["DoorTemp"] == "degC" and "DoorOpen" not in units


BUILT = os.path.join(os.path.dirname(__file__), "..", "src", "netsim", "gui", "static", "index.html")


@pytest.mark.skipif(not os.path.exists(BUILT) and not os.environ.get("NETSIM_REQUIRE_GUI"), reason="the front end is not built (gui/: npm run build)")
def test_the_built_front_end_is_served():
    """The front end gui/ builds, as netsim gui serves it: its page and the
    assets it names."""
    import re

    from netsim.gui.server import STATIC

    workspace = Workspace()
    server = Server(workspace, port=0, token="t", static=STATIC)
    threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()
    try:
        client = Client(server)
        status, page = client.request("GET", "/", token=None)
        assert status == 200 and b"<title>netsim</title>" in page and b"npm run build" not in page
        assets = re.findall(rb'(?:src|href)="(/assets/[^"]+)"', page)
        assert assets
        for asset in assets:
            assert client.request("GET", asset.decode(), token=None)[0] == 200
    finally:
        server.close()


def test_a_browser_back_from_another_netsim_is_reset_first(gui):
    """It sends the Last-Event-ID of a netsim that went further than this one."""
    stream = gui.events(after=10_000)
    stream.wait(lambda s: len(s.events) >= 2)
    assert stream.events[0][0] == "state"
    assert stream.events[1] == ("batch", [{"seq": 0, "type": "reset"}])
    stream.close()


def test_a_reconnecting_browser_gets_the_console_lines_it_missed():
    """Console lines are events of the history, as notes are (#15): a browser
    gets every line it missed that netsim still keeps, and a "…" first when
    some it missed are gone."""
    from netsim.gui.workspace import CONSOLE_LINES

    workspace = Workspace()
    for i in range(100):
        workspace._on_simulation({"type": "console", "application": "door", "line": f"line {i}"})
    lines = lambda events: [e["line"] for e in events if e["type"] == "console"]
    assert lines(workspace.history_since(20)) == [f"line {i}" for i in range(20, 100)]  # more than the old 50
    assert lines(workspace.history_since(0)) == [f"line {i}" for i in range(100)]

    for i in range(100, CONSOLE_LINES + 100):
        workspace._on_simulation({"type": "console", "application": "door", "line": f"line {i}"})
    missed = [e for e in workspace.history_since(50) if e["type"] == "console"]  # lines 50 to 99 are no longer kept
    assert missed[0]["gap"] and len(missed) == CONSOLE_LINES  # the browser's bound keeps the gap
    assert lines(missed[1:]) == [f"line {i}" for i in range(101, CONSOLE_LINES + 100)]
    assert lines(workspace.history_since(150)) == [f"line {i}" for i in range(150, CONSOLE_LINES + 100)]  # nothing it missed is gone
