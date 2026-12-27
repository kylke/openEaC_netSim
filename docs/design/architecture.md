<!-- SPDX-License-Identifier: Apache-2.0 -->

# Architecture

netsim is one process (Rust, [ADR 0004](../../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md)) with one core, the **Simulation**, and two front ends that drive it: the command line and the GUI. Everything that knows about Bus Channels, Signals or the Rest of Bus is in the core. A front end only sets a Simulation up, starts and stops it, and shows its events.

```
            ┌──────────── front ends ────────────┐
            │  cli (netsim …)     gui (netsim gui)│   the netsim crate
            │                      Workspace      │   (the command)
            │                      HTTP server ◄──┼── browser (gui/: React)
            └───────┬───────────────────┬─────────┘
                    │ SimulationSetup   │ subscribe(capacity)
                    ▼                   │           the netsim-core crate (the library)
   ┌──────────────────────── Simulation ─────────────────────────┐
   │  ECUs under test ──── Ecu (runs the command) / BusChannel   │
   │  one router per bus ── a writer per ECU under test,         │
   │                        and per outside connection           │
   │  Rest of Bus ───────── sends through the routers            │
   │  Trace ─────────────── decodes each Frame into an entry     │
   └──────┬──────────────────────┬─────────────────────┬─────────┘
          │                      │                     │
     network (Starlark,     codec (Signals        manifest, Simulation
     the starlark crate)    <-> bytes)            files (JSON)
```

## The parts

Each part is a module of `netsim-core` (`rust/netsim-core/src/`), but for silkit, a crate of its own (`rust/netsim-silkit/`), and the last three, which are the `netsim` crate's (`rust/netsim/src/`) and the front end's.

