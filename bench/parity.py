# SPDX-License-Identifier: Apache-2.0
"""The parity check (PERF_REWRITE_PLAN.md): runs fixed cases through the
`netsim` command, as a black box, and compares what it prints and sends with
the golden files in bench/golden/.

    python bench/parity.py record            # write the goldens (from today's netsim)
    python bench/parity.py check             # compare; exit 1 on any difference
    python bench/parity.py check --netsim "rust/target/release/netsim"

Each case is deterministic: fake ECU sides replay record streams built from a
fixed seed. What depends on timing is left out: host times (`host_us`, the
host time of text tx lines) and how many times the Rest of Bus sent a Frame
(only the first data of each Frame it sends is kept). Numbers compare with a
relative tolerance of 1e-9; notes on stderr compare as a sorted list."""
import argparse
import http.client
import json
import math
import os
import random
import shlex
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, os.path.dirname(__file__))
from synthetic import ROOT, frame_ids, manifest, openeac_dir, synthetic_network  # noqa: E402
from wire import EcuSide, frame, hello  # noqa: E402

GOLDEN = Path(__file__).resolve().parent / "golden"
SEED = 20261129
REL_TOL = 1e-9


# --- the cases

class Case:
    def __init__(self, netsim, folder):
        self.netsim, self.folder = netsim, folder

    def popen(self, args):
        return subprocess.Popen(self.netsim + args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, cwd=self.folder)

    def start(self, args):
        """Starts netsim; its output is read while it runs, so that a full pipe never blocks it."""
        proc = self.popen(args)
        proc.collected, proc.notes = {}, []

        def notes():
            for line in proc.stderr:
                proc.notes.append(line)
            proc.collected["stderr"] = "".join(proc.notes)
        proc.readers = [threading.Thread(target=lambda: proc.collected.__setitem__("stdout", proc.stdout.read()), daemon=True),
                        threading.Thread(target=notes, daemon=True)]
        for t in proc.readers:
            t.start()
        return proc

    @staticmethod
    def wait_note(proc, text, timeout=20):
        """Waits until netsim has printed a line on stderr containing text."""
        deadline = time.monotonic() + timeout
        while not any(text in line for line in list(proc.notes)):
            if time.monotonic() > deadline:
                raise RuntimeError(f"netsim never printed {text!r}")
            time.sleep(0.01)

    def run(self, args, timeout=60):
        p = subprocess.run(self.netsim + args, capture_output=True, text=True, cwd=self.folder, timeout=timeout)
        return p.returncode, p.stdout, p.stderr

    def finish(self, proc, timeout=30):
        try:
            proc.wait(timeout)
        except subprocess.TimeoutExpired:
            proc.kill()
            raise
        for t in proc.readers:
            t.join()
        return proc.returncode, proc.collected["stdout"], proc.collected["stderr"]

    def normalize(self, text):
        return text.replace(self.folder, "<tmp>").replace(str(openeac_dir()), "<openEaC>")

    def result(self, code, out, err, jsonl=False, rx_only_text=False, extra=None):
        out = self.normalize(out)
        if jsonl:
            entries = []
            for line in out.splitlines():
                entry = json.loads(line)
                entry.pop("host_us", None)
                entries.append(entry)
            stdout = entries
        else:
            lines = out.splitlines()
            stdout = [l for l in lines if not l.startswith("host ")] if rx_only_text else lines
            if rx_only_text:  # tx lines: only their part after the host time, once per Frame
                seen = []
                for l in lines:
                    if l.startswith("host "):
                        rest = l.split(" us  ", 1)[1]
                        if rest not in seen:
                            seen.append(rest)
                stdout = {"rx": stdout, "tx_distinct": seen}
        result = {"exit": code, "stdout": stdout, "stderr": sorted(self.normalize(err).splitlines())}
        if extra:
            result.update(extra)
        return result


def body_star():
    return str(openeac_dir() / "testbed" / "networks" / "oem" / "body.star")


def door_star():
    return str(openeac_dir() / "testbed" / "networks" / "door-supplier" / "door.star")


def case_show(c, network, fmt):
    return c.result(*c.run(["show", "--network", network, "--format", fmt]))


