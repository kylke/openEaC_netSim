# SPDX-License-Identifier: Apache-2.0
"""The Trace: each Frame seen on a Bus Channel, decoded into its Signals.
Frames the ECU sends ("rx") carry their ECU time (time_us); Frames sent to it
("tx") carry none (the protocol sends 0), so they show the host time since the
Trace started."""
import json
import sys
import threading
import time

from .codec import decode, physical


def number(value):
    """A physical value as text: no float noise (0.01 * 5000 is 50, not 50.00000001)."""
    if isinstance(value, float):
        return f"{value:.10g}"
    return str(value)


def signal_text(signal, raw):
    value = physical(signal, raw)
    c = signal["conversion"]
    unit = c["unit"] if c is not None and c["kind"] == "linear" else ""
    return f"{signal['name']}={number(value)}" + (f" {unit}" if unit else "")


class Trace:
    """Writes one line per Frame to out, as text or JSON lines. ecu: the ECU
    under test, if any: an rx Frame the network gives to another sender is
    flagged."""

    def __init__(self, network, out=None, format="text", ecu=None, start=None):
        self.network = network
        self.out = out if out is not None else sys.stdout
        self.format = format
        self.ecu = ecu
        self.start = time.monotonic() if start is None else start
        self._lock = threading.Lock()

    def received(self, bus, frame):
        self._write("rx", bus, frame)

    def sent(self, bus, frame):
        self._write("tx", bus, frame)

    def entry(self, direction, bus, frame, ecu=None):
        """The fields of one line of the Trace. ecu: the ECU under test that sent
        an rx Frame (default: the Trace's)."""
        ecu = ecu if ecu is not None else self.ecu
        f = None if frame.extended else self.network.frame_by_id(bus, frame.can_id)
        problem = None
        values = {}
        if f is None:
            problem = "unknown"
        else:
            if len(frame.data) != f["length"]:
                problem = f"length {len(frame.data)}, expected {f['length']}"
            if direction == "rx" and ecu is not None and f["sender"] != ecu:
                problem = (problem + "; " if problem else "") + f"sent by {f['sender']} in the network"
            values = decode(f, frame.data)
        return {
            "dir": direction,
            "bus": bus,
            "ecu": ecu if direction == "rx" else None,
            "id": frame.can_id,
            "extended": frame.extended,
            "name": f["name"] if f is not None else None,
            "time_us": frame.time_us if direction == "rx" else None,
            "host_us": round((frame.host_time - self.start) * 1e6),
            "data": frame.data.hex(),
            "signals": values,
            "physical": {n: physical(self.network.signals[n], v) for n, v in values.items()},
            "problem": problem,
        }

    def text(self, e):
        clock = f"ecu {e['time_us']:>10} us" if e["dir"] == "rx" else f"host {e['host_us']:>9} us"
        ident = f"0x{e['id']:08x}" if e["extended"] else f"0x{e['id']:03x}"
        line = f"{clock}  {e['dir']} {e['bus']} {ident}"
        if e["name"] is None:
            line += f"  {e['data'] or '-'}"
        else:
            line += f" {e['name']}  " + " ".join(signal_text(self.network.signals[n], v) for n, v in e["signals"].items())
        if e["problem"]:
            line += f"  [{e['problem']}]"
        return line.rstrip()

    def _write(self, direction, bus, frame):
        e = self.entry(direction, bus, frame)
        line = json.dumps(e) if self.format == "jsonl" else self.text(e)
        with self._lock:
            self.out.write(line + "\n")
            self.out.flush()
