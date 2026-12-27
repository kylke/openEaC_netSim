<!-- SPDX-License-Identifier: Apache-2.0 -->

# Writing an ECU Manifest

An ECU Manifest is how netsim knows an ECU Application. It is the only way to name an ECU under test, from the command line, the GUI or a Simulation file. Write one per build of each ECU Application (a container build and a Host Run are two builds), next to it. The format is defined in [spec/ecu-manifest.md](../../spec/ecu-manifest.md). This page shows how to write one.

A manifest answers four questions:

1. **Which ECU does the Application play?** An ECU name of the network (`"ecu": "Door"`). netsim leaves it out of the Rest of Bus.
2. **Which network does it implement?** The network file and value (`"network"`). It is only a default: a Simulation can play another network, such as the OEM's Network Description instead of the supplier's Network Extension.
3. **How is it started?** The command (`"command"`). Leave it out when something else starts the ECU (a debugger, a script): netsim then attaches to it.
4. **Which Bus Channel is on which bus?** One entry per CAN controller, in the controllers' order (`"channels"`).

## openEaC's Door, in the dev container

`openEaC/testbed/apps/door/door.ecu.json`:

```json
{
  "format": "netsim-ecu/1",
  "application": "door",
  "ecu": "Door",
  "network": {"file": "../../networks/door-supplier/door.star", "value": "DOOR"},
  "command": ["../../../tools/dev", "../../build/mps2-an386/apps/door/door-run"],
  "channels": [
    {"bus": "Body", "kind": "can", "controller": 0, "socket": "../../build/mps2-an386/apps/door/door.can0.sock"}
  ]
}
```

- Every path is relative to the manifest's folder. The command also runs from that folder.
- The emulator runs inside openEaC's dev container, so the command goes through `tools/dev`. The repository is mounted into the container, so the socket QEMU creates there appears at the same path on the host. netsim knows nothing of containers: the command says it all.

## The same Door, built on the host

[examples/door.host.ecu.json](../../examples/door.host.ecu.json) is openEaC's Host Run of the Door, seen from a netsim clone next to openEaC:

```json
{
  "format": "netsim-ecu/1",
  "application": "door",
  "ecu": "Door",
  "network": {"file": "../../openEaC/testbed/networks/door-supplier/door.star", "value": "DOOR"},
  "command": ["../../openEaC/testbed/build/host-mps2-an386/apps/door/door-run"],
  "channels": [
    {"bus": "Body", "kind": "can", "controller": 0, "socket": "../../openEaC/testbed/build/host-mps2-an386/apps/door/door.can0.sock"}
  ]
}
```

## Running it in simulation time

A Simulation runs in simulation time unless you ask for host time (`--host-time`). To run in simulation time, a manifest needs a `step`: how to start the ECU one Step at a time, and its two pipes. For the Door built on the host:

```json
"step": {
  "command": ["../../openEaC/testbed/build/host-mps2-an386/apps/door/door-run", "--step"],
  "in": "../../openEaC/testbed/build/host-mps2-an386/apps/door/door.step.in",
  "out": "../../openEaC/testbed/build/host-mps2-an386/apps/door/door.step.out"
}
```

The ECU must speak the [step protocol](../../spec/step-protocol.md), and each channel must give its `controller`.

## An ECU that netsim attaches to

Without `command`, netsim never starts the ECU: it connects to sockets already served. Use it for an ECU started under a debugger, or by another tool:

```json
{
  "format": "netsim-ecu/1",
  "application": "door-debug",
  "ecu": "Door",
  "channels": [{"bus": "Body", "kind": "can", "socket": "/tmp/door.can0.sock"}]
}
```

A manifest with a command can be attached to too: `--attach` on the command line, **attach** in the GUI, `"attach": true` in a Simulation file.

## An ECU on two buses

List one channel per controller, in the order of the controllers. The emulator serves the socket of controller 0 first, and serves the next one only once a client has connected:

```json
"channels": [
  {"bus": "Body", "kind": "can", "controller": 0, "socket": "build/gw.can0.sock"},
  {"bus": "Chassis", "kind": "can", "controller": 1, "socket": "build/gw.can1.sock"}
]
```

## What the command must do

- **Run as long as the ECU does.** netsim takes the command's exit as the ECU's end. A launcher that starts the emulator in the background and returns at once looks like an ECU that ended. If its command exits before serving its sockets, the ECU could not start.
- **Serve the sockets, then send a hello first** on each of them, as the [Bus Channel protocol](../../spec/bus-channel.md) says. A started ECU must send its hellos within 5 s once all its Bus Channels are connected.
- **Print its console to stdout or stderr.** netsim shows both as the ECU's console.
- **Stop on `SIGTERM`.** netsim sends `SIGTERM`, then `SIGKILL` 10 s later. A wrapper (such as a container run) should pass the signal on, so that what it started stops too.

Before starting the command, netsim removes any file left at a channel's socket path. It removes them again once the ECU has stopped.

## Checks

netsim reads a manifest strictly, so that a typing mistake is not silently ignored:

- an unknown field, an unknown `format`, or an unknown channel `kind` is refused;
- `application`, `ecu`, `bus` and `socket` must be non-empty strings, `command` a non-empty list of non-empty strings, and `controller` a non-negative integer;
- a bus may have only one channel.

When a Simulation is made, netsim also checks that the ECU and each bus are in the network it plays, and that no ECU and no ECU Application is under test twice. An error about one manifest (it does not load, or its ECU or a bus is not in the network) names that manifest's path; one about two manifests names what they share ("ECU `Door` is under test twice").

`controller` is only shown: netsim compares nothing with it.

## Who writes the manifests

A build may write its manifests. openEaC writes its own by hand, next to each ECU Application's Config Source, because neither its Config Generator nor its Module Generators write project files ([ADR 0002](../../adr/0002-the-ecu-manifest-is-netsims.md)). A customer with another toolchain, emulator or bridge to real hardware writes theirs the same way.
