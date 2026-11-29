# SPDX-License-Identifier: Apache-2.0
"""Synthetic networks and ECU Manifests for the benchmarks and the parity check."""
import json
import os
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def openeac_dir():
    return Path(os.environ.get("OPENEAC_DIR", ROOT.parent / "openEaC")).resolve()


def network_star():
    return openeac_dir() / "domains" / "communication" / "network.star"


def synthetic_network(folder, ecus, frames_per_ecu, signals_per_frame, period_ms):
    """A network on one bus "Bus": ECUs E0..En, each sending frames_per_ecu
    8-byte periodic Frames (ids from 0x100) of signals_per_frame 8-bit Signals,
    byte orders alternating, the first one signed, linear (factor 0.5)."""
    names = [f"E{i}" for i in range(ecus)]
    lines = [f'load("{network_star()}", "bus", "frame", "linear", "network", "signal")', "FRAMES = []"]
    can_id = 0x100
    for e in names:
        receivers = ", ".join(repr(x) for x in names if x != e)
        for f in range(frames_per_ecu):
            sigs = []
            for s in range(signals_per_frame):
                order = "big" if s % 2 else "little"
                sigs.append(
                    f'signal(name = "S_{e}_{f}_{s}", start_bit = {s * 8}, bits = 8, byte_order = "{order}",'
                    f' signed = {"True" if s == 0 else "False"}, conversion = linear(factor = 0.5, unit = "u"),'
                    f" receivers = [{receivers}])"
                )
            lines.append(
                f'FRAMES.append(frame(name = "F_{e}_{f}", bus = "Bus", id = {can_id}, sender = "{e}",'
                f' period_ms = {period_ms}, signals = [{", ".join(sigs)}]))'
            )
            can_id += 1
    lines.append(
        f'NET = network(language = 1, contributor = "oem", buses = [bus(name = "Bus")], ecus = {names!r}, frames = FRAMES)'
    )
    path = os.path.join(folder, "synthetic.star")
    with open(path, "w") as out:
        out.write("\n".join(lines) + "\n")
    return path


def manifest(folder, name, ecu, channels, network=None, value=None):
    """An ECU Manifest without a command (always attached to). channels: {bus: socket}."""
    body = {"format": "netsim-ecu/1", "application": name, "ecu": ecu,
            "channels": [{"bus": b, "kind": "can", "socket": s} for b, s in channels.items()]}
    if network is not None:
        body["network"] = {"file": str(network), **({"value": value} if value else {})}
    path = os.path.join(folder, f"{name}.ecu.json")
    with open(path, "w") as out:
        json.dump(body, out)
    return path
