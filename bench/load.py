# SPDX-License-Identifier: Apache-2.0
"""Load scenarios (PERF_REWRITE_PLAN.md), run against the `netsim` command as a
black box: the performance target (Q1) and its regressions. Python's standard
library only.

    python3 bench/load.py medium                      # one scenario, prints one JSON line
    python3 bench/load.py target --front-end gui      # against rust/target/release/netsim (the default)
    python3 bench/load.py capacity --netsim CMD       # another netsim command

Paced scenarios (small, medium, large, target): fake ECU sides, each in a
process of its own, send at a fixed rate, as ECUs do; netsim plays the Rest of
Bus around them. After a warm-up, for `seconds`, it measures netsim's CPU use
(from /proc), the rates it achieved, how far the Trace lags behind (when the
harness reads an rx entry, minus when its ECU side wrote the Frame: time_us
carries the host's monotonic clock), and the Rest of Bus's periods (from the
host_us of its entries).

The capacity scenario: one ECU side floods its Bus Channel as fast as netsim
reads; it measures how many Frames/s netsim traces.

Front ends: cli (`netsim rest-of-bus --format jsonl`, its stdout read here) or
gui (`netsim gui`, its event stream read here, as a browser would)."""
import argparse
import gc
import http.client
import json
import multiprocessing
import os
import re
import shlex
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(__file__))
from synthetic import ROOT, bus_of, frame_ids, manifest, synthetic_network  # noqa: E402
from wire import frame, hello  # noqa: E402

TICK = 0.005  # paced ECU sides write every 5 ms
WARM_UP = 1.0

# Paced: ECUs in the network, buses, Frames per ECU, Signals per Frame, period (ms),
# ECUs under test (E0.., going round the buses), and the rate each one sends.
SCENARIOS = {
    # a fifth of a 500 kbit/s bus: 400 Frames/s from the ECU under test, 400 from the Rest of Bus
    "small": dict(ecus=2, buses=1, frames_per_ecu=4, signals=4, period_ms=10, under_test=1, rate=400),
    # a full 500 kbit/s bus (about 4000 Frames/s): 2000 from the ECU under test, 2000 from the Rest of Bus
    "medium": dict(ecus=5, buses=1, frames_per_ecu=5, signals=8, period_ms=10, under_test=1, rate=2000),
    # a full 1 Mbit/s bus (about 8000 Frames/s): 4 ECUs under test of 1000 Frames/s each (each one's
    # forwarded to the 3 others), 4000 from the Rest of Bus
    "large": dict(ecus=8, buses=1, frames_per_ecu=5, signals=8, period_ms=10, under_test=4, rate=1000),
    # the target (Q1): 4 full 1 Mbit/s buses, 32000 Frames/s in all; on each bus 2 ECUs under test
    # of 2000 Frames/s (forwarded to each other) and 4000 from the Rest of Bus (2 ECUs x 20 Frames x 100/s)
    "target": dict(ecus=16, buses=4, frames_per_ecu=20, signals=8, period_ms=10, under_test=8, rate=2000),
}
# Capacity: a 200-Frame network on one bus, 1 ECU under test flooding `flood` Frames.
CAPACITY = dict(ecus=8, buses=1, frames_per_ecu=25, signals=8, period_ms=10, flood=50_000)

# What Q1 asks of the target scenario.
TARGET = {"rob_period_ms_p99_error": 1.0, "trace_lag_ms_p99": 10.0, "cpu_percent": 100}

RX = re.compile(rb'"dir": ?"rx"')


def cpu_seconds(pid):
    """User + system CPU time of a process and its threads, from /proc."""
    with open(f"/proc/{pid}/stat") as f:
        fields = f.read().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def monotonic_us():
    return int(time.monotonic() * 1e6) & 0xFFFFFFFF


def paced_ecu(path, ids, rate, ready, go, stop):
    """The ECU side of one Bus Channel, in a process of its own: a hello, then
    `rate` Frames/s cycling through ids, with time_us the host's monotonic time."""
    import socket
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(path)
    server.listen(1)
    ready.set()
    client, _ = server.accept()

    def drain():
        while True:
            try:
                if not client.recv(65536):
                    return
            except OSError:
                return
    threading.Thread(target=drain, daemon=True).start()
    client.sendall(hello())
    go.wait()
    data = bytes(range(1, 9))
    sent, start, k = 0, time.monotonic(), 0
    while not stop.is_set():
        due = int((time.monotonic() - start) * rate) - sent
        if due > 0:
            now = monotonic_us()
            chunk = b"".join(frame(ids[(k + i) % len(ids)], data, now) for i in range(due))
            k += due
            try:
                client.sendall(chunk)
            except OSError:
                return
            sent += due
        time.sleep(TICK)
    client.close()