def stream(rng, ids, count, lengths=(8,)):
    """count frames with data from the seed, ECU time increasing by 1-10 ms."""
    out, t = [], 0
    for _ in range(count):
        t += rng.randint(1000, 10000)
        n = rng.choice(lengths)
        out.append(frame(rng.choice(ids), bytes(rng.getrandbits(8) for _ in range(n)), t & 0xFFFFFFFF))
    return b"".join(out)


def traced(c, command, network, records, fmt, ecu="E0", bus="Bus", extra_args=(), settle=0.3):
    side = EcuSide(os.path.join(c.folder, f"{ecu}.sock"))
    m = manifest(c.folder, ecu.lower(), ecu, {bus: side.path})
    proc = c.start([command, "--network", network, "--manifest", m, "--format", fmt, *extra_args])
    side.send(hello())
    side.send(records)
    time.sleep(settle)
    side.close()
    code, out, err = c.finish(proc)
    return code, out, err, side


def case_trace_synthetic(c, fmt):
    net = synthetic_network(c.folder, 4, 5, 8, 10)
    rng = random.Random(SEED)
    ids = [0x100 + i for i in range(5)] + [0x105, 0x7FF]  # E0's, one of E1's (wrong sender), an unknown one
    records = stream(rng, ids, 2000, lengths=(8, 8, 8, 3, 0))
    code, out, err, _ = traced(c, "trace", net, records, fmt)
    return c.result(code, out, err, jsonl=fmt == "jsonl")


def case_trace_body(c, fmt):
    records = b"".join([
        frame(0x120, bytes.fromhex("0201231500000000"), 100000),
        frame(0x121, bytes.fromhex("0002"), 1000000),
        frame(0x555, b"\xab", 1000001),
        frame(0x120, b"\x01", 1000002),
        frame(0x120, bytes.fromhex("ffffffffffffffff"), 0xFFFFFFFF),
        frame(0x1ABCDEF, bytes(8), 5, extended=True),
    ])
    code, out, err, _ = traced(c, "trace", body_star(), records, fmt, ecu="Door", bus="Body")
    return c.result(code, out, err, jsonl=fmt == "jsonl")


def case_rest_of_bus_door(c, fmt):
    rng = random.Random(SEED + 1)
    records = stream(rng, [0x120, 0x121], 200, lengths=(8, 2))
    code, out, err, side = traced(c, "rest-of-bus", door_star(), records, fmt, ecu="Door", bus="Body", settle=0.5)
    r = c.result(code, out, err, jsonl=fmt == "jsonl", rx_only_text=fmt == "text", extra=side.first_frames())
    if fmt == "jsonl":  # tx entries: once per Frame
        rx = [e for e in r["stdout"] if e["dir"] == "rx"]
        tx = {}
        for e in r["stdout"]:
            if e["dir"] == "tx":
                tx.setdefault(e["id"], e)
        r["stdout"] = {"rx": rx, "tx_first": [tx[k] for k in sorted(tx)]}
    return r


def case_unknown_version(c):
    side = EcuSide(os.path.join(c.folder, "door.sock"))
    m = manifest(c.folder, "door", "Door", {"Body": side.path})
    proc = c.start(["trace", "--network", body_star(), "--manifest", m])
    side.send(hello(version=9))
    try:
        result = c.result(*c.finish(proc, timeout=15))
    finally:
        side.close()
    return result


def case_errors(c):
    bad = os.path.join(c.folder, "bad.ecu.json")
    with open(bad, "w") as f:
        f.write('{"format": "netsim-ecu/1", "application": "x", "ecu": "Door", "chanels": []}')
    cases = {
        "missing network": ["show", "--network", os.path.join(c.folder, "nowhere.star")],
        "bad manifest": ["trace", "--network", body_star(), "--manifest", bad],
        "unknown ECU": ["trace", "--network", body_star(), "--manifest", manifest(c.folder, "ghost", "Ghost", {"Body": "x.sock"})],
        "no command": [],
    }
    return {name: c.result(*c.run(args)) for name, args in cases.items()}



