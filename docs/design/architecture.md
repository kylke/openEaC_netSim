<!-- SPDX-License-Identifier: Apache-2.0 -->

# Architecture

netsim is one Python process with one core, the **Simulation**, and two front ends that drive it: the command line and the GUI. Everything that knows about Bus Channels, Signals or the Rest of Bus is in the core. A front end only sets a Simulation up, starts and stops it, and shows its events.

```
            ┌──────────── front ends ────────────┐
            │  cli (netsim …)     gui (netsim gui)│
            │                      Workspace      │
            │                      HTTP server ◄──┼── browser (gui/: React)
            └───────┬───────────────────┬─────────┘
                    │ SimulationSetup   │ subscribe(events)
                    ▼                   │
   ┌──────────────────────── Simulation ─────────────────────────┐
   │  ECUs under test ──── Ecu (runs the command) / BusChannel   │
   │  one router per bus ── a writer per ECU under test          │
   │  Rest of Bus ───────── sends through the routers            │
   │  Trace ─────────────── decodes each Frame into an entry     │
   └──────┬──────────────────────┬─────────────────────┬─────────┘
          │                      │                     │
     network (Starlark,     codec (Signals        manifest, Simulation
     starlark-pyo3)         <-> bytes)            files (JSON)
```

## The parts

| Part | Owns | Page |
|---|---|---|
| network | Evaluating a network file, choosing its value, the views of it the others use (Frames by id, Signals by name). | [Networks and Signals](networks.md) |
| codec | Placing Signals in a Frame, encoding and decoding them, Conversions. | [Networks and Signals](networks.md#signals-in-a-frame) |
| show | The text and JSON forms of a network (`netsim show`). | [Networks and Signals](networks.md#netsim-show) |
| channel | netsim's side of one Bus Channel: connecting, how it starts, hellos, records, its reader thread. | [The Bus Channel client](bus-channel-client.md) |
| ecu | Running an ECU Application's command, connecting its Bus Channels, reading its console, stopping it. | [The library API](library-api.md#ecu) |
| manifest | Reading and checking ECU Manifests. | [spec/ecu-manifest.md](../../spec/ecu-manifest.md) |
| simulation | `SimulationSetup` (what a Simulation is made of, and Simulation files) and `Simulation` (running it, its events). | [The Simulation](simulation.md), [spec/simulation-file.md](../../spec/simulation-file.md) |
| rest_of_bus | Sending the Frames of the ECUs that are not under test. | [The Rest of Bus](rest-of-bus.md) |
| trace | Turning a Frame into a Trace entry, and an entry into a line of text. | [The Trace](trace.md) |
| cli | The `netsim` command: parsing, printing events, exit status. | [The command line](../user/cli.md) |
| gui | The Workspace (what the GUI edits and runs, and its history), the HTTP server and its event stream. | [The GUI server](gui-server.md) |
| `gui/` (front end) | What the browser holds and shows. | [The GUI front end](gui-front-end.md) |

## Rules between the parts

- **One core.** The CLI and the GUI both make a `Simulation` from a `SimulationSetup` and listen to its events. Neither has channel, decoding or Rest of Bus logic of its own.
- **The library never imports the GUI.** `netsim` (the package openEaC's Black-box Tests import) works without `netsim.gui`; only the `netsim gui` command imports it. A test checks this.
- **The browser only displays and sends commands.** Decoding, states and files stay in Python. The front end receives entries already decoded.
- **One dependency.** The Python package depends only on `starlark-pyo3` (openEaC's dev image installs it for netsim). The GUI's server uses the standard library (`http.server`). The front end's npm packages are only needed to build it, and the built files ship in the wheel.
- **The network model is openEaC's.** netsim evaluates network files from their path and never copies `network.star`. The one exception is `signal_bits`, checked against the original by a test ([ADR 0001](../../adr/0001-python-reading-network-files-by-path.md)).
- **One client per Bus Channel.** The ECU side serves a single client, so everything that must see a channel (the Trace, the Rest of Bus, the other ECUs under test) goes through netsim's one connection to it.
- **ECU time judges an ECU.** Periods and timeouts of an ECU under test are judged in the `time_us` of its Frames, never in when their bytes arrive.

## Threads

A Simulation is concurrent. Every part that waits has a thread of its own, so that nothing slow delays anything else:

| Thread | Does | One per |
|---|---|---|
| channel reader | Reads its socket, splits records, calls the listeners (the Simulation's router and Trace) for each Frame. | Bus Channel |
| console reader | Reads an ECU Application's stdout and stderr, line by line. | started ECU under test |
| writer | Sends the Frames meant for one ECU under test on one bus, from a bounded queue. | ECU under test and bus |
| Rest of Bus | Sends the periodic Frames when due. | Simulation |
| watcher | Every 50 ms, looks for ECUs under test that ended. | Simulation |
| Workspace runner | Starts a Simulation, waits for it to end or be stopped, stops it. | GUI Simulation |
| HTTP handler | One per request; a long one per open event stream. | request |

Events are emitted on whichever thread caused them. Listeners must therefore be quick and thread-safe: the CLI prints under a lock; the Workspace numbers events and queues them for each browser.

## Events

A Simulation tells its front ends everything through events, plain dicts with a `type`: `simulation` (its state), `ecu` (an ECU under test changed), `trace` (a Frame, decoded), `console` (a line of an ECU's console) and `note` (a message for the person running it). [The Simulation](simulation.md#events) defines each. The GUI's Workspace adds `state` and `reset`, and a sequence number on each ([The GUI server](gui-server.md#events-and-their-numbers)).

## Platforms

Linux and WSL 2, Python 3.11 or later. Bus Channels are Unix sockets (`AF_UNIX`). On WSL they must be on the Linux file system, and the Windows browser reaches the GUI on `127.0.0.1`.
