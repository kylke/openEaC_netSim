# SPDX-License-Identifier: Apache-2.0
"""What the GUI edits and runs: a SimulationSetup (its ECUs under test, its
network), the Simulation made from it, and the history of its Trace. No HTTP
here: the server is an adapter on top."""
import os
import threading
from collections import deque
from dataclasses import replace

from ..manifest import ManifestError, load_manifest
from ..network import NetworkError
from ..simulation import SetupEcu, SimulationError, SimulationSetup, load_setup

HISTORY = 100_000  # Trace entries kept for browsers that open or reload
NOTES = 500


class WorkspaceError(ValueError):
    pass


class Workspace:
    """Listeners (subscribe()) get every event with a sequence number "seq":
    the Simulation's events (spec in simulation.py), and {"type": "state",
    "state": state()} whenever the setup or a state changes."""

    def __init__(self, setup=None, file=None, connect_timeout=30.0):
        self.setup = setup if setup is not None else SimulationSetup(())
        self.file = os.path.abspath(file) if file else None  # the Simulation file it was opened from or saved to
        self.connect_timeout = connect_timeout
        self.simulation = None
        self.history = deque(maxlen=HISTORY)  # trace events, with their seq
        self.notes = deque(maxlen=NOTES)
        self._seq = 0
        self._lock = threading.RLock()
        self._listeners = []
        self._preview = None  # the Simulation the setup makes (not started), or None
        self._problem = None  # why the setup makes none
        self._unsubscribe = None
        self._refresh()

    # Events

    def subscribe(self, listener):
        with self._lock:
            self._listeners.append(listener)

        def unsubscribe():
            with self._lock:
                if listener in self._listeners:
                    self._listeners.remove(listener)

        return unsubscribe

    def _emit(self, event):
        with self._lock:
            self._seq += 1
            event = {"seq": self._seq, **event}
            if event["type"] == "trace":
                self.history.append(event)
            elif event["type"] == "note":
                self.notes.append(event)
            listeners = list(self._listeners)
        for listener in listeners:
            listener(event)

    def _on_simulation(self, event):
        self._emit(event)
        if event["type"] in ("simulation", "ecu"):
            self._emit_state()

    def _emit_state(self):
        self._emit({"type": "state", "state": self.state()})

    def history_since(self, seq):
        """The trace and note events after seq, in order: what a browser that
        opens (seq 0) or reconnects missed."""
        with self._lock:
            return sorted((e for e in (*self.history, *self.notes) if e["seq"] > seq), key=lambda e: e["seq"])

    @property
    def seq(self):
        with self._lock:
            return self._seq

    # What the GUI shows

    def _refresh(self):
        """Makes the setup's Simulation, to show its network and what is wrong."""
        try:
            self._preview, self._problem = self.setup.create(self.connect_timeout), None
        except (ManifestError, NetworkError, SimulationError) as error:
            self._preview, self._problem = None, str(error)

    def running(self):
        return self.simulation is not None and self.simulation.state != "stopped"

    def state(self):
        with self._lock:
            ecus = []
            for i, e in enumerate(self.setup.ecus):
                item = {"index": i, "manifest": e.manifest, "attach": e.attach}
                try:
                    m = load_manifest(e.manifest)
                    item |= {
                        "application": m.application,
                        "ecu": m.ecu,
                        "buses": [c.bus for c in m.channels],
                        "command": list(m.command) if m.command else None,
                        "problem": None,
                    }
                except ManifestError as error:
                    item["problem"] = str(error)
                ecus.append(item)
            simulation = self.simulation if self.simulation is not None else self._preview
            running = self.simulation.info() if self.simulation is not None else None
            if running is not None:
                for item, e in zip(running["ecus"], self.simulation.ecus):
                    item["console"] = list(e.console)[-50:]
            return {
                "file": self.file,
                "setup": {
                    "network": {"file": self.setup.network_file, "value": self.setup.network_value},
                    "rest_of_bus": self.setup.rest_of_bus,
                    "ecus": ecus,
                },
                "problem": self._problem,
                "network": _network(simulation.network) if simulation is not None else None,
                "simulation": running,
                "running": self.running(),
                "seq": self._seq,
            }

    # Editing (only while stopped)

    def _stopped(self):
        if self.running():
            raise WorkspaceError("stop the Simulation first")

    def _edit(self, setup):
        with self._lock:
            self._stopped()
            self.setup = setup
            self.simulation = None
            self._refresh()
        self._emit_state()

    def add_ecu(self, manifest, attach=False):
        self._stopped()
        manifest = os.path.abspath(manifest)
        load_manifest(manifest)  # refused at once when it does not load
        if any(e.manifest == manifest for e in self.setup.ecus):
            raise WorkspaceError(f"{manifest} is already under test")
        self._edit(replace(self.setup, ecus=(*self.setup.ecus, SetupEcu(manifest, attach))))

    def _index(self, index):
        if not 0 <= index < len(self.setup.ecus):
            raise WorkspaceError(f"no ECU under test {index}")
        return index

    def remove_ecu(self, index):
        index = self._index(index)
        self._edit(replace(self.setup, ecus=self.setup.ecus[:index] + self.setup.ecus[index + 1 :]))

    def set_attach(self, index, attach):
        index = self._index(index)
        ecus = list(self.setup.ecus)
        ecus[index] = replace(ecus[index], attach=bool(attach))
        self._edit(replace(self.setup, ecus=tuple(ecus)))

    def set_network(self, file, value=None):
        if file:
            self._edit(self.setup.with_network(file, value or None))
        else:
            self._edit(replace(self.setup, network_file=None, network_value=None))

    def set_rest_of_bus(self, enabled):
        self._edit(replace(self.setup, rest_of_bus=bool(enabled)))

    def open(self, path):
        setup = load_setup(path)
        self._edit(setup)
        with self._lock:
            self.file = os.path.abspath(path)
        self._emit_state()

    def save(self, path=None):
        path = os.path.abspath(path) if path else self.file
        if path is None:
            raise WorkspaceError("give the Simulation file to save to")
        self.setup.save(path)
        with self._lock:
            self.file = path
        self._emit_state()
        return path

    # Running

    def start(self):
        """Starts a Simulation of the setup on a thread of its own; returns at once."""
        with self._lock:
            if self.running():
                raise WorkspaceError("the Simulation is already running")
            if self._problem is not None:
                raise WorkspaceError(self._problem)
            simulation = self.setup.create(self.connect_timeout)
            if self._unsubscribe is not None:
                self._unsubscribe()
            self.simulation = simulation
            self.history.clear()
            self.notes.clear()
            self._unsubscribe = simulation.subscribe(self._on_simulation)
            self._emit({"type": "reset"})  # browsers drop the Trace they hold
        threading.Thread(target=simulation.start, daemon=True).start()

    def stop(self):
        simulation = self.simulation
        if simulation is not None:
            threading.Thread(target=simulation.stop, daemon=True).start()

    def close(self):
        """Stops the Simulation and waits for it."""
        if self.simulation is not None:
            self.simulation.stop()


def _network(network):
    return {
        "name": network.name,
        "contributors": list(network.contributors),
        "buses": list(network.buses),
        "ecus": list(network.ecus),
        "frames": [
            {"bus": f["bus"], "id": f["id"], "name": f["name"], "sender": f["sender"], "length": f["length"]}
            for f in sorted(network.frames.values(), key=lambda f: (f["bus"], f["id"]))
        ],
    }
