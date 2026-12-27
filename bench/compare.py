# SPDX-License-Identifier: Apache-2.0
"""The performance gate: runs the load scenarios against a netsim command and
compares them with bench/baseline.json.

    python3 bench/compare.py record                   # the baseline, from this machine and this netsim
    python3 bench/compare.py check [--netsim CMD]     # fails when a scenario costs over 10% more CPU time; reports the target
    python3 bench/compare.py floor [--netsim CMD]     # fails below FLOOR Frames/s flat out (CI)

check judges the CPU time of the realistic scenarios, and that no Frame is
missing. How fast they and the capacity scenario go varies by 20% or more from
run to run: it is only reported. check and record run on a developer's machine:
timing depends on it, and the baseline records which machine it came from. floor
runs the capacity scenario and fails below a fixed minimum: loose enough for
shared runners (CI), tight enough to catch netsim becoming several times slower."""
import argparse
import json
import os
import platform
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, os.path.dirname(__file__))
from load import TARGET, capacity, netsim_command, realistic  # noqa: E402
from synthetic import ROOT  # noqa: E402

BASELINE = Path(__file__).resolve().parent / "baseline.json"
RUNS = [("small", "cli"), ("medium", "cli"), ("large", "cli"), ("target", "cli"), ("target", "gui")]
TOLERANCE, SLACK_MS = 0.10, 10.0  # of the CPU time: a smaller change is noise
FLOOR = 175_000  # Frames/s


def machine():
    cpu = "unknown"
    try:
        with open("/proc/cpuinfo") as f:
            cpu = next(line.split(":", 1)[1].strip() for line in f if line.startswith("model name"))
    except (OSError, StopIteration):
        pass
    return {"cpu": cpu, "cores": os.cpu_count(), "kernel": platform.release(), "host": platform.node()}


def measure(netsim, seconds):
    results = []
    for scenario, front_end in RUNS:
        print(f"... {scenario} ({front_end})", file=sys.stderr, flush=True)
        results.append(realistic(scenario, netsim, front_end, seconds))
    print("... capacity", file=sys.stderr, flush=True)
    results.append(capacity(netsim))
    return results


def key(r):
    return f"{r['scenario']}/{r['front_end']}"


def regressions(base, new):
    b, n = base["cpu_ms_per_s"], new["cpu_ms_per_s"]
    out = [f"cpu_ms_per_s {b} -> {n}"] if n > b * (1 + TOLERANCE) + SLACK_MS else []
    return out + ([f"{new['missing']} Frames missing"] if new.get("missing") else [])


def table(results):
    lines = ["| scenario | CPU, ms per s of simulation time | times real time | Frames missing |", "|---|---|---|---|"]
    for r in results:
        if r["scenario"] == "capacity":
            lines.append(f"| capacity | {r['frames_per_s']} Frames/s traced, flat out | | {r['missing']} |")
        else:
            lines.append(f"| {key(r)} | {r['cpu_ms_per_s']} | {r['times_real_time']} | {r.get('missing', '')} |")
    return "\n".join(lines)


def commit():
    try:
        return subprocess.run(["git", "rev-parse", "--short", "HEAD"], capture_output=True, text=True, cwd=ROOT).stdout.strip()
    except OSError:
        return None


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("mode", choices=["record", "check", "floor"])
    parser.add_argument("--netsim", default=None, help="the netsim command to judge (default: rust/target/release/netsim)")
    parser.add_argument("--seconds", type=int, default=10, help="of simulation time, for each scenario (default 10)")
    parser.add_argument("--require-target", action="store_true", help="check: also fail when the target scenario misses the target")
    args = parser.parse_args()
    netsim = netsim_command(args.netsim)

    if args.mode == "floor":
        r = capacity(netsim)
        print(f"capacity: {r['frames_per_s']} Frames/s (at least {FLOOR}; runs {r['runs']}), {r['missing']} Frames missing")
        sys.exit(0 if r["frames_per_s"] >= FLOOR and not r["missing"] else 1)

    results = measure(netsim, args.seconds)
    print(table(results))
    if args.mode == "record":
        BASELINE.write_text(json.dumps({"machine": machine(), "netsim": args.netsim or "rust/target/release/netsim", "commit": commit(),
                                        "seconds": args.seconds, "results": results}, indent=1) + "\n")
        print(f"recorded {BASELINE.name}")
        return

    baseline = json.loads(BASELINE.read_text())
    if baseline["machine"] != machine():
        print(f"warning: the baseline comes from another machine ({baseline['machine']}): its numbers do not compare")
    base = {key(r): r for r in baseline["results"]}
    failed = False
    for r in results:
        if r["scenario"] == "capacity":
            b = base.get(key(r), {}).get("frames_per_s")
            print(f"info capacity: {r['frames_per_s']} Frames/s (baseline {b}; runs {r['runs']})")
            continue
        found = regressions(base[key(r)], r) if key(r) in base else ["not in the baseline"]
        print(f"{'FAIL' if found else 'ok  '} {key(r)}" + (": " + "; ".join(found) if found else ""))
        failed |= bool(found)
        if r["scenario"] == "target":
            limit = TARGET["cpu_ms_per_s"]
            meets = r["cpu_ms_per_s"] <= limit
            print(f"target {r['front_end']}: {'meets' if meets else 'misses'} {limit} ms per s")
            failed |= not meets and args.require_target
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
