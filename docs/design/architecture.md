<!-- SPDX-License-Identifier: Apache-2.0 -->

# Architecture

netsim is one process (Rust, [ADR 0004](../../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md)) with one core, the **Simulation**, and two front ends that drive it: the command line and the GUI. Everything that knows about ECUs, Signals or the Rest of Bus is in the core. A front end only sets a Simulation up, starts and stops it, and shows its events.

```
            ┌──────────── front ends ────────────┐
            │  cli (netsim …)     gui (netsim gui)│   the netsim crate
            │                      Workspace      │   (the command)
            │                      HTTP server ◄──┼── browser (gui/: React)
            └───────┬───────────────────┬─────────┘
                    │ SimulationSetup   │ subscribe(capacity)
                    ▼                   │           the netsim-core crate (the library)
   ┌──────────────────────── Simulation ─────────────────────────┐
   │  ECUs under test ──── Ecu (runs the command) / StepPipes    │
   │  clock ─────────────── one Step after the other: carries    │
   │                        the Frames between all on the buses  │
   │  Rest of Bus ───────── sends when the clock says            │
   │  Trace ─────────────── decodes each Frame into an entry     │
   └──────┬──────────────────────┬─────────────────────┬─────────┘
          │                      │                     │
     network (Starlark,     codec (Signals        manifest, Simulation
     the starlark crate)    <-> bytes)            files (JSON)
```

## The parts

Most parts are modules of `netsim-core` (`rust/netsim-core/src/`). silkit is a crate of its own (`rust/netsim-silkit/`), cli and gui are in the `netsim` crate (`rust/netsim/src/`), and the front end is in `gui/`.

