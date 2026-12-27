# SPDX-License-Identifier: Apache-2.0
"""Load scenarios, run against the `netsim` command as a black box: how fast a
Simulation goes, and what it costs. Python's standard library only.

    python3 bench/load.py medium                      # one scenario, prints one JSON line
    python3 bench/load.py target --front-end gui      # against rust/target/release/netsim (the default)
    python3 bench/load.py capacity --netsim CMD       # another netsim command

A realistic load (small, medium, large, target): fake ECUs, each in a process of
its own, send at a fixed rate of simulation time; netsim plays the Rest of Bus
around them, as fast as it can. It measures netsim's CPU time for each second of
simulation time, how many times faster than real time the Simulation goes (with
these ECUs: real ones, on an emulator, are slower), and that every Frame is in
the Trace.

The capacity scenario: one ECU sends as many Frames in a Step as fill many
buses; it measures how many Frames/s netsim traces.

Front ends: cli (`netsim rest-of-bus --format jsonl`, its stdout read here) or
gui (`netsim gui`, its event stream read here, as a browser would)."""
import argparse
import http.client
import json
import multiprocessing
import os
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(__file__))
from synthetic import ROOT, bus_of, frame_ids, manifest, synthetic_network  # noqa: E402
from wire import frame, serve  # noqa: E402

# ECUs in the network, buses, Frames per ECU, Signals per Frame, period (ms),
# ECUs under test (E0.., going round the buses), and the Frames/s each one sends.
SCENARIOS = {
    # a fifth of a 500 kbit/s bus: 400 Frames/s from the ECU under test, 400 from the Rest of Bus
    "small": dict(ecus=2, buses=1, frames_per_ecu=4, signals=4, period_ms=10, under_test=1, rate=400),
    # a full 500 kbit/s bus (about 4000 Frames/s): 2000 from the ECU under test, 2000 from the Rest of Bus
    "medium": dict(ecus=5, buses=1, frames_per_ecu=5, signals=8, period_ms=10, under_test=1, rate=2000),
    # a full 1 Mbit/s bus (about 8000 Frames/s): 4 ECUs under test of 1000 Frames/s each (each one's
    # given to the 3 others), 4000 from the Rest of Bus
    "large": dict(ecus=8, buses=1, frames_per_ecu=5, signals=8, period_ms=10, under_test=4, rate=1000),
    # the target: 4 full 1 Mbit/s buses, 32000 Frames/s in all; on each bus 2 ECUs under test
    # of 2000 Frames/s (given to each other) and 4000 from the Rest of Bus (2 ECUs x 20 Frames x 100/s)
    "target": dict(ecus=16, buses=4, frames_per_ecu=20, signals=8, period_ms=10, under_test=8, rate=2000),
}
# Capacity: a 200-Frame network on one bus, 1 ECU under test that sends `flood` Frames in all.
CAPACITY = dict(ecus=8, buses=1, frames_per_ecu=25, signals=8, period_ms=10, under_test=1, flood=200_000, steps=100)

# What is asked of the target scenario: that it could run at real time on one core.
TARGET = {"cpu_ms_per_s": 1000}
DATA = bytes(range(1, 9))


def cpu_seconds(pid):
    """User + system CPU time of a process and its threads, from /proc."""
    with open(f"/proc/{pid}/stat") as f:
        fields = f.read().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def steady_ecu(pipe_in, pipe_out, ids, rate):
    """Sends `rate` Frames in each second of its time, cycling through ids."""
    def frames(step):
        first, last = step * rate // 1000, (step + 1) * rate // 1000
        return b"".join(frame(ids[k % len(ids)], DATA, step * 1000 + 100) for k in range(first, last))
    serve(pipe_in, pipe_out, frames)


