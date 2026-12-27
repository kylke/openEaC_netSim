<!-- SPDX-License-Identifier: Apache-2.0 -->

# Getting started

netsim plays the bus around emulated ECUs. An ECU Application (openEaC's Door, for example) runs in an emulator. netsim lets it run one **Step** at a time, hands it the Frames for its CAN controllers and takes those it sent. It does three things:

- it runs the **ECUs under test**: it starts each ECU Application, or attaches to one already running;
- it plays the **Rest of Bus**: every other ECU of the network sends its Frames, as the network says;
- it shows the **Trace**: every Frame on the bus, decoded into its Signals.

```
  emulator (ECU under test)                 netsim
 ┌─────────────────────────┐  step protocol ┌──────────────────────────────┐
 │ Door ECU Application    │◄──────────────►│ router of bus "Body"         │
 │   CAN controller 0      │    (two pipes) │   ├─ Rest of Bus (the Bcm)   │
 └─────────────────────────┘                │   └─ Trace ─► terminal / GUI │
                                            └──────────────────────────────┘
```

What netsim needs to know about an ECU under test is in its **ECU Manifest**, a small JSON file next to the ECU Application ([Writing an ECU Manifest](ecu-manifests.md)). The network (buses, ECUs, Frames, Signals) is a Starlark file, normally the OEM's Network Description ([Networks and Signals](../design/networks.md)).

## Requirements

- Linux, or WSL 2 on Windows. The ECUs' pipes and sockets need a Linux file system: on WSL, not under `/mnt/c`.
- netsim itself: a release binary (Linux x86_64 or aarch64), or Rust 1.95 or later (`cargo`) to build it from a clone.
- For the GUI built from a clone: Node 22 or later, only to build its front end once, before building netsim. A release binary already holds it.
- ECU Applications to run. The examples use openEaC's Door, cloned next to netsim (`../openEaC`) and built.

## Install

From a release: unpack `netsim-<version>-<target>.tar.gz` and put its `netsim` on your `PATH`.

From a clone:

```
(cd gui && npm ci --ignore-scripts && npm run build)   # the GUI's front end, embedded in netsim
cargo install --locked --path rust/netsim              # netsim in ~/.cargo/bin
netsim --help
```

Built without the front end, netsim does everything, but `netsim gui` shows a page that says how to build it.

## Look at a network

```
netsim show --network ../openEaC/testbed/networks/oem/body.star
```

prints its Contributors, buses, ECUs, and Frames with their Signals:

```
network BODY  language 1  contributors: oem
buses
  Body  500000 bit/s
ECUs
  Door  oem
  Bcm   oem
frames
  Body 0x120 DoorStatus  8 bytes  sender Door  periodic 100 ms
    DoorOpen    bit 0   1 bit    little  unsigned  init 0    values 0=closed 1=open  -> Bcm
    …
```

## Run a first Simulation

[examples/door.host.ecu.json](../../examples/door.host.ecu.json) is the ECU Manifest of openEaC's Door, built on the host (a Host Run, `testbed/build/host-mps2-an386/`), seen from this clone. With the Door built:

```
netsim rest-of-bus --manifest examples/door.host.ecu.json --duration 10
```

netsim starts the Door with the manifest's command, plays the Bcm (the other ECU of the network) and prints the Trace of 10 seconds. Without `--duration`, it runs until you press Ctrl-C:

```
netsim: network DOOR: oem, door-supplier
netsim: door: starting …/door-run --step
netsim: door: step protocol version 1, CAN controllers 0
sim       1000 us  tx Body 0x200 BcmCommand  LockRequest=0 VehicleSpeed=0 km/h
door| LockRequest 0
sim      10067 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC
…
netsim: ran 10.000 s of simulation time in 2.2 s (4.5 times real time)
```

- Every line has its **simulation time**, the one clock of the Door and the Bcm. Run it again: the Trace is the same.
- `rx` lines are Frames an ECU under test sent, `tx` lines those of the Rest of Bus.
- It runs as fast as your computer can; add `--real-time` to watch it at the speed of the real Door.
- Lines starting with `netsim:` are notes, and `door| …` lines are the Door's console. Both go to stderr, the Trace to stdout.

openEaC keeps its own manifests next to the Door's Config Source: `testbed/apps/door/door.ecu.json` runs the Door in openEaC's dev container (through its `tools/dev`), and `door.host.ecu.json` runs the Host Run.

To save this Simulation and run it again later:

```
netsim rest-of-bus --manifest examples/door.host.ecu.json --duration 10 --save door.sim.json
netsim run door.sim.json --duration 10
```

The [command line reference](cli.md) has every option.

## Open the GUI

The GUI's front end is built from `gui/`, once per clone:

```
cd gui && npm ci --ignore-scripts && npm run build && cd ..
netsim gui --manifest examples/door.host.ecu.json
```

netsim prints a URL such as `http://127.0.0.1:7420/#token=…` and opens it in your browser (on WSL, open it in the Windows browser). Press **Start**: the Trace fills the middle of the page, the Door's console and netsim's notes are below. [The GUI](gui.md) explains each part.