def split_trace(entries):
    """Trace entries by source: each ECU under test's rx entries in order, and
    the first entry of each Frame the Rest of Bus sent (how often it sent them
    depends on timing)."""
    rx, tx = {}, {}
    for e in entries:
        if e["dir"] == "rx":
            rx.setdefault(e["ecu"], []).append(e)
        else:
            tx.setdefault(e["id"], e)
    return {"rx_by_ecu": rx, "tx_first": [tx[k] for k in sorted(tx)]}


def wait_running(side, timeout=10):
    """Waits until netsim sends side a Frame: the Rest of Bus plays once every
    ECU under test has started, and a Frame sent before an ECU under test runs
    is not forwarded to it."""
    deadline = time.monotonic() + timeout
    while not side.frames():
        if time.monotonic() > deadline:
            raise RuntimeError(f"netsim sent nothing to {side.path}")
        time.sleep(0.01)


def case_save_and_run(c):
    """rest-of-bus --save writes the Simulation file; run plays it again."""
    sock = os.path.join(c.folder, "door.sock")
    m = manifest(c.folder, "door", "Door", {"Body": sock})
    saved = os.path.join(c.folder, "door.sim.json")
    records = stream(random.Random(SEED + 2), [0x120, 0x121], 50, lengths=(8, 2))
    runs = {}
    for name, args in (("rest-of-bus --save", ["rest-of-bus", "--network", door_star(), "--manifest", m, "--save", saved]),
                       ("run", ["run", saved])):
        side = EcuSide(sock)
        proc = c.start(args + ["--format", "jsonl"])
        side.send(hello())
        side.send(records)
        time.sleep(0.3)
        side.close()
        r = c.result(*c.finish(proc), jsonl=True)
        r["stdout"] = split_trace(r["stdout"])
        runs[name] = r
        if name == "rest-of-bus --save":
            with open(saved) as f:
                runs["saved"] = json.loads(c.normalize(f.read()))
    return runs


def case_two_ecus_under_test(c):
    """Two ECUs under test on one bus: each one's Frames go to the other, and
    the Rest of Bus plays the two others."""
    net = synthetic_network(c.folder, 4, 5, 8, 10)
    sides = [EcuSide(os.path.join(c.folder, f"E{i}.sock")) for i in range(2)]
    manifests = [manifest(c.folder, f"e{i}", f"E{i}", {"Bus": side.path}) for i, side in enumerate(sides)]
    proc = c.start(["rest-of-bus", "--network", net, "--manifest", manifests[0], "--manifest", manifests[1], "--format", "jsonl"])
    for side in sides:
        side.send(hello())
    for side in sides:
        wait_running(side)
    streams = [stream(random.Random(SEED + 10 + i), frame_ids(i, 5), 300) for i in range(2)]
    senders = [threading.Thread(target=side.send, args=(streams[i],)) for i, side in enumerate(sides)]
    for t in senders:
        t.start()
    for t in senders:
        t.join()
    deadline = time.monotonic() + 20  # until each has what the other sent: a slow machine must not lose any
    for i, side in enumerate(sides):
        other = {f"0x{x:x}" for x in frame_ids(1 - i, 5)}
        while sum(f[0] in other for f in side.frames()) < 300 and time.monotonic() < deadline:
            time.sleep(0.02)
    time.sleep(0.2)
    for side in sides:
        side.close()
    r = c.result(*c.finish(proc), jsonl=True)
    r["stdout"] = split_trace(r["stdout"])
    for i, side in enumerate(sides):
        other = {f"0x{x:x}" for x in frame_ids(1 - i, 5)}
        r[f"E{i} received from E{1 - i}"] = [f for f in side.frames() if f[0] in other]
        r[f"E{i} first from the Rest of Bus"] = {k: v for k, v in side.first_frames()["first_data_by_id"].items() if k not in other}
    return r


