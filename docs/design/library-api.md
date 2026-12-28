<!-- SPDX-License-Identifier: Apache-2.0 -->

# The library API

netsim's core is a Rust library, the crate `netsim-core` (`rust/netsim-core`, [ADR 0004](../../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md)). openEaC's Black-box Tests use it: openEaC holds this repository as its submodule `tools/netsim`, pinned at a commit, and its tests (`testbed/blackbox/`) depend on `tools/netsim/rust/netsim-core` by path. What they call is an API: changing it breaks them once openEaC moves to the new commit. This page lists that API, marked **(openEaC)** where openEaC uses it today, and what the rest of netsim builds on.

`netsim-core` never depends on the GUI: its server lives in the `netsim` binary (`rust/netsim/src/gui/`).

Its conventions:

- **Names:** snake_case functions, CamelCase types. Each kind of thing has its own module: `network`, `value`, `codec`, `show`, `frame`, `step`, `ecu`, `rest_of_bus`, `manifest`, `connection`, `simulation`, `trace`, `paths`.
- **Errors:** a `Result` with one error type per module. Each error implements `std::error::Error`, and its `Display` text is the message netsim prints, word for word.
- **Times:** timeouts are `std::time::Duration`. Blocking calls block the calling thread.
- **Network data:** Frames and Signals are typed structs with the value's fields.
- **Threads:** every handle is `Send + Sync`. Listeners are `Fn(..) + Send + Sync`, and are called on netsim's threads.
- **Cleanup:** `Drop` stops what was started. Dropping a started `Ecu` or a `Simulation` stops it.
- **Numbers and text are in Python's forms** (`pyfmt`, not public): floats as Python's `repr()`, JSON as `json.dumps` writes it, rounding half to even. Tests check the exact text of the Trace, `show` and the messages.

## Networks

