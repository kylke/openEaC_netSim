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

## The Rust API

[ADR 0004](../../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md) moves netsim to Rust, and its library API with it: the crate `netsim-core` (`rust/netsim-core`). Until the switch (step 6 of [the plan](../../PERF_REWRITE_PLAN.md)), the Python API above is the one openEaC uses. After the switch, this section replaces it.

The Rust API mirrors the Python one call for call, so that porting openEaC's Black-box Tests is mechanical. It changes only what Rust requires:
- **Names:** snake_case functions, CamelCase types. Each kind of thing has its own module: `network`, `codec`, `channel`, `ecu`, `rest_of_bus`, `manifest`, `simulation`, `trace`.
- **Errors:** a `Result` with one error type per module, instead of exceptions. Each error implements `std::error::Error`, and its `Display` text is today's message, word for word (the parity check compares them).
- **Times:** timeouts are `std::time::Duration`, with the same defaults as the Python API. Blocking calls block the calling thread.
- **Network data:** Frames and Signals are typed structs with the value's fields, not dicts.
- **Threads:** every handle is `Send + Sync`. Listeners are `Fn(..) + Send + Sync`, and are called on netsim's threads.
- **Cleanup:** `Drop` does what Python's `with` does. Dropping a started `Ecu` stops it; dropping a `RestOfBus` stops it.

### Networks

Built in steps 2 and 3 of the plan.

