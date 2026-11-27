# SPDX-License-Identifier: Apache-2.0
"""A Simulation: a network, its ECUs under test (added from their ECU
Manifests), the Rest of Bus played around them, and their Trace. It is the one
core of every front end: the CLI and the GUI drive it and listen to its events.

Each bus has a router: a Frame an ECU under test sends goes to the other ECUs
under test on that bus and to the Trace; a Frame of the Rest of Bus goes to
every ECU under test on its bus, and once to the Trace."""
import json
import os
import queue
import threading
import time
import traceback
from collections import deque
from dataclasses import dataclass, field, replace

import starlark

from .channel import BusChannel, Frame, ProtocolError
from .manifest import load_manifest
from .network import load_network
from .rest_of_bus import RestOfBus
from .trace import Trace

FORMAT = "netsim-simulation/1"
START_S = 1.0  # how long an attached channel may stay silent at start, then how long its hello request may wait
CONSOLE_LINES = 200  # console lines kept per ECU under test
ENDED = ("closed", "exited", "failed")
WRITE_QUEUE = 1000  # Frames kept for an ECU under test that does not read; later ones are dropped
EXIT_GRACE_S = 0.5  # how long a closed channel waits for its command to exit, to report "exited"


class SimulationError(ValueError):
    pass


# --- The saved Simulation (spec/simulation-file.md) ---------------------------


@dataclass(frozen=True)
class SetupEcu:
    manifest: str  # absolute path of its ECU Manifest
    attach: bool = False


@dataclass(frozen=True)
class SimulationSetup:
    """What a Simulation is made of, as a Simulation file saves it."""

    ecus: tuple[SetupEcu, ...]
    network_file: str | None = None  # absolute; None: the ECU Manifests' network
    network_value: str | None = None
    rest_of_bus: bool = True

    def with_network(self, file, value=None):
        return replace(self, network_file=os.path.abspath(file), network_value=value)

    def create(self, connect_timeout=30.0):
        """Loads the manifests and the network, checks them against each other,
        and returns the Simulation (not started). Raises ManifestError,
        NetworkError or SimulationError."""
        if not self.ecus:
            raise SimulationError("a Simulation needs at least one ECU under test")
        manifests = [load_manifest(e.manifest) for e in self.ecus]
        file, value = self.network_file, self.network_value
        if file is None:
            named = {(m.network_file, m.network_value) for m in manifests if m.network_file is not None}
            if not named:
                raise SimulationError("no network: give one, or ECU Manifests that name one")
            if len(named) > 1:
                raise SimulationError(
                    "the ECU Manifests name different networks ("
                    + ", ".join(sorted(f"{os.path.basename(f)}{f' {v}' if v else ''}" for f, v in named))
                    + "): give the Simulation's"
                )
            ((file, value),) = named
        try:
            network = load_network(file, value)
        except OSError as error:
            raise SimulationError(f"{file}: {error.strerror or error}")
        except starlark.StarlarkError as error:
            raise SimulationError(f"{file}: the network does not load:\n{error}")
        for kind, label in (("ecu", "ECU"), ("application", "ECU Application")):
            names = [getattr(m, kind) for m in manifests]
            twice = sorted({n for n in names if names.count(n) > 1})
            if twice:
                raise SimulationError(f"{label} {', '.join(f'`{n}`' for n in twice)} is under test twice")
        for m in manifests:
            m.check(network)
        return Simulation(network, [(m, e.attach) for m, e in zip(manifests, self.ecus)], self.rest_of_bus, connect_timeout)

    def save(self, path):
        """Writes it as a Simulation file; paths are written relative to its
        folder, unless they only share the root with it (then absolute)."""
        folder = os.path.dirname(os.path.abspath(path))

        def relative(p):
            return p if os.path.commonpath([p, folder]) == os.path.dirname(os.sep) else os.path.relpath(p, folder)

        data = {"format": FORMAT}
        if self.network_file is not None:
            data["network"] = {"file": relative(self.network_file)}
            if self.network_value is not None:
                data["network"]["value"] = self.network_value
        data["ecus"] = [{"manifest": relative(e.manifest), "attach": e.attach} for e in self.ecus]
        data["rest_of_bus"] = self.rest_of_bus
        with open(path, "w", encoding="utf-8") as f:
            json.dump(data, f, indent=2)
            f.write("\n")


def _fail(path, text):
    raise SimulationError(f"{path}: {text}")