def flooding_ecu(pipe_in, pipe_out, ids, count):
    """Sends `count` Frames in the first CAPACITY["steps"] Steps, made before it answers."""
    steps = CAPACITY["steps"]
    blocks = [b"".join(frame(ids[k % len(ids)], DATA, step * 1000 + 100) for k in range(count // steps)) for step in range(steps)]
    serve(pipe_in, pipe_out, lambda step: blocks[step] if step < steps else b"")


class Load:
    """A scenario's network and its fake ECUs, running."""

    def __init__(self, p, ecu, ecu_args):
        self.folder = tempfile.mkdtemp(prefix="netsim-load-")
        self.network = synthetic_network(self.folder, p["ecus"], p["frames_per_ecu"], p["signals"], p["period_ms"],
                                         buses=p["buses"], bitrate=1_000_000)
        self.manifests, self.ecus = [], []
        for u in range(p["under_test"]):
            self.manifests.append(manifest(self.folder, f"e{u}", f"E{u}", bus_of(u, p["buses"])))
            pipes = [os.path.join(self.folder, f"e{u}.step.{way}") for way in ("in", "out")]
            proc = multiprocessing.get_context("spawn").Process(
                target=ecu, args=(*pipes, frame_ids(u, p["frames_per_ecu"]), ecu_args), daemon=True)
            proc.start()
            self.ecus.append(proc)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        for proc in self.ecus:
            proc.kill()
            proc.join()
        shutil.rmtree(self.folder, ignore_errors=True)


def run_cli(netsim, load, seconds):
    """Runs that much simulation time; from the first line of the Trace to the
    last: (the host's seconds, netsim's CPU seconds, rx Frames, tx Frames)."""
    args = ["rest-of-bus", "--network", load.network, "--format", "jsonl", "--duration", str(seconds)]
    for m in load.manifests:
        args += ["--manifest", m]
    proc = subprocess.Popen(netsim + args, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=load.folder)
    rx = tx = 0
    begun = None
    for line in proc.stdout:
        if begun is None:
            begun, cpu = time.monotonic(), cpu_seconds(proc.pid)
        if line.startswith(b'{"dir": "rx"'):
            rx += 1
        else:
            tx += 1
    ended = time.monotonic()
    _, status, usage = os.wait4(proc.pid, 0)
    proc.returncode = os.waitstatus_to_exitcode(status)
    if proc.returncode != 0 or begun is None:
        raise RuntimeError(f"netsim ended with status {proc.returncode}")
    return ended - begun, usage.ru_utime + usage.ru_stime - cpu, rx, tx


class Gui:
    """`netsim gui` on a load, its event stream read as a browser would."""

    def __init__(self, netsim, load):
        self.proc = subprocess.Popen(netsim + ["gui", "--no-browser", "--port", "0"], stdout=subprocess.DEVNULL,
                                     stderr=subprocess.PIPE, cwd=load.folder, text=True)
        url = self.proc.stderr.readline().split("GUI at ", 1)[1].strip()
        self.port = int(url.split("127.0.0.1:", 1)[1].split("/", 1)[0])
        self.token = url.split("#token=", 1)[1]
        for reader in (self.proc.stderr.read, self.read_events):
            threading.Thread(target=reader, daemon=True).start()

    def start(self, load):
        for m in load.manifests:
            self.call("POST", "/api/ecus", {"manifest": m})
        self.call("PUT", "/api/network", {"file": load.network})
        self.call("PUT", "/api/pace", {"pace": "fastest"})
        self.call("POST", "/api/start")

    def read_events(self):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        conn.request("GET", f"/api/events?token={self.token}")
        response = conn.getresponse()
        try:
            while response.read1(1 << 20):
                pass
        except (OSError, http.client.HTTPException):
            pass  # netsim ended

    def call(self, method, path, body=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)
        conn.request(method, path, body=json.dumps(body) if body is not None else None,
                     headers={"X-Netsim-Token": self.token, "Content-Type": "application/json"})
        response = conn.getresponse()
        answer = json.loads(response.read())
        if response.status != 200:
            raise RuntimeError(f"{method} {path}: {answer}")
        return answer

    def now(self):
        """(the host's time, netsim's CPU time, simulation time), in seconds."""
        clock = self.call("GET", "/api/state")["clock"]
        return time.monotonic(), cpu_seconds(self.proc.pid), clock["time_us"] / 1e6 if clock else 0.0

    def close(self):
        self.proc.send_signal(signal.SIGTERM)
        try:
            self.proc.wait(20)
        except subprocess.TimeoutExpired:
            self.proc.kill()


def run_gui(netsim, load, seconds):
    """At least that much simulation time: (simulation time, the host's seconds, netsim's CPU seconds)."""
    gui = Gui(netsim, load)
    try:
        gui.start(load)
        deadline = time.monotonic() + 60 + 20 * seconds
        first = None
        while time.monotonic() < deadline:
            now = gui.now()
            if first is None:
                first = now if now[2] > 0 else None
            elif now[2] - first[2] >= seconds:
                return now[2] - first[2], now[0] - first[0], now[1] - first[1]
            time.sleep(0.02)
        raise RuntimeError("the Simulation is too slow, or did not start")
    finally:
        gui.close()


def realistic(name, netsim, front_end="cli", seconds=10):
    p = SCENARIOS[name]
    result = {"scenario": name, "front_end": front_end}
    with Load(p, steady_ecu, p["rate"]) as load:
        if front_end == "cli":
            wall, cpu, rx, tx = run_cli(netsim, load, seconds)
            sent = p["rate"] * p["under_test"] * seconds
            played = (p["ecus"] - p["under_test"]) * p["frames_per_ecu"] * 1000 // p["period_ms"] * seconds
            result["missing"] = sent - rx + played - tx
            ran = seconds
        else:
            ran, wall, cpu = run_gui(netsim, load, seconds)
    return {**result, "cpu_ms_per_s": round(1000 * cpu / ran, 1), "times_real_time": round(ran / wall, 1)}


def capacity(netsim, repeat=3):
    """The best of `repeat` runs: a flat-out rate varies from run to run, and
    the best one is the least disturbed by the rest of the machine."""
    p = CAPACITY
    runs = []
    for _ in range(repeat):
        with Load(p, flooding_ecu, p["flood"]) as load:
            wall, _, rx, _ = run_cli(netsim, load, (p["steps"] + 10) / 1000)
            runs.append((round(rx / wall), p["flood"] - rx))
    return {"scenario": "capacity", "front_end": "cli", "frames_per_s": max(r[0] for r in runs),
            "missing": sum(r[1] for r in runs), "runs": [r[0] for r in runs]}


def default_netsim():
    """The release build of this clone (cd rust && cargo build --release)."""
    path = ROOT / "rust" / "target" / "release" / "netsim"
    if not path.exists():
        sys.exit(f"{path} is not built: cd rust && cargo build --release (or give --netsim)")
    return shlex.quote(str(path))


def netsim_command(text):
    netsim = shlex.split(text or default_netsim())
    if os.sep in netsim[0]:  # runs start in folders of their own
        netsim[0] = os.path.abspath(netsim[0])
    return netsim


def main():
    parser = argparse.ArgumentParser(description="Run one load scenario against the netsim command; prints one JSON line.")
    parser.add_argument("scenario", choices=list(SCENARIOS) + ["capacity"])
    parser.add_argument("--front-end", choices=["cli", "gui"], default="cli")
    parser.add_argument("--seconds", type=int, default=10, help="of simulation time (default 10)")
    parser.add_argument("--netsim", default=None, help="the netsim command to judge (default: rust/target/release/netsim)")
    args = parser.parse_args()
    netsim = netsim_command(args.netsim)
    if args.scenario == "capacity":
        print(json.dumps(capacity(netsim)))
    else:
        print(json.dumps(realistic(args.scenario, netsim, args.front_end, args.seconds)))


if __name__ == "__main__":
    main()
