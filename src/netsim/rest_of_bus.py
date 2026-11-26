# SPDX-License-Identifier: Apache-2.0
"""Rest of Bus: the ECUs of a network other than the ECU under test, sending
their Frames as the network says. The protocol gives the Bus Side no bus time
(versions 1 and 2), so periods run on the host clock."""
import threading
import time

from .codec import encode


def next_due(due, period, now):
    """When a periodic Frame sent at `due` goes out next: one period later, with
    no drift; when the host fell more than a period behind, one period from now
    (the missed sends are skipped, not sent as a burst)."""
    due += period
    return due if due > now else now + period


class RestOfBus:
    """Sends every Frame that an ECU other than `ecu` (an ECU name, or a set of
    them: the ECUs under test) sends on the buses in channels (bus name ->
    BusChannel, or anything with its send()): periodic and mixed Frames every period_ms,
    starting at once; on-change Frames once at start, with their Signals' initial
    values; on-change and mixed Frames again when a Signal changes value (set())."""

    def __init__(self, network, ecu, channels):
        self.network = network
        self.ecu = ecu
        self.ecus = {ecu} if isinstance(ecu, str) else set(ecu)
        self.channels = channels
        self.frames = [f for f in network.frames.values() if f["sender"] not in self.ecus and f["bus"] in channels]
        self.values = {s["name"]: s["init"] for f in self.frames for s in f["pdu"]["signals"]}
        self.silent = set()  # ECU names
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._thread = None
        self.error = None  # what stopped the sending (e.g. the channel closed)

    def set(self, **values):
        """Writes Signal values; on-change and mixed Frames go out when one changes."""
        changed = set()
        with self._lock:
            for name, value in values.items():
                if name not in self.values:
                    raise KeyError(f"{name} is not a Signal sent by the Rest of Bus")
                if self.values[name] != value:
                    changed.add(self.network.frame_of[name]["name"])
                self.values[name] = value
        for f in self.frames:
            if f["name"] in changed and f["pdu"]["send"] in ("on_change", "mixed"):
                self._send(f)

    def silence(self, ecu):
        self.silent.add(ecu)

    def resume(self, ecu):
        self.silent.discard(ecu)

    def _send(self, f):
        if f["sender"] in self.silent:
            return
        with self._lock:
            data = encode(f, {s["name"]: self.values[s["name"]] for s in f["pdu"]["signals"]})
        self.channels[f["bus"]].send(f["id"], data)

    def _run(self):
        try:
            for f in self.frames:
                if f["pdu"]["send"] == "on_change":
                    self._send(f)
            start = time.monotonic()
            periodic = [f for f in self.frames if f["pdu"]["send"] in ("periodic", "mixed")]
            due = {f["name"]: start for f in periodic}
            while not self._stop.is_set():
                for f in periodic:
                    now = time.monotonic()
                    if now >= due[f["name"]]:
                        self._send(f)
                        due[f["name"]] = next_due(due[f["name"]], f["pdu"]["period_ms"] / 1000.0, now)
                next_time = min(due.values(), default=time.monotonic() + 0.1)
                self._stop.wait(max(0.0, next_time - time.monotonic()))
        except OSError as error:  # the ECU side went away
            self.error = error

    def start(self):
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()
        return self

    def stop(self):
        self._stop.set()
        if self._thread is not None:
            self._thread.join()
