<!-- SPDX-License-Identifier: Apache-2.0 -->

# The library API

netsim's core is a Rust library, the crate `netsim-core` (`rust/netsim-core`, [ADR 0004](../../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md)). openEaC's Black-box Tests use it: openEaC holds this repository as its submodule `tools/netsim`, pinned at a commit, and its tests (`testbed/blackbox/`) depend on `tools/netsim/rust/netsim-core` by path. What they call is an API: changing it breaks them once openEaC moves to the new commit. This page lists that API, marked **(openEaC)** where openEaC uses it today, and what the rest of netsim builds on.

`netsim-core` never depends on the GUI: its server lives in the `netsim` binary (`rust/netsim/src/gui/`).

It was ported call for call from the Python netsim, which openEaC used before, and which this repository held until step 7 of [the plan](../../PERF_REWRITE_PLAN.md). Hence some conventions:

- **Names:** snake_case functions, CamelCase types. Each kind of thing has its own module: `network`, `codec`, `channel`, `ecu`, `rest_of_bus`, `manifest`, `simulation`, `trace`.
- **Errors:** a `Result` with one error type per module. Each error implements `std::error::Error`, and its `Display` text is the message netsim prints, word for word.
- **Times:** timeouts are `std::time::Duration`. Blocking calls block the calling thread.
- **Network data:** Frames and Signals are typed structs with the value's fields.
- **Threads:** every handle is `Send + Sync`. Listeners are `Fn(..) + Send + Sync`, and are called on netsim's threads.
- **Cleanup:** `Drop` stops what was started. Dropping a started `Ecu` stops it; dropping a `RestOfBus` or a `Simulation` stops it.
- **Numbers and text read as the Python netsim wrote them** (`pyfmt`): floats as Python's `repr()`, JSON as `json.dumps`, rounding half to even. The Trace, `show` and messages kept their exact form.

## Networks

