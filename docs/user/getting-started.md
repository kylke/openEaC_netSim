<!-- SPDX-License-Identifier: Apache-2.0 -->

# Getting started

netsim plays the bus around emulated ECUs. An ECU Application (openEaC's Door, for example) runs in an emulator, and each of its CAN controllers leaves the emulator through a **Bus Channel**: a Unix socket. netsim connects to those sockets and does three things:

- it runs the **ECUs under test**: it starts each ECU Application, or attaches to one already running;
- it plays the **Rest of Bus**: every other ECU of the network sends its Frames, as the network says;
- it shows the **Trace**: every Frame on the bus, decoded into its Signals.

```
  emulator (ECU under test)                 netsim
 ┌─────────────────────────┐   Bus Channel  ┌──────────────────────────────┐
 │ Door ECU Application    │◄──────────────►│ router of bus "Body"         │
 │   CAN controller 0      │  door.can0.sock│   ├─ Rest of Bus (the Bcm)   │
 └─────────────────────────┘                │   └─ Trace ─► terminal / GUI │
                                            └──────────────────────────────┘
```

What netsim needs to know about an ECU under test is in its **ECU Manifest**, a small JSON file next to the ECU Application ([Writing an ECU Manifest](ecu-manifests.md)). The network (buses, ECUs, Frames, Signals) is a Starlark file, normally the OEM's Network Description ([Networks and Signals](../design/networks.md)).

## Requirements

- Linux, or WSL 2 on Windows. Bus Channels are Unix sockets, so on WSL keep them on the Linux file system, not under `/mnt/c`.
- Python 3.11 or later, and [uv](https://docs.astral.sh/uv/).
- For the GUI from a clone: Node 22 or later, only to build its front end once. An installed wheel already holds it.
- ECU Applications to run. The examples use openEaC's Door, cloned next to netsim (`../openEaC`) and built.

## Install

```
uv sync                 # a .venv with netsim and pytest
uv run netsim --help
```

or `uv tool install .` to put `netsim` on your `PATH`. netsim's only dependency is `starlark-pyo3`.

## Look at a network

```
uv run netsim show --network ../openEaC/testbed/networks/oem/body.star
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
uv run netsim rest-of-bus --manifest examples/door.host.ecu.json
```

netsim starts the Door with the manifest's command, connects to its Bus Channel, plays the Bcm (the other ECU of the network) and prints the Trace until you press Ctrl-C:

```
netsim: network DOOR: oem, door-supplier
netsim: door: starting …/door-run
netsim: door: Bus Channel Body: controller 0, protocol version 2
host          0 us  tx Body 0x200 BcmCommand  LockRequest=0 VehicleSpeed=0 km/h
ecu       10014 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC
door| LockRequest 0
```

- `rx` lines are Frames an ECU under test sent, at its **ECU time**: judge its periods in that time.
- `tx` lines are Frames of the Rest of Bus, at the host time since the Simulation started.
- Lines starting with `netsim:` are notes, and `door| …` lines are the Door's console. Both go to stderr, the Trace to stdout.

openEaC keeps its own manifests next to the Door's Config Source: `testbed/apps/door/door.ecu.json` runs the Door in openEaC's dev container (through its `tools/dev`), and `door.host.ecu.json` runs the Host Run.

To save this Simulation and run it again later:

```
uv run netsim rest-of-bus --manifest examples/door.host.ecu.json --save door.sim.json
uv run netsim run door.sim.json
```

The [command line reference](cli.md) has every option.

## Open the GUI

The GUI's front end is built from `gui/`, once per clone:

```
cd gui && npm ci --ignore-scripts && npm run build && cd ..
uv run netsim gui --manifest examples/door.host.ecu.json
```

netsim prints a URL such as `http://127.0.0.1:7420/#token=…` and opens it in your browser (on WSL, open it in the Windows browser). Press **Start**: the Trace fills the middle of the page, the Door's console and netsim's notes are below. [The GUI](gui.md) explains each part.
