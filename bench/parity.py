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
import json
import math
import os
import random
import shlex
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, os.path.dirname(__file__))
from synthetic import ROOT, manifest, openeac_dir, synthetic_network  # noqa: E402

GOLDEN = Path(__file__).resolve().parent / "golden"
SEED = 20261129
REL_TOL = 1e-9


# --- the record stream, written here rather than imported from netsim, so that
# the check does not depend on the implementation it judges

def cobs(data):
    out, block = bytearray(), bytearray()
    for byte in data:
        if byte == 0:
            out += bytes([len(block) + 1]) + block
            block.clear()
        else:
            block.append(byte)
            if len(block) == 254:
                out += b"\xff" + block
                block.clear()
    return bytes(out + bytes([len(block) + 1]) + block + b"\0")


def uncobs(run):
    out, i = bytearray(), 0
    while i < len(run):
        code = run[i]
        out += run[i + 1:i + code]
        i += code
        if code < 0xFF and i < len(run):
            out.append(0)
    return bytes(out)


def hello(version=2, controller=0):
    return cobs(bytes([0x00, version, controller]))


def frame(can_id, data, time_us=0, extended=False):
    head = bytes([0x01]) + can_id.to_bytes(4, "little") + bytes([1 if extended else 0, len(data)]) + time_us.to_bytes(4, "little")
    return cobs(head + data)


class EcuSide:
    """The ECU side of one Bus Channel: a Unix socket server for one client."""

    def __init__(self, path):
        self.path, self.received = path, bytearray()
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(path)
        self.server.listen(1)
        self.connected = threading.Event()
        threading.Thread(target=self._serve, daemon=True).start()

    def _serve(self):
        try:
            self.client, _ = self.server.accept()
        except OSError:
            return
        self.connected.set()
        while True:
            try:
                chunk = self.client.recv(65536)
            except OSError:
                return
            if not chunk:
                return
            self.received += chunk

    def send(self, data):
        if not self.connected.wait(10):
            raise RuntimeError(f"netsim did not connect to {self.path}")
        self.client.sendall(data)

    def first_frames(self):
        """The first data netsim sent for each id, and whether it sent hello requests."""
        first, requests = {}, 0
        for run in bytes(self.received).split(b"\0"):
            if not run:
                continue
            record = uncobs(run)
            if record[:1] == b"\x02":
                requests += 1
            elif record[:1] == b"\x01":
                can_id = int.from_bytes(record[1:5], "little")
                first.setdefault(f"0x{can_id:x}", record[11:11 + record[6]].hex())
        return {"first_data_by_id": dict(sorted(first.items())), "hello_requests": requests > 0}

    def close(self):
        for s in (getattr(self, "client", None), self.server):
            if s is not None:
                try:
                    s.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
                s.close()


# --- the cases

class Case:
    def __init__(self, netsim, folder):
        self.netsim, self.folder = netsim, folder

    def start(self, args):
        return subprocess.Popen(self.netsim + args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, cwd=self.folder)

    def run(self, args, timeout=60):
        p = subprocess.run(self.netsim + args, capture_output=True, text=True, cwd=self.folder, timeout=timeout)
        return p.returncode, p.stdout, p.stderr

    def finish(self, proc, timeout=30):
        out, err = proc.communicate(timeout=timeout)
        return proc.returncode, out, err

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