| Part | Owns | Page |
|---|---|---|
| network, eval, value | Evaluating a network file, choosing its value, the views of it the others use (Frames by id, Signals by name). | [Networks and Signals](networks.md) |
| codec | Placing Signals in a Frame, encoding and decoding them, Conversions. | [Networks and Signals](networks.md#signals-in-a-frame) |
| show | The text and JSON forms of a network (`netsim show`). | [Networks and Signals](networks.md#netsim-show) |
| frame | A CAN Frame, as netsim carries it. | [The library API](library-api.md#step-protocol) |
| step | The step protocol: its records, and netsim's end of an ECU's pipes. | [Simulation time](simulation-time.md) |
| ecu | Running an ECU Application's command, reading its console, stopping it. | [The library API](library-api.md#ecu) |
| manifest | Reading and checking ECU Manifests. | [spec/ecu-manifest.md](../../spec/ecu-manifest.md) |
| simulation | `SimulationSetup` (what a Simulation is made of, and Simulation files) and `Simulation` (running it, its events). | [The Simulation](simulation.md), [spec/simulation-file.md](../../spec/simulation-file.md) |
| connection | What every kind of outside connection does; it knows no kind. | [The Simulation](simulation.md#outside-connections) |
| rest_of_bus | Sending the Frames of the ECUs that are not under test. | [The Rest of Bus](rest-of-bus.md) |
| trace | Turning a Frame into a Trace entry, and an entry into a line of text. | [The Trace](trace.md) |
| simulation's `clock` | Running all that is on the buses, one Step after the other. | [Simulation time](simulation-time.md) |
| paths, pyfmt | Paths, numbers and strings as netsim writes them in files, messages and the Trace. | [The library API](library-api.md) |
| sys | The few system calls the standard library does not offer. | |
| silkit | The outside connection of kind `silkit`. | [The SIL Kit connection](sil-kit.md) |
| cli (`main.rs`, `signals.rs`) | The `netsim` command: parsing, printing events, exit status, Ctrl-C. | [The command line](../user/cli.md) |
| gui (`gui/`) | The Workspace (what the GUI edits and runs, and its history), the HTTP server and its event stream. | [The GUI server](gui-server.md) |
| `gui/` (front end) | What the browser holds and shows. | [The GUI front end](gui-front-end.md) |

## Rules between the parts

- **One core.** The CLI and the GUI both make a `Simulation` from a `SimulationSetup` and listen to its events. Neither has step protocol, decoding or Rest of Bus logic of its own.
- **The library never knows the GUI.** `netsim-core` (the crate openEaC's Black-box Tests use) has no GUI and no HTTP; the GUI's server lives in the `netsim` binary. A test checks this.
- **The browser only displays and sends commands.** Decoding, states and files stay in netsim. The front end receives entries already decoded.
- **Few crates.** `netsim-core` depends on `starlark` (at openEaC's version), `serde_json` and `regex`; the binary adds `clap`, and `axum` on `tokio` for the GUI's server (with `futures-core` for its event stream's body), and uses `serde_json` too; `netsim-silkit` adds `libloading`, to load SIL Kit's library when a Simulation uses it. Each is on ADR 0004's allowed list. The front end's npm packages are only needed to build it: the built files are embedded in the binary.
- **The network model is openEaC's.** netsim evaluates network files from their path and never copies `network.star`. The one exception is `signal_bits`, checked against the original by a test ([ADR 0001](../../adr/0001-python-reading-network-files-by-path.md)).
- **One netsim per ECU.** An ECU's pipes serve a single netsim, which locks them: everything that must see the ECU's Frames goes through its Simulation.
- **The core knows no kind of outside connection.** `netsim-core` defines what one does (`ConnectionKind`, `OutsideConnection`); each kind is a crate of its own (`netsim-silkit`), which the front ends give to the Simulation ([ADR 0006](../../adr/0006-outside-tools-join-buses-through-outside-connections.md)).
- **netsim judges no timing.** It decides when an ECU may run, and shows when each Frame was sent, but never judges an ECU's periods and timeouts: whoever tests the ECU does (as openEaC's Black-box Tests do), and its real timing is judged on hardware ([ADR 0005](../../adr/0005-netsim-judges-no-timing.md)).
- **Only the pace and the notes follow the host's clock.** Everything else follows simulation time, so that two runs give the same Trace ([ADR 0007](../../adr/0007-simulations-run-in-simulation-time.md)).

## Threads

One thread runs a Simulation, so that its Frames always go in the same order. What waits for something else has a thread of its own:

| Thread | Does | One per |
|---|---|---|
| `clock` | Runs the ECUs under test one Step after the other, sends the Rest of Bus, carries the Frames and sees ECUs end. | Simulation |
| console reader (`ecu-console`) | Reads an ECU Application's stdout and stderr, line by line. | started ECU under test |
| SIL Kit's own | Receive the Frames of a SIL Kit bus, and tell of tools that join and leave. | `silkit` connection |
| printer | Prints the events of the CLI's subscription. | `netsim` command |
| Workspace runner (`gui-run`), forwarder (`gui-events`) | Starts a Simulation, waits for it to end or be stopped, stops it; numbers the events of the Workspace's subscription. | GUI Simulation |
| HTTP | tokio's threads carry connections; each request is handled on a blocking thread, and each open event stream has a thread of its own (`gui-stream`). | request |

Events are emitted on whichever thread caused them, into a bounded channel per subscriber. The Simulation waits for a subscriber whose channel is full, so that none loses an event ([Waiting](simulation-time.md#waiting)).

## Events

A Simulation tells its front ends everything through events (`Event`, written as JSON objects with a `type`): `simulation` (its state), `ecu` (an ECU under test changed), `trace` (a Frame, decoded), `console` (a line of an ECU's console), `note` (a message for the person running it) and `lagged` (this subscriber lost events). [The Simulation](simulation.md#events) defines each. The GUI's Workspace adds `state`, `clock` and `reset`, and a sequence number on each ([The GUI server](gui-server.md#events-and-their-numbers)).

## Platforms

Linux (x86_64 and aarch64) and WSL 2. An ECU's step pipes are named pipes (FIFOs). On WSL they must be on the Linux file system, and the Windows browser reaches the GUI on `127.0.0.1`.