| Part | Owns | Page |
|---|---|---|
| network, eval, value | Evaluating a network file, choosing its value, the views of it the others use (Frames by id, Signals by name). | [Networks and Signals](networks.md) |
| codec | Placing Signals in a Frame, encoding and decoding them, Conversions. | [Networks and Signals](networks.md#signals-in-a-frame) |
| show | The text and JSON forms of a network (`netsim show`). | [Networks and Signals](networks.md#netsim-show) |
| channel | netsim's side of one Bus Channel: connecting, how it starts, hellos, records, its reader thread. | [The Bus Channel client](bus-channel-client.md) |
| step | The step protocol: its records, and netsim's end of an ECU's pipes. | [Simulation time](simulation-time.md) |
| ecu | Running an ECU Application's command, connecting its Bus Channels, reading its console, stopping it. | [The library API](library-api.md#ecu) |
| manifest | Reading and checking ECU Manifests. | [spec/ecu-manifest.md](../../spec/ecu-manifest.md) |
| simulation | `SimulationSetup` (what a Simulation is made of, and Simulation files) and `Simulation` (running it, its events). | [The Simulation](simulation.md), [spec/simulation-file.md](../../spec/simulation-file.md) |
| connection | What every kind of outside connection does; it knows no kind. | [The Simulation](simulation.md#outside-connections) |
| rest_of_bus | Sending the Frames of the ECUs that are not under test. | [The Rest of Bus](rest-of-bus.md) |
| trace | Turning a Frame into a Trace entry, and an entry into a line of text. | [The Trace](trace.md) |
| simulation's `clock` | Running a Simulation in simulation time. | [Simulation time](simulation-time.md) |
| paths, pyfmt | Paths and numbers written as netsim writes them in files, messages and the Trace. | [The library API](library-api.md) |
| silkit | The outside connection of kind `silkit`. | [The SIL Kit connection](sil-kit.md) |
| cli (`main.rs`, `signals.rs`) | The `netsim` command: parsing, printing events, exit status, Ctrl-C. | [The command line](../user/cli.md) |
| gui (`gui/`) | The Workspace (what the GUI edits and runs, and its history), the HTTP server and its event stream. | [The GUI server](gui-server.md) |
| `gui/` (front end) | What the browser holds and shows. | [The GUI front end](gui-front-end.md) |

## Rules between the parts

- **One core.** The CLI and the GUI both make a `Simulation` from a `SimulationSetup` and listen to its events. Neither has channel, decoding or Rest of Bus logic of its own.
- **The library never knows the GUI.** `netsim-core` (the crate openEaC's Black-box Tests use) has no GUI and no HTTP; the GUI's server lives in the `netsim` binary. A test checks this.
- **The browser only displays and sends commands.** Decoding, states and files stay in netsim. The front end receives entries already decoded.
- **Few crates.** `netsim-core` depends on `starlark` (at openEaC's version), `serde_json` and `regex`; the binary adds `clap`, and `axum` on `tokio` for the GUI's server (with `futures-core` for its event stream's body), and uses `serde_json` too; `netsim-silkit` adds `libloading`, to load SIL Kit's library when a Simulation uses it. Each is on ADR 0004's allowed list. The front end's npm packages are only needed to build it: the built files are embedded in the binary.
- **The network model is openEaC's.** netsim evaluates network files from their path and never copies `network.star`. The one exception is `signal_bits`, checked against the original by a test ([ADR 0001](../../adr/0001-python-reading-network-files-by-path.md)).
- **One client per Bus Channel.** The ECU side serves a single client, so everything that must see a channel (the Trace, the Rest of Bus, the other ECUs under test) goes through netsim's one connection to it.
- **The core knows no kind of outside connection.** `netsim-core` defines what one does (`ConnectionKind`, `OutsideConnection`); each kind is a crate of its own (`netsim-silkit`), which the front ends give to the Simulation ([ADR 0006](../../adr/0006-outside-tools-join-buses-through-outside-connections.md)).
- **netsim judges no timing.** It schedules the Rest of Bus, in host time or simulation time, and shows each Frame's ECU time, but judges neither: an ECU under test's periods and timeouts can only be judged in the `time_us` of its Frames, never in when their bytes arrive (as openEaC's Black-box Tests do), and its real timing on hardware ([ADR 0005](../../adr/0005-netsim-judges-no-timing.md)).

## Threads

A Simulation is concurrent. Every part that waits has a thread of its own, so that nothing slow delays anything else:

| Thread | Does | One per |
|---|---|---|
| channel reader (`bus-channel`) | Reads its socket, splits records, calls the listeners (the Simulation's router and Trace) for each Frame. | Bus Channel |
| console reader (`ecu-console`) | Reads an ECU Application's stdout and stderr, line by line. | started ECU under test |
| `writer` | Sends the Frames meant for one ECU under test, or one outside connection, on one bus, from a bounded queue. | ECU under test or outside connection, and bus |
| SIL Kit's own | Receive the Frames of a SIL Kit bus, and tell of tools that join and leave. | `silkit` connection |
| Rest of Bus (`rest-of-bus`) | Sends the periodic Frames when due. | Simulation |
| `watcher` | Every 50 ms, looks for ECUs under test that ended. | Simulation |
| `clock` | In simulation time only, in place of the channel readers, the writers, the Rest of Bus and the watcher. | Simulation |
| printer | Prints the events of the CLI's subscription. | `netsim` command |
| Workspace runner (`gui-run`), forwarder (`gui-events`) | Starts a Simulation, waits for it to end or be stopped, stops it; numbers the events of the Workspace's subscription. | GUI Simulation |
| HTTP | tokio's threads carry connections; each request is handled on a blocking thread, and each open event stream has a thread of its own (`gui-stream`). | request |

Events are emitted on whichever thread caused them, into a bounded channel per subscriber. Emitting never waits: a subscriber that falls behind loses events and is told how many (`Event::Lagged`). In simulation time, the Simulation waits for it instead.

## Events

A Simulation tells its front ends everything through events (`Event`, written as JSON objects with a `type`): `simulation` (its state), `ecu` (an ECU under test changed), `trace` (a Frame, decoded), `console` (a line of an ECU's console) and `note` (a message for the person running it). [The Simulation](simulation.md#events) defines each. The GUI's Workspace adds `state` and `reset`, and a sequence number on each ([The GUI server](gui-server.md#events-and-their-numbers)).

## Platforms

Linux (x86_64 and aarch64) and WSL 2. Bus Channels are Unix sockets (`AF_UNIX`). On WSL they must be on the Linux file system, and the Windows browser reaches the GUI on `127.0.0.1`.
