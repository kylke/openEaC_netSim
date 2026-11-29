<!-- SPDX-License-Identifier: Apache-2.0 -->

# The library API

`netsim` is also a Python library. openEaC's Black-box Tests use it: openEaC holds this repository as its submodule `tools/netsim`, pinned at a commit, and puts `tools/netsim/src` on the Python path. What they call is an API: changing it breaks them once openEaC moves to the new commit. This page lists that API, marked **(openEaC)** where openEaC uses it today, and what the rest of netsim builds on.

Everything below is importable from `netsim` (`from netsim import Ecu, RestOfBus, load_network`). The package never imports `netsim.gui`.

## Networks

- **`load_network(path, name=None)`** **(openEaC)**: evaluates the network file at `path` and returns the `Network` of its value `name`, or of its only network value ([Choosing the value](networks.md#choosing-the-value)). Raises `NetworkError` (a `ValueError`) for a missing, ambiguous or unsupported value, `starlark.StarlarkError` for an error in the file (with its file and line), and `OSError` when the file cannot be read.
- **`Network`**: `name`, `language`, `contributors`, `value` (the whole value), `buses` (name → bus), `ecus` (names), `ecu_info` (name → ECU), `frames` **(openEaC)** (name → Frame), `signals` (name → Signal), `frame_of` (Signal name → its Frame), `frame_by_id(bus, can_id)` (the Frame, or `None`), `sent_by(ecu)` **(openEaC)** (its Frames, in order). Frames and Signals are the value's dicts ([The value](networks.md#the-value)).

## Signals

- **`encode(frame, values=None)`**: the bytes of a Frame, with `values` (Signal name → raw value) and the others at their `init`.
- **`decode(frame, data)`** **(openEaC)**: Signal name → raw value, for every Signal of the Frame.
- **`physical(signal, raw)`**, **`raw(signal, value)`**: through its Conversion, and back ([Physical values](networks.md#physical-values)).

## Bus Channels

**`BusChannel(path, connect_timeout=5.0, on_received=None, on_sent=None, alive=None, queue_received=True)`**: connects to the Unix socket at `path`, retrying until it accepts or `connect_timeout` passes (then the last `OSError`), or until `alive()` returns false (`ConnectionError`). Its reader starts at once. Listeners given here see every frame from the first. ([The Bus Channel client](bus-channel-client.md) has the rules.)

| Member | |
|---|---|
| `hello` **(openEaC)** | `(protocol_version, controller_id)` of the last hello, or `None`. |
| `joined_running` | Its first run was not a hello. |
| `closed` | A `threading.Event`, set once the channel has closed. |
| `error` | The `ProtocolError` that stopped its reader, or `None`. |
| `start(timeout=1.0)` | `"hello"`, `"running"`, `"silent"` or `"closed"`; raises `ProtocolError` for an unknown version. |
| `expect_hello(timeout=5.0)` | The controller id of a hello that came first; otherwise `ProtocolError`. |
| `wait_hello(timeout=1.0)` | True once a hello has come. |
| `request_hello(timeout=1.0)` **(openEaC)** | Asks for a hello and returns its controller id; `ProtocolError` when none answers, `ConnectionError` when the channel closes first. |
| `receive(timeout=1.0)` **(openEaC)** | The next frame the ECU sent (from the channel's queue), or `None` after `timeout`, or at once once closed. |
| `send(can_id, data, extended=False)` **(openEaC)** | Writes a frame to the ECU; returns the `Frame` sent. Raises `OSError` when the ECU side is gone. |
| `listen(callback)`, `listen_sent(callback)` | Adds a listener of received or sent frames. |
| `close()` | Closes the channel. |

**`Frame`**: `can_id`, `data` (bytes), `time_us` **(openEaC)** (ECU time of a frame the ECU sent; 0 otherwise), `extended`, `host_time` (`time.monotonic()` when read or written).

**`ProtocolError`**: the ECU side does not follow the protocol netsim knows. **`PROTOCOL_VERSION`**: the newest version netsim speaks (2).

## ECU

**`Ecu(command, channels, connect_timeout=5.0, cwd=None, on_received=None, on_sent=None, on_console=None, queue_received=True, exits_with_ecu=False)`** **(openEaC)**: runs an ECU Application.

- `command`: a path, or a list of arguments. `channels`: bus name → socket path, in the order of the controllers. `cwd`: the command's folder.
- Listeners, called on reader threads: `on_received(bus, frame)`, `on_sent(bus, frame)` for each channel, attached before anything is read, and `on_console(line)`.
- `queue_received=False`: the channels keep no frames for `receive()`. `exits_with_ecu=True`: the command runs as long as the ECU does, so connecting gives up as soon as it exits.

| Member | |
|---|---|
| `start()` | Removes files at the socket paths, runs the command (stdin closed, stdout and stderr as its console), connects each channel in order, and waits for each one's hello (5 s). On a failure it stops what it started, then raises. Returns the `Ecu`. |
| `with Ecu(...) as ecu:` **(openEaC)** | `start()`, then `stop()` at the end. |
| `channels` **(openEaC)** | bus name → its `BusChannel`, once started. |
| `console` **(openEaC)** | Every console line so far, in order. |
| `wait_console(pattern, timeout=2.0)` **(openEaC)** | Waits for the next console line matching the regular expression, among lines not read yet, and returns it; raises `AssertionError` (with the console) after `timeout`. Each line is read once: lines before the match are read too, and lines printed before the call count. |
| `drain_console()` **(openEaC)** | Marks every line so far as read. Call it before an action to ignore older lines. |
| `process` | The `subprocess.Popen`, once started. |
| `stop()` | Closes the channels, sends `SIGTERM` (then `SIGKILL` after 10 s), and removes the files at the socket paths. |

## Rest of Bus

**`RestOfBus(network, ecu, channels)`** **(openEaC)**: plays every ECU but `ecu` (a name, or a set of names), on the buses of `channels` (bus name → anything with `send(can_id, data)`: a `BusChannel`, or a router). [The Rest of Bus](rest-of-bus.md) has the rules.

| Member | |
|---|---|
| `start()` **(openEaC)** | Starts sending; returns the `RestOfBus`. |
| `set(**values)` **(openEaC)** | Sets raw Signal values; sends on-change and mixed Frames whose Signals changed. `KeyError` for a Signal it does not send. |
| `silence(ecu)` **(openEaC)**, `resume(ecu)` | Stops and resumes sending an ECU's Frames. |
| `stop()` **(openEaC)** | Stops and waits. |
| `frames`, `values`, `error` | Its Frames, the current Signal values, the error that stopped it. |

## ECU Manifests

- **`load_manifest(path)`** **(openEaC)**: reads and checks an ECU Manifest ([spec](../../spec/ecu-manifest.md)). Raises `ManifestError` (a `ValueError`) naming the file.
- **`EcuManifest`**: `path`, `application`, `ecu`, `channels` (each `bus`, `kind`, `socket`, `controller`), `command` (a tuple, or `None`), `network_file`, `network_value`, `directory`. Every path is absolute. `check(network)` raises `ManifestError` when its ECU or a bus is not in the network; `ecu_process(connect_timeout, **options)` returns the `Ecu` that runs it, from its folder.

## Simulations

- **`load_setup(path)`**: reads a Simulation file into a `SimulationSetup`; raises `SimulationError`.
- **`SimulationSetup(ecus, network_file=None, network_value=None, rest_of_bus=True)`**, with **`SetupEcu(manifest, attach=False)`**: `with_network(file, value)`, `create(connect_timeout=30.0)` (the `Simulation`, not started; raises `ManifestError`, `NetworkError` or `SimulationError`), `save(path)`.
- **`Simulation`**: `start()`, `wait(timeout)`, `stop()`, `abort()`, `subscribe(listener)`, `info()`, `state`, `ecus`, `network`, `trace` ([The Simulation](simulation.md)).
- **`Trace`**: `entry(direction, bus, frame, ecu=None)`, `text(entry)` ([The Trace](trace.md)).