def case_ecu_not_reading(c):
    """An ECU under test that stops reading: Frames to it are dropped, with a
    note; the other one's are all traced."""
    net = synthetic_network(c.folder, 3, 5, 8, 10)
    reader = EcuSide(os.path.join(c.folder, "E0.sock"))
    stuck = EcuSide(os.path.join(c.folder, "E1.sock"), read=False)
    m0 = manifest(c.folder, "e0", "E0", {"Bus": reader.path})
    m1 = manifest(c.folder, "e1", "E1", {"Bus": stuck.path})
    proc = c.start(["rest-of-bus", "--network", net, "--manifest", m0, "--manifest", m1, "--format", "jsonl"])
    reader.send(hello())
    stuck.send(hello())
    wait_running(reader)  # E1 started before: the Simulation runs
    reader.send(stream(random.Random(SEED + 20), frame_ids(0, 5), 30000))
    time.sleep(1.0)
    reader.close()
    c.wait_note(proc, "e0: Bus Channel Bus closed")  # then e1 ends last, whatever the machine's speed
    stuck.close()
    r = c.result(*c.finish(proc, timeout=60), jsonl=True)
    rx = [e for e in r["stdout"] if e["dir"] == "rx"]
    r["stdout"] = {"rx_count": len(rx), "rx_first": rx[:3], "rx_last": rx[-3:]}
    r["stderr"] = sorted({line for line in r["stderr"] if "reading again" not in line})  # when it reads again depends on timing
    return r


def case_attach_running(c):
    """Joining an ECU already running: its first run is dropped, netsim asks
    for a hello once, and reads what follows."""
    side = EcuSide(os.path.join(c.folder, "door.sock"))
    m = manifest(c.folder, "door", "Door", {"Body": side.path})
    proc = c.start(["trace", "--network", body_star(), "--manifest", m, "--format", "jsonl"])
    side.send(frame(0x120, bytes.fromhex("0201231500000000"), 50))  # mid-run: dropped
    deadline = time.monotonic() + 5
    while not side.hello_requested() and time.monotonic() < deadline:
        time.sleep(0.01)
    requested = side.hello_requested()
    side.send(hello())
    side.send(frame(0x120, bytes.fromhex("0100000000000000"), 60) + frame(0x121, bytes.fromhex("0002"), 70))
    time.sleep(0.3)
    side.close()
    return c.result(*c.finish(proc), jsonl=True, extra={"hello_requested": requested,
                                                         "hello_requests": sum(r[:1] == b"\x02" for r in side.records())})


def without_seq(value):
    if isinstance(value, dict):
        return {k: without_seq(v) for k, v in value.items() if k != "seq"}
    if isinstance(value, list):
        return [without_seq(v) for v in value]
    return value


class Gui:
    """A `netsim gui` process, driven through its HTTP API."""

    def __init__(self, c):
        self.c = c
        self.proc = c.popen(["gui", "--no-browser", "--port", "0"])
        line = self.proc.stderr.readline()
        if "GUI at " not in line:
            raise RuntimeError(f"netsim gui printed {line!r}")
        url = line.split("GUI at ", 1)[1].strip()
        self.port = int(url.split("127.0.0.1:", 1)[1].split("/", 1)[0])
        self.token = url.split("#token=", 1)[1]
        self.events, self.ended = [], threading.Event()

    def call(self, method, path, body=None, headers=None, raw=None, token=True):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=15)
        h = {"Content-Type": "application/json"}
        if token:
            h["X-Netsim-Token"] = self.token
        h.update(headers or {})
        data = raw if raw is not None else (json.dumps(body) if body is not None else None)
        conn.request(method, path, body=data, headers=h)
        r = conn.getresponse()
        payload = r.read()
        conn.close()
        kind = r.getheader("Content-Type", "")
        if kind.startswith("application/json"):
            payload = without_seq(json.loads(self.c.normalize(payload.decode())))
        elif kind.startswith("application/x-ndjson"):
            payload = [json.loads(line) for line in self.c.normalize(payload.decode()).splitlines()]
        else:
            payload = None
        return {"request": f"{method} {self.c.normalize(path).replace(self.token, '<token>')}", "status": r.status,
                "content_type": kind, "nosniff": r.getheader("X-Content-Type-Options"), "body": payload}

    def listen(self):
        """Reads the event stream into self.events until the Simulation stops."""
        def run():
            conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)
            conn.request("GET", f"/api/events?token={self.token}")
            r = conn.getresponse()
            kind, started = None, False
            for raw_line in r:
                line = raw_line.decode().rstrip("\n")
                if line.startswith("event:"):
                    kind = line[6:].strip()
                elif line.startswith("data:"):
                    data = json.loads(self.c.normalize(line[5:]))
                    for e in data if kind == "batch" else [{"type": kind, "state": data}]:
                        self.events.append(e)
                        if e["type"] == "simulation":
                            started |= e["state"] == "running"
                            if started and e["state"] == "stopped":
                                self.ended.set()
                                return
        threading.Thread(target=run, daemon=True).start()

    def close(self):
        self.proc.send_signal(signal.SIGTERM)
        out, err = self.proc.communicate(timeout=20)
        return self.proc.returncode, self.c.normalize(err).splitlines()