- **`network::load(path: &Path, value: Option<&str>) -> Result<Network, NetworkError>`**: replaces `load_network`. Each `NetworkError` displays the Python netsim's message. It is one of:
  - `Io`, the file cannot be read ("body.star: No such file or directory");
  - `Starlark`, an error in the file or a file it loads, with its traceback ("…: the network does not load:" and the engine's message);
  - `NoValue` (no network value, or not the one named), `Ambiguous` (several, none named), `NotANetwork`, `UnknownLanguage`;
  - `Invalid`, a value netsim cannot use. `network.star` never makes one.
- **`network::evaluate(path) -> Result<Module, NetworkError>`** evaluates any Starlark file the same way. `Module::get(name)` gives a value as plain data, and `top_level_names()` the names the file assigns. Tests use it to run `network.star`'s own functions.
- **`Network`**:
  - fields: `name`, `language`, `contributors`;
  - lookups: `buses()`, `bus(name)`, `ecus()`, `ecu(name)`, `frames()`, `frame(name)`, `signal(name)`, `frame_of(signal)`, `frame_by_id(bus, can_id)`, `sent_by(ecu)` (in order);
  - `value()`: the whole value as a `value::Value`, for `show --format json`. `Value` is plain data (None, booleans, integers, floats, strings, lists and dicts). Its dicts keep their order and may have integer keys, which `serde_json::Value` cannot hold. `Value::to_json(2)` writes it as Python's `json.dumps(indent=2)` does.

  Python's `network.frames["DoorStatus"]` becomes `network.frame("DoorStatus")`, and `network.ecus` becomes `network.ecus()`, a list of `Ecu` (`name`, `origin`, `claimed_by`).
- **`network::Frame`**: `name`, `bus`, `id`, `sender`, `length`, and its `pdu` (`name`, `send`, `period_ms`, `signals`), as in the network value. `send` is `Periodic`, `OnChange` or `Mixed`.
- **`Signal`**: `name`, `start_bit`, `bits`, `byte_order`, `signed`, `init`, `conversion`, `receivers` (each an `ecu` and its `timeout_ms`), plus its bit layout, computed once when the network is loaded.
- **`show::show_text(&Network)`**, **`show_json(&Network)`**: what `netsim show` prints.

### Signals

Raw values are `i128`: an unsigned 64-bit Signal goes beyond `i64`. Numbers of the network (a factor, an offset, a physical value) are a `Number`, either `Int(i128)` or `Float(f64)`. As in Python, an integer stays one: an integer factor and offset give an integer physical value.

- `codec::encode(frame, values: &[(&str, i128)]) -> Vec<u8>`, and `encode_with(frame, |signal| Option<i128>)`.
- `codec::decode(frame, data: &[u8]) -> Vec<(&str, i128)>`, in the PDU's order. `decode_each(frame, data, |signal, raw|)` does the same without allocating, and `decode_signal(signal, data)` decodes one Signal.
- `codec::physical(signal, raw) -> Physical`, where `Physical` is `Number(Number)` or `Named(&str)`.
- `codec::raw(signal, Physical) -> Result<i128, CodecError>`. It rounds half to even, as Python's `round()` does, and its errors carry the Python messages ("DoorOpen has no value named 'ajar'").
- `codec::signal_bits(signal) -> Vec<i64>`.

Each `network::Signal` computes its layout once, when it is made (`Signal::new`, which refuses a Signal that does not fit in 8 bytes). Decoding a Signal is then a shift and a mask.

### Bus Channels

**`channel::BusChannel::connect(path, ConnectOptions) -> Result<BusChannel, ConnectError>`**. `ConnectOptions` holds `connect_timeout`, `on_received`, `on_sent`, `alive` and `queue_received`, with the Python defaults (`ConnectOptions::default()`).

| Python | Rust |
|---|---|
| `hello` | `hello() -> Option<Hello>` (`version`, `controller`) |
| `joined_running`, `closed`, `error` | `joined_running()`, `is_closed()`, `wait_closed(timeout)`, `error() -> Option<ProtocolError>` |
| `start(timeout)` | `start(timeout) -> Result<Start, ProtocolError>`; `Start` is `Hello`, `Running`, `Silent` or `Closed` |
| `expect_hello`, `wait_hello` | `expect_hello(timeout) -> Result<u8, ProtocolError>`, `wait_hello(timeout) -> bool` |
| `request_hello(timeout)` | `request_hello(timeout) -> Result<u8, ChannelError>`; `ChannelError` is `Protocol` (no answer) or `Closed` |
| `receive(timeout)` | `receive(timeout) -> Option<channel::Frame>` |
| `send(can_id, data, extended)` | `send(can_id: u32, data: &[u8], extended: bool) -> io::Result<channel::Frame>` |
| `listen`, `listen_sent`, `close` | `listen(f)`, `listen_sent(f)`, `close()` |
| `sock.sendall(wire)` (bytes as they are, a malformed record too) | `send_raw(wire: &[u8]) -> io::Result<()>` |

**`channel::Frame`** (a `Copy` struct) has `can_id`, `data()`, `time_us`, `extended` and `host_time` (`Instant`). Two frames are equal when everything but their `host_time` is. `Frame::new(can_id, data, time_us, extended, host_time)` gives `None` for more than 8 bytes.

The protocol itself (step 2):
- `cobs_encode(data, &mut out)` appends the encoding and its `0x00`;
- `cobs_decode(run, &mut out) -> Result<(), MalformedCobs>`;
- `parse_record(record, host_time) -> Option<Record>`, where `Record` is `Hello { version, controller }` or `Frame(Frame)`, and `None` is a record a receiver drops;
- `frame_record(can_id, data, extended, time_us, &mut out)` and `hello_request_record()`;
- the constants `PROTOCOL_VERSION` (2), `KNOWN_VERSIONS`, `MAX_LENGTH` and `MAX_WIRE_RUN`.

### ECU

**`ecu::Ecu::new(command, channels)`**, a builder. `channels` is a list of (bus, socket path) pairs, in the order of the controllers. The builder takes `.connect_timeout(d)`, `.cwd(p)`, `.on_received(f)`, `.on_sent(f)`, `.on_console(f)`, `.queue_received(b)` and `.exits_with_ecu(b)`, and then `.start() -> Result<Ecu, EcuError>`.

| Python | Rust |
|---|---|
| `with Ecu(...) as ecu:` | `let ecu = Ecu::new(..).start()?;`, stopped when dropped |
| `channels["Body"]` | `channel("Body") -> &BusChannel`, `channels()` |
| `console` | `console() -> Vec<String>` |
| `wait_console(pattern, timeout)` | `wait_console(pattern: &str, timeout) -> Result<String, ConsoleTimeout>`: the same regular expressions. `ConsoleTimeout` carries the console, which Python's `AssertionError` printed. |
| `drain_console()` | `drain_console()` |
| `process`, `stop()` | `pid()`, `stop()` |

### Rest of Bus

**`rest_of_bus::RestOfBus::new(network: Arc<Network>, ecus_under_test, channels)`**. `channels` maps each bus to a `BusChannel` (so `door.channels()` will do, as Python's `door.channels`) or to an `Arc<dyn FrameSink>`: the trait **`FrameSink`** (`fn send(&self, can_id: u32, data: &[u8])`) is what the Simulation's routers implement. Both go through the trait `IntoFrameSink`.

| Python | Rust |
|---|---|
| `start()` | `start() -> Result<RestOfBus, ..>` (the same builder pattern as `Ecu`) |
| `set(**values)` | `set(&[("LockRequest", 1)]) -> Result<(), UnknownSignal>` |
| `silence(ecu)`, `resume(ecu)`, `stop()` | the same names; also stopped when dropped |
| `frames`, `values`, `error` | `frames()`, `values()`, `error()` |

### ECU Manifests and Simulations

- `manifest::load(path) -> Result<EcuManifest, ManifestError>`. `EcuManifest` has the same fields (paths are `PathBuf`s), plus `directory()`, `check(&Network)` and `ecu_process() -> Result<ecu::Builder, ManifestError>` (the connect timeout and the listeners go on the builder).
- `simulation::SimulationSetup` offers `load(path)`, `new(ecus)`, `with_network(file, value)`, `save(path)`, `check()` and `create(connect_timeout) -> Result<Simulation, SimulationError>`. `check()` does what `create` does before it makes the Simulation. It loads the manifests and the network, checks them against each other, and returns a `CheckedSetup` (the network, the manifests and whether each is attached to). `SetupEcu::new(manifest, attach)` makes the path absolute.
- `paths` holds what the Python netsim takes from `os.path`: `normpath`, `abspath`, `relpath`, and `strerror` (an OS error without Rust's "(os error N)").
- **`Simulation`** offers `start()`, `wait(timeout)`, `stop()`, `abort()`, `info()`, `state()`, `ecus()`, `network()`, `console(application)`, `played_frames()` (the names of the Frames the Rest of Bus sends while it runs, Python's `simulation.rest.frames`), and `subscribe(capacity) -> Subscription`, with `unsubscribe(id)`. Unlike Python's callback, a `Subscription` holds a bounded channel (`events`) and its `id`. A subscriber that falls behind loses events and then gets one `Event::Lagged(count)`; it never slows the bus. The command line subscribes this way too, so it may lose Trace lines that stdout could not take ([The command line](../user/cli.md#output)). The Simulation is stopped when dropped.
- **`Event`** is an enum: `Simulation(SimState)`, `Ecu(EcuInfo)`, `Trace(Entry)`, `Console`, `Note` and `Lagged`. `to_json()` (or `write_json(&mut String)`) gives the Python netsim's event dict as JSON, without `seq` (the GUI's Workspace numbers events); `Lagged` is `{"type": "lagged", "count": n}`. `EcuInfo::to_json()` and `SimulationInfo::to_json()` give the Python `info()` dicts.
- **`trace::Entry`**: `to_json()` (or `write_json(&mut String)`) gives today's JSON line, `text()` its text line.

### Porting a Black-box Test

openEaC's Black-box Tests are ported in [`examples/openeac-blackbox/`](../../examples/openeac-blackbox/): what openEaC copies to `testbed/blackbox/` at its switch-over, with its own `netsim-core` path. They pass against openEaC's Door, as the pytest tests do.

```python
with Ecu(command, {"Body": sock}) as door:
    rest = RestOfBus(network, "Door", door.channels).start()
    rest.set(LockRequest=2)
    door.wait_console(r"^LockRequest 2$")
```

becomes

```rust
let door = Ecu::new(command, [("Body", sock)]).start()?;
let rest = RestOfBus::new(network.clone(), ["Door"], door.channels()).start()?;
rest.set(&[("LockRequest", 2)])?;
door.wait_console(r"^LockRequest 2$", Duration::from_secs(2))?;
```