def _keys(path, data, known, where=""):
    extra = sorted(set(data) - known)
    if extra:
        _fail(path, f"unknown {where}key{'s' if len(extra) > 1 else ''} {', '.join(map(repr, extra))}")


def load_setup(path):
    """Reads a Simulation file. Its paths are relative to its folder."""
    path = os.path.abspath(path)
    try:
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
    except OSError as error:
        _fail(path, error.strerror or str(error))
    except json.JSONDecodeError as error:
        _fail(path, f"not JSON: {error}")
    if not isinstance(data, dict):
        _fail(path, "must be a JSON object")
    if data.get("format") != FORMAT:
        _fail(path, f"format {data.get('format')!r} is not known (this netsim reads {FORMAT!r})")
    _keys(path, data, {"format", "network", "ecus", "rest_of_bus"})
    folder = os.path.dirname(path)
    file = value = None
    if "network" in data:
        network = data["network"]
        if not isinstance(network, dict) or not isinstance(network.get("file"), str) or not network["file"]:
            _fail(path, "network must be an object with a file")
        _keys(path, network, {"file", "value"}, "network ")
        file = os.path.normpath(os.path.join(folder, network["file"]))
        value = network.get("value")
        if value is not None and (not isinstance(value, str) or not value):
            _fail(path, "network.value must be a non-empty string")
    ecus = data.get("ecus")
    if not isinstance(ecus, list) or not ecus:
        _fail(path, "ecus must be a non-empty list")
    result = []
    for i, e in enumerate(ecus):
        if not isinstance(e, dict) or not isinstance(e.get("manifest"), str) or not e["manifest"]:
            _fail(path, f"ecus[{i}] must be an object with a manifest")
        _keys(path, e, {"manifest", "attach"}, f"ecus[{i}] ")
        attach = e.get("attach", False)
        if not isinstance(attach, bool):
            _fail(path, f"ecus[{i}].attach must be true or false")
        result.append(SetupEcu(os.path.normpath(os.path.join(folder, e["manifest"])), attach))
    rest_of_bus = data.get("rest_of_bus", True)
    if not isinstance(rest_of_bus, bool):
        _fail(path, "rest_of_bus must be true or false")
    return SimulationSetup(tuple(result), file, value, rest_of_bus)


# --- Running it ----------------------------------------------------------------


@dataclass(eq=False)
class EcuUnderTest:
    """One ECU under test of a running Simulation, and its state:
    stopped, starting, running, then closed (a Bus Channel closed), exited (its
    command ended) or failed (it could not start, or broke the protocol).
    frames_sent_by says who sends its Frames: "ecu" while it runs,
    "rest_of_bus" when it could not start and the Rest of Bus plays it (on a
    bus where an ECU under test runs), None when nobody does. ended_mid_run:
    it ran, then ended while the Simulation ran; its Frames stopped, as on a
    real bus where it died (#10)."""

    manifest: object
    attach: bool
    state: str = "stopped"
    reason: str | None = None
    failure: str | None = None  # "start" or "protocol", when failed
    frames_sent_by: str | None = None  # "ecu", "rest_of_bus" or None
    ended_mid_run: bool = False
    console: deque = field(default_factory=lambda: deque(maxlen=CONSOLE_LINES))
    channels: dict = field(default_factory=dict)
    process: object = None  # its Ecu, when the Simulation started it
    _closed_at: float | None = None  # when the watcher first saw a channel closed

    @property
    def application(self):
        return self.manifest.application

    @property
    def ecu(self):
        return self.manifest.ecu

    def info(self):
        return {
            "application": self.application,
            "ecu": self.ecu,
            "manifest": self.manifest.path,
            "attach": self.attach,
            "buses": [c.bus for c in self.manifest.channels],
            "state": self.state,
            "reason": self.reason,
            "failure": self.failure,
            "frames_sent_by": self.frames_sent_by,
            "ended_mid_run": self.ended_mid_run,
        }