def case_gui(c):
    """netsim gui through its HTTP API: who may call, editing, saving,
    browsing, errors, a run and its event stream, the Trace export."""
    side = EcuSide(os.path.join(c.folder, "door.sock"))
    m = manifest(c.folder, "door", "Door", {"Body": side.path})
    gui = Gui(c)
    calls = [
        gui.call("GET", "/api/state", token=False),
        gui.call("GET", "/api/state", headers={"Host": "evil.example:80"}),
        gui.call("GET", "/api/state", headers={"Origin": "http://evil.example"}),
        gui.call("GET", "/api/state"),
        gui.call("POST", "/api/ecus", {"manifest": os.path.join(c.folder, "nowhere.ecu.json")}),
        gui.call("POST", "/api/ecus", {"manifest": ""}),
        gui.call("POST", "/api/ecus", {"manifest": m, "attach": False}),
        gui.call("POST", "/api/ecus", {"manifest": m}),
        gui.call("POST", "/api/ecus", raw="manifest", headers={"Content-Type": "text/plain"}),
        gui.call("POST", "/api/ecus", raw="[1]"),
        gui.call("PATCH", "/api/ecus/3", {"attach": True}),
        gui.call("PUT", "/api/network", {"file": door_star(), "value": None}),
        gui.call("PUT", "/api/rest-of-bus", {"enabled": True}),
        gui.call("POST", "/api/save", {}),
        gui.call("POST", "/api/save", {"path": "door.sim.json"}),
        gui.call("GET", "/api/browse?path=" + c.folder),
        gui.call("GET", "/api/nope"),
        gui.call("DELETE", "/index.html"),
    ]
    with open(os.path.join(c.folder, "door.sim.json")) as f:
        saved = json.loads(c.normalize(f.read()))
    gui.listen()
    time.sleep(0.3)
    started = gui.call("POST", "/api/start")
    started["body"]["simulation"] = "<starting: depends on timing>"  # start answers at once, mid-start
    calls.append(started)
    side.send(hello())
    side.send(stream(random.Random(SEED + 30), [0x120, 0x121], 100, lengths=(8, 2)))
    time.sleep(0.3)
    side.close()
    gui.ended.wait(15)
    calls.append(gui.call("POST", "/api/ecus", {"manifest": m}))  # still under test
    calls.append(gui.call("POST", "/api/stop"))
    export = gui.call("GET", "/api/trace.jsonl")
    for e in export["body"] or []:
        e.pop("host_us", None)
    export["body"] = split_trace(export["body"] or [])
    code, err = gui.close()
    trace = [e["entry"] for e in gui.events if e["type"] == "trace"]
    for e in trace:
        e.pop("host_us", None)
    # a state event carries the whole state when it was emitted, which a busy machine can catch mid-change:
    # its content is compared through the API calls; here, only where it comes
    others = [{"type": "state"} if e["type"] == "state" else without_seq(e) for e in gui.events if e["type"] != "trace"]
    return {"calls": calls, "saved": saved, "export": export, "events_trace": split_trace(trace),
            "events_other": others, "exit": code, "stderr": sorted(l for l in err if "GUI at" not in l)}