def flooding_ecu(path, ids, count, ready, go, stop):
    """The ECU side of one Bus Channel: a hello, then `count` Frames as fast as netsim reads them."""
    import socket
    data = bytes(range(1, 9))
    block = b"".join(frame(i, data, k) for k, i in enumerate(ids))
    reps, rest = divmod(count, len(ids))
    payload = block * reps + b"".join(frame(i, data, k) for k, i in enumerate(ids[:rest]))
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(path)
    server.listen(1)
    ready.set()
    client, _ = server.accept()

    def drain():
        while True:
            try:
                if not client.recv(65536):
                    return
            except OSError:
                return
    threading.Thread(target=drain, daemon=True).start()
    client.sendall(hello())
    go.wait()
    try:
        client.sendall(payload)
    except OSError:
        return
    stop.wait()
    client.close()


class Run:
    """netsim, with the ECU sides of a scenario."""

    def __init__(self, netsim, p, front_end, side, side_args):
        self.netsim, self.front_end = netsim, front_end
        self.folder = tempfile.mkdtemp(prefix="netsim-load-")
        self.network = synthetic_network(self.folder, p["ecus"], p["frames_per_ecu"], p["signals"], p["period_ms"],
                                         buses=p["buses"], bitrate=1_000_000)
        ctx = multiprocessing.get_context("spawn")
        self.go, self.stop = ctx.Event(), ctx.Event()
        self.procs, self.manifests = [], []
        for u in range(p.get("under_test", 1)):
            sock = os.path.join(self.folder, f"E{u}.sock")
            ready = ctx.Event()
            proc = ctx.Process(target=side, args=(sock, frame_ids(u, p["frames_per_ecu"]), side_args, ready, self.go, self.stop), daemon=True)
            proc.start()
            if not ready.wait(30):
                raise RuntimeError("an ECU side did not start")
            self.procs.append(proc)
            self.manifests.append(manifest(self.folder, f"e{u}", f"E{u}", {bus_of(u, p["buses"]): sock}))
        self.lines = []  # (arrival, parsed entry or raw line)
        self.lock = threading.Lock()
        self.first_tx = threading.Event()
        if front_end == "cli":
            args = ["rest-of-bus", "--host-time", "--network", self.network, "--format", "jsonl"]
            for m in self.manifests:
                args += ["--manifest", m]
            self.proc = subprocess.Popen(netsim + args, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=self.folder)
        else:
            self.proc = subprocess.Popen(netsim + ["gui", "--no-browser", "--port", "0"], stdout=subprocess.DEVNULL,
                                         stderr=subprocess.PIPE, cwd=self.folder, text=True)
            url = self.proc.stderr.readline().split("GUI at ", 1)[1].strip()
            self.port = int(url.split("127.0.0.1:", 1)[1].split("/", 1)[0])
            self.token = url.split("#token=", 1)[1]
            threading.Thread(target=self.proc.stderr.read, daemon=True).start()
            for m in self.manifests:
                self.call("POST", "/api/ecus", {"manifest": m})
            self.call("PUT", "/api/network", {"file": self.network})
            self.call("PUT", "/api/simulation-time", {"enabled": False})

    def call(self, method, path, body=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)
        conn.request(method, path, body=json.dumps(body) if body is not None else None,
                     headers={"X-Netsim-Token": self.token, "Content-Type": "application/json"})
        r = conn.getresponse()
        r.read()
        if r.status != 200:
            raise RuntimeError(f"{method} {path}: {r.status}")

    def entries(self, parse):
        """Reads the Trace as it comes: parse=True keeps (arrival, line), parsed
        once the run is over (parsing 32,000 lines/s here made this reader fall
        behind, and its delay counted as Trace lag), else counts rx lines."""
        if self.front_end == "cli":
            for line in self.proc.stdout:
                now = monotonic_us()
                if parse:
                    with self.lock:
                        self.lines.append((now, line))
                    if b'"dir": "tx"' in line:
                        self.first_tx.set()
                else:
                    if RX.search(line):
                        with self.lock:
                            self.lines.append(now)
                    else:
                        self.first_tx.set()
        else:
            conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
            conn.request("GET", f"/api/events?token={self.token}")
            r = conn.getresponse()
            for raw in r:
                if not raw.startswith(b"data:"):
                    continue
                now = monotonic_us()
                data = json.loads(raw[5:])
                if not isinstance(data, list):
                    continue
                for e in data:
                    if e["type"] != "trace":
                        continue
                    entry = e["entry"]
                    with self.lock:
                        self.lines.append((now, entry) if parse else now)
                    if entry["dir"] == "tx":
                        self.first_tx.set()

    def start(self, parse):
        threading.Thread(target=self.entries, args=(parse,), daemon=True).start()
        if self.front_end == "gui":
            time.sleep(0.3)  # the event stream is open
            self.call("POST", "/api/start")
        if not self.first_tx.wait(60):  # the Rest of Bus plays: every ECU under test runs
            raise RuntimeError("netsim did not start playing the Rest of Bus")
        self.go.set()

    def close(self):
        self.stop.set()
        self.proc.send_signal(signal.SIGINT if self.front_end == "cli" else signal.SIGTERM)
        try:
            self.proc.wait(20)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        for proc in self.procs:
            proc.join(5)
            if proc.is_alive():
                proc.kill()