- **`network::load(path: &Path, value: Option<&str>) -> Result<Network, NetworkError>`** **(openEaC)**: evaluates the network file at `path` and returns the `Network` of its value `value`, or of its only network value ([Choosing the value](networks.md#choosing-the-value)). Each `NetworkError` is one of:
  - `Io`, the file cannot be read ("body.star: No such file or directory");
  - `Starlark`, an error in the file or a file it loads, with its traceback ("…: the network does not load:" and the engine's message);
  - `NoValue` (no network value, or not the one named), `Ambiguous` (several, none named), `NotANetwork`, `UnknownLanguage`;
  - `Invalid`, a value netsim cannot use. `network.star` never makes one.
- **`network::evaluate(path) -> Result<Module, NetworkError>`** evaluates any Starlark file the same way. `Module::get(name)` gives a value as plain data, and `top_level_names()` the names the file assigns. Tests use it to run `network.star`'s own functions.
- **`Network`** **(openEaC)**:
  - fields: `name`, `language`, `contributors`;
  - lookups: `buses()`, `bus(name)`, `ecus()` (each `name`, `origin`, `claimed_by`), `ecu(name)`, `frames()`, `frame(name)` **(openEaC)**, `signal(name)`, `frame_of(signal)`, `frame_by_id(bus, can_id)`, `frame_index_by_id(bus, can_id)` (its place in `frames()`), `sent_by(ecu)` **(openEaC)** (in order);
  - `value()`: the whole value as a `value::Value`, for `show --format json`. `Value` is plain data (None, booleans, integers, floats, strings, lists and dicts; a number of a JSON file keeps its text). Its dicts keep their order and may have integer keys, which `serde_json::Value` cannot hold. `Value::to_json(2)` writes it as `show --format json` prints it.
- **`Network::from_value(value, name)`** makes one from a value already evaluated. `LANGUAGES` are the Network Languages netsim reads.
- **`network::Frame`**: `name`, `bus`, `id`, `sender`, `length`, and its `pdu` (`name`, `send`, `period_ms`, `signals`), as in the network value. `send` is `Periodic`, `OnChange` or `Mixed`.
- **`Signal`**: `name`, `start_bit`, `bits`, `byte_order`, `signed`, `init`, `conversion`, `receivers` (each an `ecu` and its `timeout_ms`), plus its bit layout, computed once when the network is loaded (`Signal::new`, which refuses a Signal that does not fit in 8 bytes). Decoding a Signal is then a shift and a mask.
- **`show::show_text(&Network)`**, **`show_json(&Network)`**: what `netsim show` prints.

## Signals

Raw values are `i128`: an unsigned 64-bit Signal goes beyond `i64`. Numbers of the network (a factor, an offset, a physical value) are a `Number`, either `Int(i128)` or `Float(f64)`. An integer stays one: an integer factor and offset give an integer physical value ([Physical values](networks.md#physical-values)).

- `codec::encode(frame, values: &[(&str, i128)]) -> Vec<u8>`: the bytes of a Frame, with `values` and the other Signals at their `init`. `encode_with(frame, |signal| Option<i128>)` does the same from a function.
- `codec::decode(frame, data: &[u8]) -> Vec<(&str, i128)>` **(openEaC)**: every Signal of the Frame, in the PDU's order. `decode_each(frame, data, |signal, raw|)` does the same without allocating, and `decode_signal(signal, data)` decodes one Signal.
- `codec::physical(signal, raw) -> Physical`, where `Physical` is `Number(Number)` or `Named(&str)`.
- `codec::raw(signal, Physical) -> Result<i128, CodecError>`. It rounds half to even; its errors name the Signal ("DoorOpen has no value named 'ajar'").
- `codec::signal_bits(signal) -> Vec<i64>`: the bits a Signal covers, as `network.star` numbers them. `bits_of(byte_order, start_bit, bits)` does the same without a `Signal`, so also for one that does not fit in 8 bytes.

## Step protocol

- **`frame::Frame`** (a `Copy` struct) is a CAN Frame: `can_id`, `data()`, `time_us` (the ECU's time, for one an ECU sent; 0 otherwise) and `extended`. `Frame::new(can_id, data, time_us, extended)` gives `None` for more than 8 bytes.
- **`step::StepPipes`**: `open(input, output)` opens an ECU's two pipes once it holds them, and locks them; `hello()`, `write()` and `finish()` run it one Step at a time ([Simulation time](simulation-time.md)).
- The records: `parse_step_record(record) -> Option<StepRecord>` (`None` is a record a receiver drops), `frame_record`, `push_step_frame`, `push_run` and `push_step_hello_request`; `cobs_encode(data, &mut out)`, which appends its `0x00`, and `cobs_decode(run, &mut out) -> Result<(), MalformedCobs>`; the constant `STEP_VERSION`.
- For whoever drives `StepPipes`: `new_token()` makes the token of a hello request; `OPEN_RETRY` (5 ms) is how often to try `open()` again, and `WAIT_SLICE` (50 ms) how long a wait lasts before its caller is asked whether to go on.

## ECU

**`ecu::Ecu::new(command)`**: a builder that runs an ECU Application's command, a list of arguments. A Simulation uses it for its ECUs under test. It takes `.cwd(p)`, the command's folder; `.on_console(f)`, called with each console line on the reader's thread; and `.stands_at(step_input)`, the pipe the ECU reads, needed to stop an emulator that stands still. Then **`.start() -> io::Result<Ecu>`** runs the command (stdin closed, stdout and stderr as its console).

| Member | |
|---|---|
| `console() -> Vec<String>` | Every console line so far, in order. |
| `wait_console(pattern: &str, timeout) -> Result<String, ConsoleError>` | Waits for the next console line matching the regular expression, among lines not read yet, and returns it. `ConsoleError::Timeout` carries the console. Each line is read once: lines before the match are read too, and lines printed before the call count. A pattern that is not a regular expression gives `ConsoleError::Pattern` at once. |
| `drain_console()` | Marks every line so far as read. |
| `pid()`, `poll()` | The command's process, and its exit status once it has exited. |
| `terminate()` | Sends `SIGTERM`, and does not wait. |
| `stop()` | Sends `SIGTERM`, a few more times while it goes on, then `SIGKILL` after 10 s (`STOP_GRACE`). Dropping the last clone of the `Ecu` does it too. |

## Rest of Bus

**`rest_of_bus::RestOfBus::new(network: Arc<Network>, ecus_under_test, sinks)`**: plays every ECU but those under test, on the buses of `sinks`, which maps each bus to an `Arc<dyn FrameSink>`: what its Frames go through (`fn send(&self, can_id: u32, data: &[u8])`). A Simulation makes one; tests reach it through the Simulation. [The Rest of Bus](rest-of-bus.md) has the rules.

| Member | |
|---|---|
| `schedule() -> Schedule` | When it sends: whoever holds the clock calls `send_due(now_ns)`. |
| `set(&[("LockRequest", 1)]) -> Result<(), UnknownSignal>` | Sets raw Signal values; sends on-change and mixed Frames whose Signals changed. An error for a Signal it does not send. |
| `silence(ecu)`, `resume(ecu)` | Stops and resumes sending an ECU's Frames. |
| `frames()`, `values()` | Its Frames, the current Signal values. |

## ECU Manifests

- **`manifest::load(path) -> Result<EcuManifest, ManifestError>`** **(openEaC)**: reads and checks an ECU Manifest ([spec](../../spec/ecu-manifest.md)). Its errors name the file.
- **`EcuManifest`**: `path`, `application`, `ecu`, `channels` (each `bus`, `kind`, `controller`), `command` (or `None`), `step` (`input` and `output`), `network_file`, `network_value`, and `directory()`. Every path is absolute. `check(&Network)` **(openEaC)** fails when its ECU or a bus is not in the network; `process()` gives the `ecu::Builder` that runs its command from its folder, or `None` without a command. `FORMAT` is the format it reads, `KINDS` the kinds of bus.
- **`paths`** **(openEaC)**: `normpath`, `abspath`, `relpath` as netsim writes paths in its files and messages, `share_only_the_root` (when a saved path stays absolute), and `strerror` (an OS error without Rust's "(os error N)").

## Simulations

- **`simulation::SimulationSetup`** offers `load(path)` (a Simulation file), `new(ecus)`, `with_network(file, value)`, `save(path)`, `check()` and `create(connect_timeout) -> Result<Simulation, SimulationError>` (not started). `create_with(connect_timeout, time, kinds)` also takes a `SimulationTime` (below) and the kinds of outside connections the Simulation may use; with `create`, a setup that has a connection is an error. `check()` does what `create` does before it makes the Simulation, but for looking up each connection's kind. It loads the manifests and the network, checks them against each other, and returns a `CheckedSetup` (the network, the manifests and whether each is attached to, the connections). `CheckedSetup::check_kinds(kinds)` then checks the connections as `create_with` does. `FORMAT` is the format of its files. `SetupEcu::new(manifest, attach)` makes the path absolute.
- **`Simulation::in_simulation_time(network, manifests, rest_of_bus, connect_timeout, time)`** **(openEaC)** makes one from what is already loaded.
- **`Simulation`** offers `start()`, `wait(timeout)`, `stop()`, `abort()`, `info()`, `state()`, `ecus()`, `network()`, `rest_of_bus()` (whether it plays one), `console(application)`, `played_frames()` (the names of the Frames the Rest of Bus sends while it runs), `set(&[(signal, raw)])`, `silence(ecu)` and `resume(ecu)` (as the [Rest of Bus](#rest-of-bus)'s), and `subscribe(capacity) -> Subscription`, with `unsubscribe(id)` ([The Simulation](simulation.md)). A `Subscription` holds a bounded channel (`events`) and its `id`. The Simulation, `start()` included, waits for a subscriber whose channel is full, so none loses an event: read the events on another thread than the one that calls `run_until`, or give the channel room for them. `unsubscribe(id)` lets a waiting Simulation go on. The Simulation is stopped when dropped.
- **Its clock** ([Simulation time](simulation-time.md)): a `SimulationTime { step, pace, duration, held }`; `SimulationTime::default()` is Steps of 1 ms, `Pace::Fastest`, without a duration. A Step is from `MIN_STEP` to `MAX_STEP`. `simulation_time()` is the time reached, `set_pace(Pace)` changes the pace while it runs, and `waits_for()` names the ECU Application it has waited for longer than 1 s, or the kind of its outside connection. `clock_broke()` is true when the run ended because [the clock of that connection](simulation-time.md#with-an-outside-connection) could not go on. `run_until(t) -> bool` **(openEaC)** runs it up to t, where it [stands still](simulation-time.md#standing-still); with `held`, it stands at 0 once started.
- **`connection`** holds what every kind of outside connection shares ([Outside connections](simulation.md#outside-connections)): `SetupConnection` and `SharedBus` (a setup's `connections`), the trait **`ConnectionKind`** (`name()`, `check(setup)`, `open(setup, events, step) -> Result<Box<dyn OutsideConnection>, String>`), the trait **`OutsideConnection`** (`send(bus, can_id, data, extended)`, `close()`, and `next_step(go_on) -> NextStep`: the last step is finished, wait for the next), and `ConnectionEvents`, through which an open connection tells the Simulation what it received (`received(bus, &OutsideFrame)`) and `note(text)`. Buses always go by the network's name of them.
- **`Event`** is an enum: `Simulation(SimState)`, `Ecu(EcuInfo)`, `Trace(Entry)`, `Console`, `Note` and `Lagged`. `to_json()` (or `write_json(&mut String)`) gives the event as JSON ([Events](simulation.md#events)), without `seq` (the GUI's Workspace numbers events); `Lagged` is `{"type": "lagged", "count": n}`. `EcuInfo::to_json()` and `SimulationInfo::to_json()` give the forms the GUI's API sends.
- **`trace::Entry`**: `to_json()` (or `write_json(&mut String)`) gives its JSON line, `text()` its text line ([The Trace](trace.md)).

## openEaC's Black-box Tests

[`examples/openeac-blackbox/`](../../examples/openeac-blackbox/) is what openEaC holds in `testbed/blackbox/`, with its own path to `netsim-core`. It builds here (CI formats, lints and builds it) and passes against openEaC's Door. A change of this API changes it in the same change; openEaC copies it again when it moves its pin. A test reads:

```rust
let manifest = manifest::load(DOOR_MANIFEST)?;
let time = SimulationTime { held: true, ..SimulationTime::default() };
let sim = Simulation::in_simulation_time(network, vec![(manifest, false)], true, timeout, time)?;
sim.start()?;
sim.run_until(Duration::from_millis(100));
sim.set(&[("LockRequest", 2)])?;
sim.run_until(Duration::from_millis(300));
assert!(sim.console("door").contains(&"LockRequest 2".to_string()));
```