- **`network::load(path: &Path, value: Option<&str>) -> Result<Network, NetworkError>`** **(openEaC)**: evaluates the network file at `path` and returns the `Network` of its value `value`, or of its only network value ([Choosing the value](networks.md#choosing-the-value)). Each `NetworkError` is one of:
  - `Io`, the file cannot be read ("body.star: No such file or directory");
  - `Starlark`, an error in the file or a file it loads, with its traceback ("…: the network does not load:" and the engine's message);
  - `NoValue` (no network value, or not the one named), `Ambiguous` (several, none named), `NotANetwork`, `UnknownLanguage`;
  - `Invalid`, a value netsim cannot use. `network.star` never makes one.
- **`network::evaluate(path) -> Result<Module, NetworkError>`** evaluates any Starlark file the same way. `Module::get(name)` gives a value as plain data, and `top_level_names()` the names the file assigns. Tests use it to run `network.star`'s own functions.
- **`Network`** **(openEaC)**:
  - fields: `name`, `language`, `contributors`;
  - lookups: `buses()`, `bus(name)`, `ecus()` (each `name`, `origin`, `claimed_by`), `ecu(name)`, `frames()`, `frame(name)` **(openEaC)**, `signal(name)`, `frame_of(signal)`, `frame_by_id(bus, can_id)`, `sent_by(ecu)` **(openEaC)** (in order);
  - `value()`: the whole value as a `value::Value`, for `show --format json`. `Value` is plain data (None, booleans, integers, floats, strings, lists and dicts). Its dicts keep their order and may have integer keys, which `serde_json::Value` cannot hold. `Value::to_json(2)` writes it as `show --format json` prints it.
- **`network::Frame`**: `name`, `bus`, `id`, `sender`, `length`, and its `pdu` (`name`, `send`, `period_ms`, `signals`), as in the network value. `send` is `Periodic`, `OnChange` or `Mixed`.
- **`Signal`**: `name`, `start_bit`, `bits`, `byte_order`, `signed`, `init`, `conversion`, `receivers` (each an `ecu` and its `timeout_ms`), plus its bit layout, computed once when the network is loaded (`Signal::new`, which refuses a Signal that does not fit in 8 bytes). Decoding a Signal is then a shift and a mask.
- **`show::show_text(&Network)`**, **`show_json(&Network)`**: what `netsim show` prints.

## Signals

Raw values are `i128`: an unsigned 64-bit Signal goes beyond `i64`. Numbers of the network (a factor, an offset, a physical value) are a `Number`, either `Int(i128)` or `Float(f64)`. An integer stays one: an integer factor and offset give an integer physical value ([Physical values](networks.md#physical-values)).

- `codec::encode(frame, values: &[(&str, i128)]) -> Vec<u8>`: the bytes of a Frame, with `values` and the other Signals at their `init`. `encode_with(frame, |signal| Option<i128>)` does the same from a function.
- `codec::decode(frame, data: &[u8]) -> Vec<(&str, i128)>` **(openEaC)**: every Signal of the Frame, in the PDU's order. `decode_each(frame, data, |signal, raw|)` does the same without allocating, and `decode_signal(signal, data)` decodes one Signal.
- `codec::physical(signal, raw) -> Physical`, where `Physical` is `Number(Number)` or `Named(&str)`.
- `codec::raw(signal, Physical) -> Result<i128, CodecError>`. It rounds half to even; its errors name the Signal ("DoorOpen has no value named 'ajar'").
- `codec::signal_bits(signal) -> Vec<i64>`: the bits a Signal covers, as `network.star` numbers them.

## Bus Channels

**`channel::BusChannel::connect(path, ConnectOptions) -> io::Result<BusChannel>`**: connects to the Unix socket at `path`, retrying every 20 ms until it accepts or `connect_timeout` passes (the error is then the last one), or until `alive()` returns false (a `ConnectionAborted` error). Its reader starts at once. Listeners given here see every frame from the first. `ConnectOptions` holds `connect_timeout` (5 s), `on_received`, `on_sent`, `alive` and `queue_received` (true); `ConnectOptions::default()` gives these. ([The Bus Channel client](bus-channel-client.md) has the rules.)

| Member | |
|---|---|
| `hello() -> Option<Hello>` **(openEaC)** | `version` and `controller` of the last hello. |
| `joined_running()` | Its first run was not a hello. |
| `is_closed()`, `wait_closed(timeout)` | Whether the channel has closed. |
| `error() -> Option<ProtocolError>` | What stopped its reader. |
| `start(timeout) -> Result<Start, ProtocolError>` | `Start` is `Hello`, `Running`, `Silent` or `Closed`; an error for an unknown version. |
| `expect_hello(timeout) -> Result<u8, ProtocolError>` | The controller id of a hello that came first. |
| `wait_hello(timeout) -> bool` | True once a hello has come. |
| `request_hello(timeout) -> Result<u8, ChannelError>` **(openEaC)** | Asks for a hello and returns its controller id. `ChannelError` is `Protocol` (no answer) or `Closed` (the channel closed first). |
| `receive(timeout) -> Option<channel::Frame>` **(openEaC)** | The next frame the ECU sent (from the channel's queue), or `None` after `timeout`, or at once once closed. |
| `send(can_id: u32, data: &[u8], extended: bool) -> io::Result<channel::Frame>` **(openEaC)** | Writes a frame to the ECU; an error when the ECU side is gone. |
| `send_raw(wire: &[u8]) -> io::Result<()>` **(openEaC)** | Writes bytes as they are, a malformed record too. |
| `listen(f)`, `listen_sent(f)` | Adds a listener of received or sent frames. |
| `close()` | Closes the channel. |

**`channel::Frame`** **(openEaC)** (a `Copy` struct) has `can_id`, `data()`, `time_us` (ECU time of a frame the ECU sent; 0 otherwise), `extended` and `host_time` (`Instant`, when read or written). Two frames are equal when everything but their `host_time` is. `Frame::new(can_id, data, time_us, extended, host_time)` gives `None` for more than 8 bytes.

The protocol itself:

- `cobs_encode(data, &mut out)` appends the encoding and its `0x00`;
- `cobs_decode(run, &mut out) -> Result<(), MalformedCobs>`;
- `parse_record(record, host_time) -> Option<Record>`, where `Record` is `Hello { version, controller }` or `Frame(Frame)`, and `None` is a record a receiver drops;
- `frame_record(can_id, data, extended, time_us, &mut out)` and `hello_request_record()`;
- the constants `PROTOCOL_VERSION` (2, the newest version netsim speaks), `KNOWN_VERSIONS`, `MAX_LENGTH` and `MAX_WIRE_RUN`.

## Step protocol

`step::StepPipes::open(input, output)` opens an ECU's two pipes once it holds them; `hello()`, `write()` and `finish()` run it one Step at a time ([Simulation time](simulation-time.md)). `parse_step_record`, `push_step_frame`, `push_run` and `push_step_hello_request` are the records.

## ECU

**`ecu::Ecu::new(command, channels)`** **(openEaC)**: a builder that runs an ECU Application. `command` is a list of arguments; `channels` is a list of (bus, socket path) pairs, in the order of the controllers. The builder takes:

- `.connect_timeout(d)` (5 s) and `.cwd(p)`, the command's folder;
- listeners, called on reader threads: `.on_received(f)` and `.on_sent(f)` (bus and frame) for each channel, attached before anything is read, and `.on_console(f)`;
- `.queue_received(false)`: the channels keep no frames for `receive()`. `.exits_with_ecu(true)`: the command runs as long as the ECU does, so connecting gives up as soon as it exits;

then **`.start() -> Result<Ecu, EcuError>`** **(openEaC)**: removes files at the socket paths, runs the command (stdin closed, stdout and stderr as its console), connects each channel in order, and waits for each one's hello (5 s). On a failure it stops what it started.

| Member | |
|---|---|
| `channel(bus) -> Option<BusChannel>` **(openEaC)**, `channels() -> Vec<(String, BusChannel)>` **(openEaC)** | Its Bus Channels (a `BusChannel` is a handle: cloning it shares the channel), `None` for a bus it has none on; `channels()` in the order of the controllers. |
| `console() -> Vec<String>` **(openEaC)** | Every console line so far, in order. |
| `wait_console(pattern: &str, timeout) -> Result<String, ConsoleTimeout>` **(openEaC)** | Waits for the next console line matching the regular expression, among lines not read yet, and returns it. `ConsoleTimeout` carries the console. Each line is read once: lines before the match are read too, and lines printed before the call count. |
| `drain_console()` **(openEaC)** | Marks every line so far as read. Call it before an action to ignore older lines. |
| `pid()` | The command's process. |
| `stop()` **(openEaC)** | Closes the channels, sends `SIGTERM` (then `SIGKILL` after 10 s), and removes the files at the socket paths. Dropping the `Ecu` does it too. |

## Rest of Bus

**`rest_of_bus::RestOfBus::new(network: Arc<Network>, ecus_under_test, channels)`** **(openEaC)**: plays every ECU but those under test, on the buses of `channels`. `channels` maps each bus to a `BusChannel` (so `door.channels()` will do) or to an `Arc<dyn FrameSink>`: the trait **`FrameSink`** (`fn send(&self, can_id: u32, data: &[u8])`) is what the Simulation's routers implement. Both go through the trait `IntoFrameSink`. [The Rest of Bus](rest-of-bus.md) has the rules.

| Member | |
|---|---|
| `start() -> Result<RestOfBus, ..>` **(openEaC)** | Starts sending. |
| `set(&[("LockRequest", 1)]) -> Result<(), UnknownSignal>` **(openEaC)** | Sets raw Signal values; sends on-change and mixed Frames whose Signals changed. An error for a Signal it does not send. |
| `silence(ecu)` **(openEaC)**, `resume(ecu)` | Stops and resumes sending an ECU's Frames. |
| `stop()` **(openEaC)** | Stops and waits; dropping it does too. |
| `schedule() -> Schedule` | In simulation time, instead of `start()`: whoever holds the clock calls `send_due(now_ns)`. |
| `frames()`, `values()`, `error()` | Its Frames, the current Signal values, the error that stopped it. |

## ECU Manifests

- **`manifest::load(path) -> Result<EcuManifest, ManifestError>`** **(openEaC)**: reads and checks an ECU Manifest ([spec](../../spec/ecu-manifest.md)). Its errors name the file.
- **`EcuManifest`**: `path`, `application`, `ecu`, `channels` (each `bus`, `kind`, `socket`, `controller`), `command` (or `None`), `network_file`, `network_value`, and `directory()`. Every path is absolute. `check(&Network)` **(openEaC)** fails when its ECU or a bus is not in the network; `ecu_process() -> Result<ecu::Builder, ManifestError>` gives the builder that runs it, from its folder (the connect timeout and the listeners go on the builder). `step` (or `None`) holds how it runs in simulation time: `command`, `input` and `output`.
- **`paths`** **(openEaC)**: `normpath`, `abspath`, `relpath` as netsim writes paths in its files and messages, and `strerror` (an OS error without Rust's "(os error N)").

## Simulations

- **`simulation::SimulationSetup`** offers `load(path)` (a Simulation file), `new(ecus)`, `with_network(file, value)`, `save(path)`, `check()` and `create(connect_timeout) -> Result<Simulation, SimulationError>` (not started, in simulation time). `create_with(connect_timeout, time, kinds)` also takes a `SimulationTime` (below) and the kinds of outside connections the Simulation may use; with `create`, a setup that has connections is an error. `create_in_host_time(connect_timeout, kinds)` makes one that runs in host time. `check()` does what `create` does before it makes the Simulation, but for looking up each connection's kind. It loads the manifests and the network, checks them against each other, and returns a `CheckedSetup` (the network, the manifests and whether each is attached to, the connections). `SetupEcu::new(manifest, attach)` makes the path absolute.
- **`Simulation`** offers `start()`, `wait(timeout)`, `stop()`, `abort()`, `info()`, `state()`, `ecus()`, `network()`, `console(application)`, `played_frames()` (the names of the Frames the Rest of Bus sends while it runs), `set(&[(signal, raw)])`, `silence(ecu)` and `resume(ecu)` (as the [Rest of Bus](#rest-of-bus)'s), and `subscribe(capacity) -> Subscription`, with `unsubscribe(id)` ([The Simulation](simulation.md)). A `Subscription` holds a bounded channel (`events`) and its `id`. A subscriber that falls behind loses events and then gets one `Event::Lagged(count)`; it never slows the bus. The command line subscribes this way too, so it may lose Trace lines that stdout could not take ([The command line](../user/cli.md#output)). The Simulation is stopped when dropped.
- **Simulation time** ([its page](simulation-time.md)): `create_with` takes a `SimulationTime { step, pace, duration, held }`; `SimulationTime::default()` is Steps of 1 ms, `Pace::Fastest`, without a duration. `simulation_time()` is the time reached (`None` in host time), `set_pace(Pace)` changes the pace while it runs, and `waits_for()` names the ECU Application it has waited for longer than 1 s, or the kind of its outside connection. `clock_broke()` is true when the run ended because [the clock of that connection](simulation-time.md#with-an-outside-connection) could not go on. `CheckedSetup::check_simulation_time(kinds)` says whether a setup can run in it. `run_until(t) -> bool` runs it up to t, where it [stands still](simulation-time.md#standing-still); with `held`, it stands at 0 once started. A subscriber then loses no event: the Simulation waits for it, and so does `start()`. Read the events on another thread than the one that calls it, or give the channel room for them. `unsubscribe(id)` lets a waiting Simulation go on.
- **`connection`** holds what every kind of outside connection shares ([Outside connections](simulation.md#outside-connections)): `SetupConnection` and `SharedBus` (a setup's `connections`), the trait **`ConnectionKind`** (`name()`, `check(setup)`, `open(setup, events) -> Result<Box<dyn OutsideConnection>, String>`; for simulation time, `has_clock()` and `open_with_clock(setup, events, step)`, which by default say that it has none), the trait **`OutsideConnection`** (`send(bus, can_id, data, extended)`, `close()`, and with a clock `next_step(go_on) -> NextStep`: the last step is finished, wait for the next), and `ConnectionEvents`, through which an open connection tells the Simulation what it received (`received(bus, &OutsideFrame)`) and `note(text)`. Buses always go by the network's name of them.
- **`Event`** is an enum: `Simulation(SimState)`, `Ecu(EcuInfo)`, `Trace(Entry)`, `Console`, `Note` and `Lagged`. `to_json()` (or `write_json(&mut String)`) gives the event as JSON ([Events](simulation.md#events)), without `seq` (the GUI's Workspace numbers events); `Lagged` is `{"type": "lagged", "count": n}`. `EcuInfo::dropped` lists, per bus, the Frames dropped to an ECU under test ([Lost Frames](simulation.md#lost-frames)). `EcuInfo::to_json()` and `SimulationInfo::to_json()` give the forms the GUI's API sends.
- **`trace::Entry`**: `to_json()` (or `write_json(&mut String)`) gives its JSON line, `text()` its text line ([The Trace](trace.md)).

## openEaC's Black-box Tests

[`examples/openeac-blackbox/`](../../examples/openeac-blackbox/) is what openEaC holds in `testbed/blackbox/`, with its own path to `netsim-core`. It builds here (CI formats, lints and builds it) and passes against openEaC's Door. A change of this API changes it in the same change; openEaC copies it again when it moves its pin. A test reads:

```rust
let door = Ecu::new(command, [("Body", sock)]).start()?;
let rest = RestOfBus::new(network.clone(), ["Door"], door.channels()).start()?;
rest.set(&[("LockRequest", 2)])?;
door.wait_console(r"^LockRequest 2$", Duration::from_secs(2))?;
```
