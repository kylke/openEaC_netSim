<!-- SPDX-License-Identifier: Apache-2.0 -->

# The command line

```
netsim show        --network FILE [--value NAME] [--format text|json]
netsim rest-of-bus [--manifest FILE ...] [--attach] [--save FILE]
                   [--network FILE [--value NAME]] [--connect-timeout S] [--format text|jsonl] [--quiet]
                   [--silkit-bus BUS[=NAME] ... [--silkit-ecu ECU ...] [--silkit-registry URI] [--silkit-name NAME]]
                   [--silkit-library FILE]
                   [[--duration S] [--step-size MS] [--real-time] | --host-time]
netsim trace       (the same options as rest-of-bus)
netsim run         SIMULATION [--network FILE [--value NAME]] [--connect-timeout S] [--format text|jsonl] [--quiet]
                   [--silkit-library FILE] [[--duration S] [--step-size MS] [--real-time] | --host-time]
netsim gui         [SIMULATION] [--manifest FILE ...] [--network FILE [--value NAME]]
                   [--port N] [--no-browser] [--connect-timeout S] [--silkit-library FILE]
```

`netsim --help` and `netsim COMMAND --help` print the same, briefly.

## Options shared by several commands

| Option | Meaning |
|---|---|
| `--network FILE` | The network: a Starlark file, normally the OEM's Network Description, or a Network Extension of it. It `load()`s openEaC's `network.star` itself. For a Simulation, it replaces the network the ECU Manifests (or the Simulation file) name. |
| `--value NAME` | The network value the file defines (such as `BODY`). It can be left out when the file defines only one. Given without `--network`, it is a usage error. |
| `--manifest FILE` | The ECU Manifest of an ECU under test ([spec](../../spec/ecu-manifest.md)). Repeat it for several; they start in the order given. At least one is needed, unless a bus is shared (`--silkit-bus`). |
| `--attach` | Connect to every ECU under test already running (started by hand, or under a debugger) instead of starting it with its manifest's command. A manifest without a command is always attached to. |
| `--connect-timeout S` | How long to wait for each ECU under test to answer on its step pipes (in host time, for each Bus Channel's socket to accept a connection), in seconds (default 30). |
| `--format text\|jsonl` | How the Trace is printed (default `text`). See [Output](#output). |
| `--quiet` | Do not print the Trace (notes and consoles still go to stderr). |
| `--silkit-bus BUS[=NAME]` | Share this bus with outside tools through [SIL Kit](sil-kit.md), under `NAME` when it is called otherwise there. Repeat it for several. |
| `--silkit-ecu ECU` | An ECU that an outside tool plays: the Rest of Bus leaves it out. Repeat it for several. |
| `--silkit-registry URI`, `--silkit-name NAME` | SIL Kit's registry (default `silkit://localhost:8500`), and the name netsim joins it under (default `netsim`). |
| `--silkit-library FILE` | SIL Kit's `libSilKit.so` (default: the one in the system's library folders). It is loaded only when the Simulation shares a bus through SIL Kit. A Simulation file does not save it: it is a matter of the machine. |

`--silkit-ecu`, `--silkit-registry` and `--silkit-name` need a `--silkit-bus`. `--save` saves all of these but the library.

When no network is given, the Simulation plays the one the ECU Manifests name. They must all name the same file and value, and at least one must name one.

### Simulation time

A Simulation runs in simulation time: one clock for every ECU under test, the Rest of Bus and the Trace, which waits until each ECU has finished its Step. Two runs print the same Trace, and no Frame is lost on a slow computer. It runs as fast as the computer can.

`rest-of-bus`, `trace` and `run` take these too:

| Option | Meaning |
|---|---|
| `--duration S` | Stop after this much simulation time, in seconds. |
| `--step-size MS` | The size of a Step, in milliseconds (default 1, from 0.1 to 1800000). A Frame from one ECU reaches the others in the next Step. |
| `--real-time` | At most as fast as real time. |
| `--host-time` | Run in host time instead: every ECU under test on a clock of its own, through its Bus Channels. The three options above do not go with it. |

Each ECU Manifest needs a [`step`](../../spec/ecu-manifest.md#simulation-time) ([how to add one](ecu-manifests.md#running-it-in-simulation-time)); netsim names one that has none, and runs nothing. With a bus shared through SIL Kit, the outside tools and netsim [share one clock](sil-kit.md#in-simulation-time). A Simulation file does not save these options.

```
netsim rest-of-bus --manifest door.ecu.json --duration 10 --format jsonl > a.jsonl
```

At the end, a note says how fast it was: `netsim: ran 10.000 s of simulation time in 2.2 s (4.5 times real time)`. [Simulation time](../design/simulation-time.md) says exactly what happens.

## `netsim show`

Prints a network. `--network` is required.

- `--format text` (default): the network's name, Network Language and Contributors; its buses with their bit rate; its ECUs, each with the Contributor that added it and the one that claimed it; then its Frames, bus by bus in the network's order and by id within a bus. Each Frame line gives its bus, id, name, length, sender and transmission mode (with the period). Below it are its PDU's name (only when it differs from the Frame's), then one aligned line per Signal: name, start bit, length, byte order, signedness, initial value, Conversion, and Receivers (with their timeouts).
- `--format json`: `{"name": <value name>, "network": <the whole value>}`, indented by 2, with every field of every object (`origin`, `unset`, `filled` included).

The exact layout is in [Networks and Signals](../design/networks.md#netsim-show).

## `netsim rest-of-bus`

Runs a Simulation: it starts (or attaches to) each ECU under test, plays every other ECU of the network around them, and prints the Trace. It stops on Ctrl-C or `SIGTERM`, or once no ECU under test runs any more (each one closed a Bus Channel, exited or failed). Without an ECU under test (only with `--silkit-bus`, and `--network`), it runs until stopped.

- Periodic and mixed Frames of the Rest of Bus go out every period. On-change Frames go out once at start. All carry their Signals' initial values: nothing changes a Signal from the command line.
- A Frame an ECU under test sends also goes to the other ECUs under test on its bus.
- An ECU under test that cannot start is played by the Rest of Bus instead, on the buses where another ECU under test runs. The others run on.
- An ECU under test that ends while others run falls silent, as on a real bus where it died: the Rest of Bus does not take it over.
- A bus where no ECU under test runs, and that is not shared through SIL Kit, is not played: a note says so.
- An ECU under test that is paused in a debugger stops the whole Simulation, until it goes on. In host time, it delays only itself: once 1000 Frames wait for it, later ones to it are dropped, with a note, until it reads again; then a note says how many were dropped, and for how long (`netsim: door: Bus Channel Body: reading again: 1234 Frames dropped over 3.2 s`). The Trace still lists them: it shows what was sent on the bus.
- netsim judges no timing. In host time, on a host too slow for all its ECUs, the Rest of Bus skips the periodic sends it missed rather than sending them in a burst, without a note: judge an ECU's periods in its ECU time, and its real timing on hardware.

`--save FILE` also writes the Simulation as a [Simulation file](../../spec/simulation-file.md), once its manifests and network have been checked, before it starts. `netsim run` runs it again.

[The Simulation](../design/simulation.md) describes all of this exactly.

## `netsim trace`

The same as `rest-of-bus`, without the Rest of Bus: it runs the ECUs under test and prints what they send (and what they send each other). `--save` saves a Simulation file with `"rest_of_bus": false`.

## `netsim run`

Runs a saved Simulation file: its ECUs under test (each started or attached to, as the file says), its network, and its Rest of Bus setting. `--network` replaces its network.

## `netsim gui`

Serves the GUI on `127.0.0.1` and opens it in the browser ([The GUI](gui.md)).

| Option | Meaning |
|---|---|
| `SIMULATION` | A Simulation file to open. |
| `--manifest FILE` | An ECU Manifest to add (after the Simulation file's ECUs); repeat for several. |
| `--network FILE`, `--value NAME` | The network, replacing the one the file or manifests name. |
| `--port N` | The port on 127.0.0.1 (default 7420; 0 picks a free one). |
| `--no-browser` | Only print the URL. |
| `--connect-timeout S` | As above, for the Simulations it starts. |

It prints `netsim: GUI at http://127.0.0.1:<port>/#token=<token>` to stderr, and serves until Ctrl-C or `SIGTERM`, which also stop a running Simulation. A port already in use is a usage error.

## Output

| Stream | What |
|---|---|
| stdout | The Trace, one line per Frame (`rest-of-bus`, `trace`, `run`); the network (`show`). |
| stderr | Notes, as `netsim: <text>`; each line of an ECU under test's console, as `<application>\| <line>`. |

The text form of a Trace line:

```
sim      51000 us  tx Body 0x200 BcmCommand  LockRequest=0 VehicleSpeed=0 km/h
sim     110067 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC
sim    1000001 us  rx Body 0x555  ab  [unknown]
```

Every line starts with `sim` and its simulation time. `rx` lines are Frames an ECU under test sent, `tx` lines those of the Rest of Bus, `ext` lines those from an [outside connection](../design/simulation.md#outside-connections). In host time, `rx` lines carry the ECU time of the Frame (`ecu`), the others the host time since the Simulation started (`host`). Physical values are shown with their unit or their value name. A problem (an unknown id, a wrong length, a Frame the network gives to another sender) is shown in brackets. `--format jsonl` prints one JSON object per Frame instead. [The Trace](../design/trace.md) defines both forms field by field.

In host time, printing never slows the bus. When whatever reads stdout falls behind by more than about 65,000 events (some 2 s of four full 1 Mbit/s buses), the later ones are not printed until it catches up, and a note says how many were lost: `netsim: the output could not keep up: 1234 events were not printed`. In simulation time every event is printed: the Simulation waits for whatever reads stdout.

The first notes say which network is played (`netsim: network DOOR: oem, door-supplier`) and, for each ECU under test, how it started and which protocol version it (in host time, each of its Bus Channels) speaks.

## Exit status

| Status | When |
|---|---|
| 0 | Stopped (Ctrl-C, `SIGTERM`), or every ECU under test ended by closing a Bus Channel or exiting. |
| 1 | An ECU under test could not be started, or could not be reached (the others may have run); or an outside connection could not be opened (nothing ran), or in simulation time its clock could not go on. |
| 2 | A usage error, or an ECU Manifest, Simulation file or network that is wrong or does not load (with the file and line). |
| 3 | An ECU under test spoke a Bus Channel protocol version netsim does not know, or broke the protocol. |

When several apply, 3 wins over 1.