def paced(name, netsim, front_end="cli", seconds=10.0):
    # No garbage collection while measuring: its pauses, over the hundreds of
    # thousands of entries kept, stalled this reader for hundreds of ms, and the
    # Trace lag measured then was this tool's. The entries hold no cycles.
    gc.disable()
    try:
        return _paced(name, netsim, front_end, seconds)
    finally:
        gc.enable()


def _paced(name, netsim, front_end, seconds):
    p = SCENARIOS[name]
    run = Run(netsim, p, front_end, paced_ecu, p["rate"])
    try:
        run.start(parse=True)
        time.sleep(WARM_UP)
        with run.lock:
            skip = len(run.lines)
        cpu0, t0 = cpu_seconds(run.proc.pid), time.monotonic()
        time.sleep(seconds)
        cpu1, t1 = cpu_seconds(run.proc.pid), time.monotonic()
        with run.lock:
            window = run.lines[skip:]
    finally:
        run.close()
    if front_end == "cli":
        window = [(now, json.loads(line)) for now, line in window]
    wall = t1 - t0
    rx = [(now - e["time_us"]) % 2**32 / 1000 for now, e in window if e["dir"] == "rx"]
    tx_times = {}
    for _, e in window:
        if e["dir"] == "tx":
            tx_times.setdefault(e["id"], []).append(e["host_us"])
    periods = sorted((b - a) / 1000 for ts in tx_times.values() for a, b in zip(ts, ts[1:]))
    errors = sorted(abs(x - p["period_ms"]) for x in periods)
    rob = (p["ecus"] - p["under_test"]) * p["frames_per_ecu"]
    rx.sort()
    return {
        "scenario": name, "front_end": front_end,
        "cpu_percent": round(100 * (cpu1 - cpu0) / wall, 1),
        "rx_per_s": round(len(rx) / wall), "rx_target": p["rate"] * p["under_test"],
        "tx_per_s": round(sum(len(ts) for ts in tx_times.values()) / wall), "tx_target": round(rob * 1000 / p["period_ms"]),
        "trace_lag_ms_p50": pct(rx, 50), "trace_lag_ms_p99": pct(rx, 99),
        "rob_period_ms_p50": round(statistics.median(periods), 2) if periods else None,
        "rob_period_ms_p99_error": pct(errors, 99),
        "rob_period_ms_max": round(periods[-1], 2) if periods else None,
    }


def pct(values, p):
    if not values:
        return None
    return round(values[min(len(values) - 1, int(len(values) * p / 100))], 2)


def capacity(netsim, repeat=3, timeout=300.0):
    """The best of `repeat` runs: a flat-out rate varies from run to run, and
    the best one is the least disturbed by the rest of the machine."""
    runs = [capacity_once(netsim, timeout) for _ in range(repeat)]
    best = max(runs, key=lambda r: r["rx_per_s"])
    return {**best, "runs_rx_per_s": [r["rx_per_s"] for r in runs]}


def capacity_once(netsim, timeout):
    p = CAPACITY
    run = Run(netsim, p, "cli", flooding_ecu, p["flood"])
    try:
        run.start(parse=False)
        t0 = time.monotonic()
        deadline = t0 + timeout
        while time.monotonic() < deadline:
            with run.lock:
                n = len(run.lines)
            if n >= p["flood"]:
                break
            time.sleep(0.01)
        t1 = time.monotonic()
    finally:
        run.close()
    return {"scenario": "capacity", "front_end": "cli", "rx_frames": n, "seconds": round(t1 - t0, 3),
            "rx_per_s": round(n / (t1 - t0)), "completed": n >= p["flood"]}


def default_netsim():
    """The release build of this clone (cd rust && cargo build --release)."""
    path = ROOT / "rust" / "target" / "release" / "netsim"
    if not path.exists():
        sys.exit(f"{path} is not built: cd rust && cargo build --release (or give --netsim)")
    return shlex.quote(str(path))


def main():
    parser = argparse.ArgumentParser(description="Run one load scenario against the netsim command; prints one JSON line.")
    parser.add_argument("scenario", choices=list(SCENARIOS) + ["capacity"])
    parser.add_argument("--front-end", choices=["cli", "gui"], default="cli")
    parser.add_argument("--seconds", type=float, default=10.0)
    parser.add_argument("--netsim", default=None, help="the netsim command to judge (default: rust/target/release/netsim)")
    args = parser.parse_args()
    netsim = shlex.split(args.netsim or default_netsim())
    if os.sep in netsim[0]:  # runs start in folders of their own
        netsim[0] = os.path.abspath(netsim[0])
    if args.scenario == "capacity":
        print(json.dumps(capacity(netsim)))
    else:
        print(json.dumps(paced(args.scenario, netsim, args.front_end, args.seconds)))


if __name__ == "__main__":
    main()
