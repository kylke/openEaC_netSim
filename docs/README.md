<!-- SPDX-License-Identifier: Apache-2.0 -->

# netsim documentation

The Network Simulator (`netsim`) is the Bus Side of the CAN Bus Channels of emulated ECUs. It runs ECU Applications as ECUs under test, plays the Rest of Bus of a network around them, and shows the Trace of everything on the bus, from a command line or a GUI in the browser. Its capitalized terms (Bus Channel, Rest of Bus, Trace…) are defined in [GLOSSARY.md](../GLOSSARY.md).

Pick the part you need:

## Using netsim

| Page | Read it to… |
|---|---|
| [Getting started](user/getting-started.md) | install netsim and run a first Simulation around openEaC's Door ECU |
| [The command line](user/cli.md) | look up every `netsim` command, option, output and exit status |
| [The GUI](user/gui.md) | use `netsim gui`: add ECUs under test, start a Simulation, read its Trace |
| [Sharing buses through SIL Kit](user/sil-kit.md) | put other programs, such as virtual ECUs of other companies, on a Simulation's buses |
| [Writing an ECU Manifest](user/ecu-manifests.md) | describe your own ECU Application so that netsim can run it |

## How netsim works

These pages describe what netsim does, precisely enough to rewrite it from them. Where they and the code disagree, one of them has a bug.

| Page | What it covers |
|---|---|
| [Architecture](design/architecture.md) | the parts of netsim, what each owns, its threads and the rules between them |
| [Networks and Signals](design/networks.md) | reading a network file, choosing its value, placing and converting Signals, `netsim show` |
| [The Bus Channel client](design/bus-channel-client.md) | netsim's side of the Bus Channel protocol: connecting, how a channel starts, hellos, records |
| [The Simulation](design/simulation.md) | checks, ECU states, starting and attaching, the router of each bus, ending and stopping, events |
| [Simulation time](design/simulation-time.md) | running it on one shared clock: Steps, the order of Frames, pace, waiting |
| [The Rest of Bus](design/rest-of-bus.md) | which Frames it sends, when, and with which values |
| [The Trace](design/trace.md) | the fields of a Trace entry, its problems, its times, its text and JSON forms |
| [The SIL Kit connection](design/sil-kit.md) | how netsim joins SIL Kit's CAN buses, and what does not cross |
| [The GUI server](design/gui-server.md) | the Workspace, the HTTP API, the event stream, history and security |
| [The GUI front end](design/gui-front-end.md) | what the browser holds, how it applies events, filters and displays |
| [The library API](design/library-api.md) | `netsim-core`, the Rust API that openEaC's Black-box Tests use, and must keep working |

## File formats and protocols

| Spec | Owner |
|---|---|
| [Bus Channel protocol](../spec/bus-channel.md) | openEaC: a verbatim copy, never edited here |
| [Step protocol](../spec/step-protocol.md) | openEaC: a verbatim copy, never edited here |
| [ECU Manifest](../spec/ecu-manifest.md) (`netsim-ecu/1`) | netsim |
| [Simulation file](../spec/simulation-file.md) (`netsim-simulation/1`) | netsim |

## Decisions

The [ADRs](../adr/) say why netsim is built as it is:

- [0001](../adr/0001-python-reading-network-files-by-path.md): network files read by their path with starlark-rust (and, first, netsim in Python; ADR 0004 replaced that part).
- [0002](../adr/0002-the-ecu-manifest-is-netsims.md): the ECU Manifest is netsim's format, and the only way to name an ECU under test.
- [0003](../adr/0003-the-gui-is-a-web-front-end-served-by-netsim.md): the GUI is a web front end that netsim serves on 127.0.0.1.
- [0004](../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md): netsim is a Rust workspace, whose core is the API.
- [0005](../adr/0005-netsim-judges-no-timing.md): netsim judges no timing, neither its own nor an ECU's.
- [0006](../adr/0006-outside-tools-join-buses-through-outside-connections.md): outside tools join a Simulation's buses through outside connections, SIL Kit first.
- [0007](../adr/0007-simulations-run-in-simulation-time.md): Simulations run in simulation time, one clock for the ECUs and the Rest of Bus (built for the command line and the library; the GUI and SIL Kit follow).

## Working on netsim

[Development](development.md): the repository's layout, the tests and what each covers, CI, the link with openEaC, and the project's conventions.

[The Rust rewrite](../PERF_REWRITE_PLAN.md): the measurements behind ADR 0004, the target, and the steps of the migration, done.
