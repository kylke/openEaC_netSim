<!-- SPDX-License-Identifier: Apache-2.0 -->

# ECU Manifest, format `netsim-ecu/1`

An ECU Manifest tells the Network Simulator how to run one ECU Application and attach to it: the ECU it plays, the network it implements, the command that starts it, and which Bus Channel is on which bus. It is written by hand next to the ECU Application, one per build of it (openEaC keeps its own beside each Config Source: `testbed/apps/<app>/<app>.ecu.json`, `<app>.host.ecu.json` for a Host Run), or a build writes it. This repository owns the format (adr/0002).

The file is JSON, UTF-8, conventionally named `<application>.ecu.json`.

## Example

openEaC's Door, for its container build (`testbed/apps/door/door.ecu.json`):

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

## Fields

| Field | Type | Required | Meaning |
|---|---|---|---|
| `format` | string | yes | `"netsim-ecu/1"`. A reader refuses a format it does not know. |
| `application` | non-empty string | yes | The ECU Application's name: it labels its console and its notes. |
| `ecu` | non-empty string | yes | The ECU of the network the Application plays: the ECU under test, left out of the Rest of Bus. |
| `network` | object | no | The network the Application implements: `file` (a non-empty string: the path of a `.star` file), and `value` (a non-empty string, optional), the network value it defines, needed when it defines more than one. It is the default network of a Simulation; a network given to the Simulation replaces it. |
| `command` | non-empty list of non-empty strings | no | The command that starts the ECU Application. Without it, the ECU can only be attached to: something else starts it. |
| `step` | object | no | How to run the ECU in simulation time ([Simulation time](#simulation-time)). Without it, the ECU runs in host time only. |
| `channels` | non-empty list of objects | yes | The ECU's Bus Channels, in the order of its controllers (the emulator serves them in that order). |

Each channel:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `bus` | non-empty string | yes | The bus of the network it carries. At most one channel per bus. |
| `kind` | string | yes | `"can"`: a Bus Channel (`spec/bus-channel.md`) on a Unix socket. A reader refuses a kind it does not know; other kinds may come in later formats. |
| `socket` | non-empty string | yes | The path of the Unix socket the ECU side serves. |
| `controller` | non-negative integer | no | The controller's id, as the ECU's hello reports it: shown, never relied on in host time. With a `step`, each channel needs it, from 0 to 31, and no two may have the same: it says which bus a Frame is on. |

Any other field, at any level, is an error, so that a typing mistake is not silently ignored. The file must be a JSON object. The `format` is checked before anything else.

A reader checks the file on its own. Whether its ECU and buses are in the network a Simulation plays is checked when the Simulation is made.

## Paths and the command

- Every path (`network.file`, `socket`, `step.in`, `step.out`, the program of `command` and of `step.command`) is relative to the manifest's folder, or absolute.
- `command` runs with the manifest's folder as its current directory. Its first element is the program: a path when it contains a `/`, found on `PATH` otherwise. Later elements are passed unchanged.
- Whatever is needed to start the ECU (an emulator, a container, a script) belongs in `command`: the reader knows nothing of it. For example, openEaC's container build: `["../../../tools/dev", "../../build/mps2-an386/apps/door/door-run"]`.
- The command runs as long as the ECU does: it is the emulator (or what waits for it), not a launcher that returns at once. When it exits, the ECU has stopped; when it exits before serving its sockets, the ECU could not start.
- The command's standard output and standard error are the ECU's console. Stopping the ECU sends it `SIGTERM`, then `SIGKILL` after 10 s.
- Before starting the command, the reader removes any file left at a channel's `socket`; it removes them again once the ECU has stopped.

## Simulation time

`step` tells how to run the ECU one Step at a time, through the step protocol ([spec/step-protocol.md](step-protocol.md)):

```json
"step": {
  "command": ["../../../tools/dev", "../../build/mps2-an386/apps/door/door-run", "--step"],
  "in": "../../build/mps2-an386/apps/door/door.step.in",
  "out": "../../build/mps2-an386/apps/door/door.step.out"
}
```

| Field | Type | Required | Meaning |
|---|---|---|---|
| `in` | non-empty string | yes | The path of the pipe the ECU reads. |
| `out` | non-empty string | yes | The path of the pipe the ECU writes. |
| `command` | non-empty list of non-empty strings | no | The command that starts the ECU this way, with the same rules as the manifest's `command`. Without it, the ECU can only be attached to. |

The command creates the pipes if they are missing. In simulation time the ECU's Frames go through them, and no `socket` is used. An older netsim refuses a manifest that has a `step`, as any field it does not know.

## Starting and attaching

Started from its `command`, the ECU must send a hello first on each channel (`spec/bus-channel.md`, section 2). Attached to (no `command`, or the reader is told to attach), it may already be running: the channel starts as the Bus Channel spec says for a client that joins.