class _Writer:
    """Sends to one ECU under test on a thread of its own, so that an ECU that
    stops reading (paused in a debugger) delays only itself: up to WRITE_QUEUE
    Frames wait for it, later ones are dropped, and a note says so."""

    def __init__(self, simulation, ecu, bus, channel):
        self.simulation, self.ecu, self.bus, self.channel = simulation, ecu, bus, channel
        self._queue = queue.Queue(WRITE_QUEUE)
        self._dropping = False
        self._closed = False
        threading.Thread(target=self._run, daemon=True).start()

    def put(self, can_id, data, extended):
        if self._closed:
            return
        try:
            self._queue.put_nowait((can_id, data, extended))
        except queue.Full:
            if not self._dropping:
                self._dropping = True
                self.simulation._note(self.ecu, f"Bus Channel {self.bus}: not reading: Frames to it are dropped")

    def _run(self):
        while True:
            item = self._queue.get()
            if item is None or self._closed:
                return
            try:
                self.channel.send(*item)
            except OSError:
                return  # that ECU ended: the Simulation reports it
            if self._dropping and self._queue.empty():
                self._dropping = False
                self.simulation._note(self.ecu, f"Bus Channel {self.bus}: reading again")

    def close(self):
        self._closed = True
        try:
            self._queue.put_nowait(None)
        except queue.Full:
            pass  # the thread sees _closed after its current send, or fails once the channel is closed


class Bus:
    """The router of one bus: a writer for each ECU under test on it."""

    def __init__(self, simulation, name):
        self.simulation = simulation
        self.name = name
        self._writers = {}  # EcuUnderTest -> _Writer
        self._lock = threading.Lock()

    @property
    def connected(self):
        with self._lock:
            return bool(self._writers)

    def attach(self, ecu, channel):
        with self._lock:
            self._writers[ecu] = _Writer(self.simulation, ecu, self.name, channel)

    def detach(self, ecu):
        with self._lock:
            writer = self._writers.pop(ecu, None)
        if writer is not None:
            writer.close()

    def _targets(self, source=None):
        with self._lock:
            return [w for e, w in self._writers.items() if e is not source]

    def forward(self, source, frame):
        """A Frame an ECU under test sent: to the other ECUs under test on the bus."""
        for writer in self._targets(source):
            writer.put(frame.can_id, frame.data, frame.extended)

    def send(self, can_id, data, extended=False):
        """A Frame of the Rest of Bus: to every ECU under test on the bus, and
        once to the Trace. Never blocks on a slow ECU, never raises."""
        targets = self._targets()
        if not targets:
            return None
        data = bytes(data)
        for writer in targets:
            writer.put(can_id, data, extended)
        frame = Frame(can_id, data, 0, extended, time.monotonic())
        self.simulation._traced("tx", self.name, frame, None)
        return frame