CASES = {
    "show-body-text": lambda c: case_show(c, body_star(), "text"),
    "show-body-json": lambda c: case_show(c, body_star(), "json"),
    "show-door-text": lambda c: case_show(c, door_star(), "text"),
    "show-door-json": lambda c: case_show(c, door_star(), "json"),
    "show-synthetic-json": lambda c: case_show(c, synthetic_network(c.folder, 8, 25, 8, 10), "json"),
    "trace-body-text": lambda c: case_trace_body(c, "text"),
    "trace-body-jsonl": lambda c: case_trace_body(c, "jsonl"),
    "trace-synthetic-text": lambda c: case_trace_synthetic(c, "text"),
    "trace-synthetic-jsonl": lambda c: case_trace_synthetic(c, "jsonl"),
    "rest-of-bus-door-text": lambda c: case_rest_of_bus_door(c, "text"),
    "rest-of-bus-door-jsonl": lambda c: case_rest_of_bus_door(c, "jsonl"),
    "unknown-protocol-version": case_unknown_version,
    "save-and-run": case_save_and_run,
    "two-ecus-under-test": case_two_ecus_under_test,
    "ecu-not-reading": case_ecu_not_reading,
    "attach-running": case_attach_running,
    "gui": case_gui,
    "errors": case_errors,
}


def differences(want, got, where="$"):
    if isinstance(want, float) or isinstance(got, float):
        if isinstance(want, (int, float)) and isinstance(got, (int, float)) and not isinstance(want, bool) \
                and math.isclose(want, got, rel_tol=REL_TOL, abs_tol=1e-12):
            return []
        return [f"{where}: {want!r} != {got!r}"]
    if type(want) is not type(got):
        return [f"{where}: {want!r} != {got!r}"]
    if isinstance(want, dict):
        out = [f"{where}.{k}: missing" for k in want.keys() - got.keys()]
        out += [f"{where}.{k}: unexpected" for k in got.keys() - want.keys()]
        for k in want.keys() & got.keys():
            out += differences(want[k], got[k], f"{where}.{k}")
        return out
    if isinstance(want, list):
        out = [] if len(want) == len(got) else [f"{where}: {len(want)} items != {len(got)}"]
        for i, (a, b) in enumerate(zip(want, got)):
            out += differences(a, b, f"{where}[{i}]")
        return out
    return [] if want == got else [f"{where}: {want!r} != {got!r}"]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("mode", choices=["record", "check"])
    parser.add_argument("--netsim", default=f"{shlex.quote(sys.executable)} -m netsim.cli",
                        help="the netsim command to judge (default: this Python's netsim)")
    parser.add_argument("cases", nargs="*", help="only these cases (default: all)")
    args = parser.parse_args()
    if not (openeac_dir() / "domains" / "communication" / "network.star").exists():
        sys.exit(f"openEaC not found at {openeac_dir()} (set OPENEAC_DIR)")
    netsim = shlex.split(args.netsim)
    if os.sep in netsim[0]:  # cases run in a folder of their own
        netsim[0] = os.path.abspath(netsim[0])
    env_src = str(ROOT / "src")
    os.environ["PYTHONPATH"] = env_src + os.pathsep + os.environ.get("PYTHONPATH", "")
    GOLDEN.mkdir(exist_ok=True)
    failed = 0
    for name in args.cases or CASES:
        with tempfile.TemporaryDirectory(prefix="netsim-parity-") as folder:
            started = time.monotonic()
            got = CASES[name](Case(netsim, folder))
        golden = GOLDEN / f"{name}.json"
        if args.mode == "record":
            golden.write_text(json.dumps(got, indent=1, sort_keys=True) + "\n")
            print(f"recorded {name}")
            continue
        if not golden.exists():
            print(f"FAIL {name}: no golden file (run record)")
            failed += 1
            continue
        diff = differences(json.loads(golden.read_text()), json.loads(json.dumps(got)))
        if diff:
            failed += 1
            print(f"FAIL {name}")
            for d in diff[:20]:
                print(f"     {d}")
            if len(diff) > 20:
                print(f"     ... {len(diff) - 20} more")
        else:
            print(f"ok   {name}  ({time.monotonic() - started:.1f} s)")
    if args.mode == "check":
        print(f"{len(args.cases or CASES) - failed} passed, {failed} failed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
