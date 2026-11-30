# SPDX-License-Identifier: Apache-2.0
"""The performance gate (PERF_REWRITE_PLAN.md, Q22): runs the load scenarios
against a netsim command and compares them with bench/baseline.json.

    python bench/compare.py record                    # the baseline, from this machine and this netsim
    python bench/compare.py check [--netsim CMD]      # fails on a regression above 10%; reports the Q1 target
    python bench/compare.py relative --netsim CMD [--reference CMD] [--min-ratio 5]

check fails on a regression of the paced scenarios; the capacity scenario,
whose flat-out rate varies by 20% or more from run to run, is only reported.
check and record run on a developer's machine: timing depends on it, and
the baseline records which machine it came from. relative runs the capacity
scenario on two implementations in turn, on the same machine, and fails when
the first is not at least --min-ratio times faster: noise mostly cancels out, so
CI can run it."""
import argparse
import json
import os
import platform
import shlex
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, os.path.dirname(__file__))
from load import TARGET, capacity, default_netsim, paced  # noqa: E402
from synthetic import ROOT  # noqa: E402

BASELINE = Path(__file__).resolve().parent / "baseline.json"
RUNS = [("small", "cli"), ("medium", "cli"), ("large", "cli"), ("target", "cli"), ("target", "gui")]
TOLERANCE = 0.10
GUI_BATCH_MS = 50  # the GUI sends events in batches of up to 50 ms (ADR 0003)

# For each measure: whether higher is better, and an absolute slack below which a change is noise.
MEASURES = {
    "rx_per_s": (True, 0), "tx_per_s": (True, 0), "cpu_percent": (False, 3.0),
    "trace_lag_ms_p99": (False, 1.0), "rob_period_ms_p99_error": (False, 0.5),
}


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
        results.append(paced(scenario, netsim, front_end, seconds))
    print("... capacity", file=sys.stderr, flush=True)
    results.append(capacity(netsim))
    return results


def key(r):
    return f"{r['scenario']}/{r['front_end']}"


def regressions(base, new):
    out = []
    for measure, (higher_better, slack) in MEASURES.items():
        b, n = base.get(measure), new.get(measure)
        if b is None or n is None:
            continue
        if higher_better and n < b * (1 - TOLERANCE) - slack:
            out.append(f"{measure} {b} -> {n}")
        if not higher_better and n > b * (1 + TOLERANCE) + slack:
            out.append(f"{measure} {b} -> {n}")
    return out


def target_misses(r):
    """What the target scenario misses of Q1: every Frame on time, and the limits of TARGET."""
    misses = []
    if r["rx_per_s"] < 0.99 * r["rx_target"]:
        misses.append(f"rx {r['rx_per_s']}/{r['rx_target']} Frames/s")
    if r["tx_per_s"] < 0.99 * r["tx_target"]:
        misses.append(f"tx {r['tx_per_s']}/{r['tx_target']} Frames/s")
    lag = TARGET["trace_lag_ms_p99"] + (GUI_BATCH_MS if r["front_end"] == "gui" else 0)
    for measure, limit in (("rob_period_ms_p99_error", TARGET["rob_period_ms_p99_error"]),
                           ("trace_lag_ms_p99", lag), ("cpu_percent", TARGET["cpu_percent"])):
        if r[measure] is None or r[measure] > limit:
            misses.append(f"{measure} {r[measure]} > {limit}")
    return misses


def table(results):
    cols = ["cpu_percent", "rx_per_s", "rx_target", "tx_per_s", "tx_target", "trace_lag_ms_p99", "rob_period_ms_p99_error"]
    lines = ["| scenario | " + " | ".join(cols) + " |", "|---" * (len(cols) + 1) + "|"]
    for r in results:
        if r["scenario"] == "capacity":
            lines.append(f"| capacity | {r['rx_per_s']} Frames/s traced, flat out |" + " |" * (len(cols) - 1))
        else:
            lines.append(f"| {key(r)} | " + " | ".join(str(r.get(c)) for c in cols) + " |")
    return "\n".join(lines)


def commit():
    try:
        return subprocess.run(["git", "rev-parse", "--short", "HEAD"], capture_output=True, text=True, cwd=ROOT).stdout.strip()
    except OSError:
        return None


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("mode", choices=["record", "check", "relative"])
    parser.add_argument("--netsim", default=None, help="the netsim command to judge (default: this Python's netsim)")
    parser.add_argument("--reference", default=None, help="relative: the command to compare with (default: this Python's netsim)")
    parser.add_argument("--min-ratio", type=float, default=5.0)
    parser.add_argument("--seconds", type=float, default=10.0)
    parser.add_argument("--require-target", action="store_true", help="check: also fail when the target scenario misses Q1")
    args = parser.parse_args()
    netsim = shlex.split(args.netsim or default_netsim())
    if os.sep in netsim[0]:  # runs start in folders of their own
        netsim[0] = os.path.abspath(netsim[0])

    if args.mode == "relative":
        reference = shlex.split(args.reference or default_netsim())
        mine, theirs = capacity(netsim), capacity(reference)
        ratio = mine["rx_per_s"] / max(theirs["rx_per_s"], 1)
        print(f"capacity: {mine['rx_per_s']} Frames/s against {theirs['rx_per_s']}: {ratio:.1f}x (at least {args.min_ratio}x)")
        sys.exit(0 if ratio >= args.min_ratio and mine["completed"] else 1)

    results = measure(netsim, args.seconds)
    print(table(results))
    if args.mode == "record":
        BASELINE.write_text(json.dumps({"machine": machine(), "netsim": args.netsim or "python", "commit": commit(),
                                        "seconds": args.seconds, "results": results}, indent=1) + "\n")
        print(f"recorded {BASELINE.name}")
        return

    baseline = json.loads(BASELINE.read_text())
    if baseline["machine"] != machine():
        print(f"warning: the baseline comes from another machine ({baseline['machine']}): its numbers do not compare")
    base = {key(r): r for r in baseline["results"]}
    failed = False
    for r in results:
        found = regressions(base[key(r)], r) if key(r) in base else ["not in the baseline"]
        if r["scenario"] == "capacity":  # a flat-out rate varies by 20% or more: for information, and for `relative`
            b = base.get(key(r), {}).get("rx_per_s")
            print(f"info capacity: {r['rx_per_s']} Frames/s (baseline {b}; runs {r.get('runs_rx_per_s')})")
            continue
        print(f"{'FAIL' if found else 'ok  '} {key(r)}" + (": " + "; ".join(found) if found else ""))
        failed |= bool(found)
    for r in results:
        if r["scenario"] == "target":
            misses = target_misses(r)
            print(f"target {r['front_end']}: " + ("meets Q1" if not misses else "misses Q1: " + "; ".join(misses)))
            failed |= bool(misses) and args.require_target
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