class Simulation:
    """Runs its ECUs under test and the Rest of Bus. Listeners (subscribe())
    get events, as dicts, on the Simulation's threads:
      {"type": "simulation", "state": "starting" | "running" | "stopping" | "stopped"}
      {"type": "ecu", ...EcuUnderTest.info()}        each change of an ECU under test
      {"type": "trace", "entry": {...}}              each Frame, decoded (Trace.entry)
      {"type": "console", "application", "line"}     each console line of a started ECU
      {"type": "note", "application", "text"}        what a person running it should know
    """

    def __init__(self, network, ecus, rest_of_bus=True, connect_timeout=30.0):
        self.network = network
        self.ecus = [EcuUnderTest(m, attach or m.command is None) for m, attach in ecus]
        self._explicit_attach = {id(m): attach for m, attach in ecus}
        self.rest_of_bus = rest_of_bus
        self.connect_timeout = connect_timeout
        self.state = "stopped"
        self.buses = {name: Bus(self, name) for name in network.buses}
        self.rest = None  # the RestOfBus, once running
        self.trace = Trace(network)  # its entries; the Simulation writes nothing itself
        self._listeners = []
        self._listeners_lock = threading.Lock()
        self._run_lock = threading.Lock()  # held by start() and stop()
        self._stop = threading.Event()
        self._ended = threading.Event()
        self._watcher = None

    # Events

    def subscribe(self, listener):
        """listener(event) for every later event; returns a function that unsubscribes."""
        with self._listeners_lock:
            self._listeners.append(listener)

        def unsubscribe():
            with self._listeners_lock:
                if listener in self._listeners:
                    self._listeners.remove(listener)

        return unsubscribe

    def _emit(self, event):
        with self._listeners_lock:
            listeners = list(self._listeners)
        for listener in listeners:
            try:
                listener(event)
            except Exception:  # a front end's bug must not stop the Simulation's threads
                traceback.print_exc()

    def _note(self, e, text):
        self._emit({"type": "note", "application": e.application if e else None, "text": f"{e.application}: {text}" if e else text})

    def _set_state(self, state):
        self.state = state
        self._emit({"type": "simulation", "state": state})

    def _set_ecu(self, e, state, reason=None, failure=None):
        e.state, e.reason, e.failure = state, reason, failure
        self._emit({"type": "ecu", **e.info()})

    def _traced(self, direction, bus, frame, ecu):
        self._emit({"type": "trace", "entry": self.trace.entry(direction, bus, frame, ecu=ecu)})

    def info(self):
        return {
            "state": self.state,
            "network": {"name": self.network.name, "contributors": list(self.network.contributors), "buses": list(self.network.buses)},
            "rest_of_bus": self.rest_of_bus,
            "ecus": [e.info() for e in self.ecus],
        }

    # Running

    def start(self):
        """Starts (or attaches to) each ECU under test in turn, then the Rest of
        Bus. Returns once all are started; an ECU that cannot start is failed,
        and the others run on. Raises SimulationError when not stopped."""
        with self._run_lock:
            if self.state != "stopped":
                raise SimulationError(f"the Simulation is {self.state}")
            self._stop.clear()
            self._ended.clear()
            self._set_state("starting")
            self.trace.start = time.monotonic()  # host time of the Trace: from the Simulation's start
            for e in self.ecus:
                e._closed_at = None
                e.frames_sent_by, e.ended_mid_run = None, False
                e.console.clear()
                e.channels, e.process = {}, None
                self._set_ecu(e, "stopped")
            for e in self.ecus:
                if self._stop.is_set():
                    break
                self._start_ecu(e)
            if self.rest_of_bus and not self._stop.is_set():
                # An ECU under test that could not start is played by the Rest of Bus, as any other.
                under_test = {e.ecu for e in self.ecus if e.state == "running"}
                buses = {name: bus for name, bus in self.buses.items() if bus.connected}
                for e in self.ecus:
                    # played only where an ECU under test runs (a note below names the other buses)
                    if e.state != "running" and any(c.bus in buses for c in e.manifest.channels):
                        e.frames_sent_by = "rest_of_bus"
                        self._emit({"type": "ecu", **e.info()})
                        self._note(e, f"not running: the Rest of Bus plays ECU {e.ecu}")
                for name in self.network.buses:
                    if name not in buses:
                        self._note(None, f"bus {name} has no ECU under test running: its Frames are not played")
                self.rest = RestOfBus(self.network, under_test, buses).start()
            self._watcher = threading.Thread(target=self._watch, daemon=True)
            self._watcher.start()
            if not self._stop.is_set():
                self._set_state("running")
        return self

    def _received(self, e, bus, frame):
        self.buses[bus].forward(e, frame)
        self._traced("rx", bus, frame, e.ecu)

    def _console(self, e, line):
        e.console.append(line)
        self._emit({"type": "console", "application": e.application, "line": line})

    def _note_hello(self, e, bus, channel, how="hello"):
        if how == "hello":
            self._note(e, f"Bus Channel {bus}: controller {channel.hello[1]}, protocol version {channel.hello[0]}")
            return
        # A silent channel may be an ECU slower to start than the timeout: its
        # hello then answers the request as well, so say only what is known.
        joined = "joined a running ECU" if how == "running" else f"nothing within {START_S:g} s, asked for a hello"
        if channel.wait_hello(timeout=START_S):
            self._note(e, f"Bus Channel {bus}: {joined}: controller {channel.hello[1]}, protocol version {channel.hello[0]}")
        elif channel.error is None:
            self._note(e, f"Bus Channel {bus}: {joined}, no hello: assuming protocol version 1")

    def _start_ecu(self, e):
        m = e.manifest
        self._set_ecu(e, "starting")
        try:
            if e.attach:
                if not self._explicit_attach[id(m)]:
                    self._note(e, "the manifest has no command: attaching to the running ECU")
                self._attach(e)
            else:
                e.process = m.ecu_process(
                    self.connect_timeout,
                    exits_with_ecu=True,
                    on_received=lambda bus, frame: self._received(e, bus, frame),
                    on_console=lambda line: self._console(e, line),
                    queue_received=False,
                )
                self._note(e, f"starting {' '.join(m.command)}")
                try:
                    e.process.start()  # stops what it started when it fails
                except OSError as error:
                    if e.process.process is None:
                        raise OSError(f"cannot start: {error.strerror or error}") from None
                    raise OSError(f"cannot connect to its Bus Channels: {error.strerror or error}") from None
                e.channels = dict(e.process.channels)
                for bus, channel in e.channels.items():
                    self._note_hello(e, bus, channel)
        except ProtocolError as error:
            self._fail(e, str(error), "protocol")
            return
        except OSError as error:
            self._fail(e, str(error), "start")
            return
        for bus, channel in e.channels.items():
            self.buses[bus].attach(e, channel)
        e.frames_sent_by = "ecu"
        self._set_ecu(e, "running")

    def _attach(self, e):
        try:
            for c in e.manifest.channels:
                try:
                    e.channels[c.bus] = BusChannel(
                        c.socket,
                        self.connect_timeout,
                        on_received=lambda frame, bus=c.bus: self._received(e, bus, frame),
                        alive=lambda: not self._stop.is_set(),
                        queue_received=False,
                    )
                except OSError as error:
                    raise OSError(f"Bus Channel {c.bus}: cannot connect to {c.socket}: {error.strerror or error}") from None
            for bus, channel in e.channels.items():
                how = channel.start(timeout=START_S)
                if how != "closed":  # a closed channel is reported as any channel that closes
                    self._note_hello(e, bus, channel, how)
        except BaseException:
            self._release(e)
            raise

    def _release(self, e):
        for bus in e.channels:
            self.buses[bus].detach(e)
        if e.process is not None:
            e.process.stop()
        for channel in e.channels.values():
            channel.close()

    def _fail(self, e, reason, failure):
        self._release(e)
        self._note(e, reason)
        self._set_ecu(e, "failed", reason, failure)

    def _end(self, e, state, reason, failure=None):
        """An ECU under test that ended mid-run falls silent: the Rest of Bus,
        built at start, does not take it over (#10)."""
        self._release(e)
        e.frames_sent_by, e.ended_mid_run = None, True
        if any(other.state == "running" for other in self.ecus if other is not e):
            reason_note = f"{reason}: its Frames are no longer sent"
            if self.rest_of_bus:
                reason_note += " (the Rest of Bus does not take over an ECU under test that ends)"
        else:
            reason_note = reason  # the Simulation ends with it
        self._note(e, reason_note)
        self._set_ecu(e, state, reason, failure)

    def _watch(self):
        while True:
            for e in self.ecus:
                if e.state == "running":
                    self._check(e)
            if all(e.state in ENDED or e.state == "stopped" for e in self.ecus):
                self._ended.set()
            if self._stop.wait(0.05):
                return

    def _check(self, e):
        for bus, channel in e.channels.items():
            if channel.closed.is_set():
                if channel.error is not None:
                    self._end(e, "failed", str(channel.error), "protocol")
                    return
                if e.process is not None:  # it closed its channel: most likely its command is exiting
                    if e.process.process.poll() is not None:
                        self._end(e, "exited", f"exited with status {e.process.process.returncode}")
                        return
                    if e._closed_at is None:
                        e._closed_at = time.monotonic()
                    if time.monotonic() - e._closed_at < EXIT_GRACE_S:
                        return  # looked at again on the watcher's next pass
                self._end(e, "closed", f"Bus Channel {bus} closed")
                return
        if e.process is not None and e.process.process.poll() is not None:
            self._end(e, "exited", f"exited with status {e.process.process.returncode}")

    def wait(self, timeout=None):
        """Waits until no ECU under test runs any more (each one closed, exited
        or failed); True when so."""
        return self._ended.wait(timeout)

    def abort(self):
        """Makes a start() in progress give up (an attach stops connecting, a
        starting command is terminated), without waiting for it. Takes no lock
        and emits nothing: safe in a signal handler, then call stop()."""
        self._stop.set()
        for e in self.ecus:
            if e.state == "starting" and e.process is not None and e.process.process is not None:
                try:
                    e.process.process.terminate()
                except OSError:
                    pass

    def stop(self):
        """Stops the Rest of Bus and every ECU under test; also aborts a start()
        running on another thread."""
        self.abort()
        with self._run_lock:
            if self.state == "stopped":
                return
            self._set_state("stopping")
            if self.rest is not None:
                self.rest.stop()
                self.rest = None
            if self._watcher is not None:
                self._watcher.join()
                self._watcher = None
            for e in self.ecus:
                played = e.frames_sent_by is not None
                e.frames_sent_by = None  # nothing sends Frames any more
                if e.state in ("starting", "running"):
                    self._release(e)
                    self._set_ecu(e, "stopped", "stopped")
                elif played:
                    self._emit({"type": "ecu", **e.info()})
            self._ended.set()
            self._set_state("stopped")
