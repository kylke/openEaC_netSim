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


def bus_name(index, buses):
    return "Bus" if buses == 1 else f"Bus{index}"


def bus_of(ecu_index, buses):
    """The bus ECU E<ecu_index> is on: ECUs go round the buses in turn."""
    return bus_name(ecu_index % buses, buses)


def synthetic_network(folder, ecus, frames_per_ecu, signals_per_frame, period_ms, buses=1, bitrate=None):
    """A network of ECUs E0..En on `buses` buses ("Bus", or Bus0..Busk; ECU i on
    bus i % buses). Each ECU sends frames_per_ecu 8-byte periodic Frames (ids
    from 0x100, E0's first) of signals_per_frame 8-bit Signals, byte orders
    alternating, the first one signed, linear (factor 0.5), received by the other
    ECUs on its bus. bitrate: the buses' (default: the model's)."""
    names = [f"E{i}" for i in range(ecus)]
    lines = [f'load("{network_star()}", "bus", "frame", "linear", "network", "signal")', "FRAMES = []"]
    can_id = 0x100
    for i, e in enumerate(names):
        bus = bus_of(i, buses)
        receivers = ", ".join(repr(x) for j, x in enumerate(names) if x != e and bus_of(j, buses) == bus)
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
                f'FRAMES.append(frame(name = "F_{e}_{f}", bus = "{bus}", id = {can_id}, sender = "{e}",'
                f' period_ms = {period_ms}, signals = [{", ".join(sigs)}]))'
            )
            can_id += 1
    rate = f", bitrate = {bitrate}" if bitrate else ""
    bus_list = ", ".join(f'bus(name = "{bus_name(k, buses)}"{rate})' for k in range(buses))
    lines.append(
        f"NET = network(language = 1, contributor = \"oem\", buses = [{bus_list}], ecus = {names!r}, frames = FRAMES)"
    )
    path = os.path.join(folder, "synthetic.star")
    with open(path, "w") as out:
        out.write("\n".join(lines) + "\n")
    return path


def frame_ids(ecu_index, frames_per_ecu):
    """The ids of ECU E<ecu_index>'s Frames."""
    return [0x100 + ecu_index * frames_per_ecu + f for f in range(frames_per_ecu)]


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
