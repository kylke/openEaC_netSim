# SPDX-License-Identifier: Apache-2.0
"""Load scenarios (PERF_REWRITE_PLAN.md). Realistic loads: fake ECU sides send at a fixed rate (as an ECU does), the
Rest of Bus plays the other ECUs' periodic Frames. For `seconds`, measures
netsim's CPU use, the rates it achieves, the Rest of Bus's period jitter, and
how far behind the Trace is (host time of the entry minus when the ECU side
wrote the Frame)."""
import argparse
import json
import multiprocessing
import os
import socket
import statistics
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(__file__))
from synthetic import ROOT, manifest, synthetic_network  # noqa: E402

sys.path.insert(0, str(ROOT / "src"))
from netsim import SetupEcu, SimulationSetup  # noqa: E402
from netsim.channel import cobs_encode, frame_record  # noqa: E402

TICK = 0.005  # the ECU sides write every 5 ms


def paced_ecu(path, ids, rate, ready, go, stop):
    """The ECU side of one Bus Channel, in a process of its own (its CPU is not
    netsim's): a hello, then `rate` Frames/s cycling through ids; time_us
    carries the host's monotonic time in µs (mod 2^32), so the Trace's lag can
    be measured."""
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
    client.sendall(cobs_encode(bytes([0, 2, 0])))
    go.wait()
    sent, start, k = 0, time.monotonic(), 0
    while not stop.is_set():
        due = int((time.monotonic() - start) * rate) - sent
        if due > 0:
            now_us = int(time.monotonic() * 1e6) & 0xFFFFFFFF
            chunk = b"".join(cobs_encode(frame_record(ids[(k + i) % len(ids)], bytes(range(1, 9)), time_us=now_us)) for i in range(due))
            k += due
            try:
                client.sendall(chunk)
            except OSError:
                return
            sent += due
        time.sleep(TICK)
    client.close()


# ECUs in the network (one bus), Frames per ECU, Signals per Frame, period; ECUs under test and the rate each sends
SCENARIOS = {
    # a small body network, a fifth of a 500 kbit/s bus: 400 Frames/s from the ECU under test, 400 from the Rest of Bus
    "small": dict(ecus=2, frames_per_ecu=4, signals=4, period_ms=10, under_test=1, rate=400),
    # a full 500 kbit/s bus (about 4000 Frames/s): 2000 from the ECU under test, 2000 from the Rest of Bus (20 Frames every 10 ms)
    "medium": dict(ecus=5, frames_per_ecu=5, signals=8, period_ms=10, under_test=1, rate=2000),
    # a full 1 Mbit/s bus (about 8000 Frames/s) with 4 ECUs under test of 1000 Frames/s each (each forwarded to the 3 others), 4000 from the Rest of Bus
    "large": dict(ecus=8, frames_per_ecu=5, signals=8, period_ms=10, under_test=4, rate=1000),
}


def run(name, front_end="cli", seconds=10.0):
    p = SCENARIOS[name]
    folder = tempfile.mkdtemp(prefix=f"ns-{name}-")
    net = synthetic_network(folder, p["ecus"], p["frames_per_ecu"], p["signals"], p["period_ms"])
    ctx = multiprocessing.get_context("spawn")
    go, stop = ctx.Event(), ctx.Event()
    procs, ecus = [], []
    for u in range(p["under_test"]):
        ids = [0x100 + u * p["frames_per_ecu"] + f for f in range(p["frames_per_ecu"])]
        sock = os.path.join(folder, f"E{u}.sock")
        ready = ctx.Event()
        proc = ctx.Process(target=paced_ecu, args=(sock, ids, p["rate"], ready, go, stop), daemon=True)
        proc.start()
        ready.wait(30)
        procs.append(proc)
        ecus.append(SetupEcu(manifest(folder, f"e{u}", f"E{u}", {"Bus": sock}), attach=True))
    setup = SimulationSetup(tuple(ecus), net, "NET", True)
    simulation = setup.create()

    lags, tx_times, counts = [], {}, {"rx": 0, "tx": 0}
    lock = threading.Lock()
    sink = open(os.devnull, "w")

    def account(entry):
        counts[entry["dir"]] += 1
        if entry["dir"] == "rx":
            lags.append(((int(time.monotonic() * 1e6) & 0xFFFFFFFF) - entry["time_us"]) / 1000.0)
        else:
            tx_times.setdefault(entry["id"], []).append(entry["host_us"])

    if front_end == "cli":
        def listener(event):
            if event["type"] == "trace":
                line = json.dumps(event["entry"])
                with lock:
                    sink.write(line + "\n")
                    account(event["entry"])
        simulation.subscribe(listener)
    else:
        import queue
        from netsim.gui.workspace import Workspace
        ws = Workspace(setup)
        q = queue.SimpleQueue()
        ws.subscribe(q.put)
        stop_browser = threading.Event()

        def listener(event):
            ws._on_simulation(event)
            if event["type"] == "trace":
                with lock:
                    account(event["entry"])
        simulation.subscribe(listener)

        def browser():
            while not stop_browser.is_set():
                time.sleep(0.05)
                batch = []
                while not q.empty():
                    batch.append(q.get_nowait())
                if batch:
                    json.dumps(batch)
        threading.Thread(target=browser, daemon=True).start()

    simulation.start()
    go.set()
    cpu0, t0 = time.process_time(), time.monotonic()
    time.sleep(seconds)
    cpu1, t1 = time.process_time(), time.monotonic()
    with lock:
        rx, tx = counts["rx"], counts["tx"]
        lag = sorted(lags[len(lags) // 10:])  # after the first tenth: settled
        periods = [b - a for ts in tx_times.values() for a, b in zip(ts, ts[1:])]
    stop.set()
    simulation.stop()
    for proc in procs:
        proc.join(5)
    wall = t1 - t0
    target_rx = p["rate"] * p["under_test"]
    rob_frames = (p["ecus"] - p["under_test"]) * p["frames_per_ecu"]
    target_tx = rob_frames * 1000 / p["period_ms"]
    return {
        "scenario": name, "front_end": front_end,
        "cpu_percent": round(100 * (cpu1 - cpu0) / wall),
        "rx_per_s": round(rx / wall), "rx_target": target_rx,
        "tx_per_s": round(tx / wall), "tx_target": round(target_tx),
        "trace_lag_ms_p50": round(lag[len(lag) // 2], 2) if lag else None,
        "trace_lag_ms_p99": round(lag[int(len(lag) * 0.99)], 2) if lag else None,
        "rob_period_ms_p50": round(statistics.median(periods) / 1000, 2) if periods else None,
        "rob_period_ms_max": round(max(periods) / 1000, 2) if periods else None,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Run one load scenario against the Python netsim library; prints one JSON line.")
    parser.add_argument("scenario", choices=list(SCENARIOS))
    parser.add_argument("--front-end", choices=["cli", "gui"], default="cli")
    parser.add_argument("--seconds", type=float, default=10.0)
    args = parser.parse_args()
    print(json.dumps(run(args.scenario, args.front_end, args.seconds)))
