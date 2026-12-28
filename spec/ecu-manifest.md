<!-- SPDX-License-Identifier: Apache-2.0 -->

# ECU Manifest, format `netsim-ecu/2`

An ECU Manifest tells the Network Simulator how to run one ECU Application and attach to it: the ECU it plays, the network it implements, the command that starts it, the two pipes it is run through, and which of its CAN controllers is on which bus. It is written by hand next to the ECU Application, one per build of it (openEaC keeps its own beside each Config Source: `testbed/apps/<app>/<app>.ecu.json`, `<app>.host.ecu.json` for a Host Run), or a build writes it. This repository owns the format (adr/0002).

The file is JSON, UTF-8, conventionally named `<application>.ecu.json`.

## Example

openEaC's Door, for its container build (next to its Config Source, in `testbed/apps/door/`):

```json
{
  "format": "netsim-ecu/2",
  "application": "door",
  "ecu": "Door",
  "network": {"file": "../../networks/door-supplier/door.star", "value": "DOOR"},
  "command": ["../../../tools/dev", "../../build/mps2-an386/apps/door/door-run"],
  "channels": [
    {"bus": "Body", "kind": "can", "controller": 0}
  ],
  "step": {
    "in": "../../build/mps2-an386/apps/door/door.step.in",
    "out": "../../build/mps2-an386/apps/door/door.step.out"
  }
}
```

## Fields

| Field | Type | Required | Meaning |
|---|---|---|---|
| `format` | string | yes | `"netsim-ecu/2"`. A reader refuses a format it does not know. |
| `application` | non-empty string | yes | The ECU Application's name: it labels its console and its notes. |
| `ecu` | non-empty string | yes | The ECU of the network the Application plays: the ECU under test, left out of the Rest of Bus. |
| `network` | object | no | The network the Application implements: `file` (a non-empty string: the path of a `.star` file), and `value` (a non-empty string, optional), the network value it defines, needed when it defines more than one. It is the default network of a Simulation; a network given to the Simulation replaces it. |
| `command` | non-empty list of non-empty strings | no | The command that starts the ECU Application, to be run one Step at a time. Without it, the ECU can only be attached to: something else starts it. |
| `channels` | non-empty list of objects | yes | Which of the ECU's CAN controllers is on which bus. |
| `step` | object | yes | The two pipes through which the ECU is run one Step at a time (the [step protocol](step-protocol.md)): `in`, the path of the one the ECU reads, and `out`, of the one it writes. Both are non-empty strings, and required. |

Each channel:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `bus` | non-empty string | yes | The bus of the network. At most one channel per bus. |
| `kind` | string | yes | `"can"`. A reader refuses a kind it does not know; other kinds may come in later formats. |
| `controller` | integer, 0 to 31 | yes | The id of the ECU's CAN controller on that bus, as the step protocol numbers them. No two channels may have the same. |

Any other field, at any level, is an error, so that a typing mistake is not silently ignored. The file must be a JSON object. The `format` is checked before anything else.

A reader checks the file on its own. Whether its ECU and buses are in the network a Simulation plays is checked when the Simulation is made.

## Paths and the command

- Every path (`network.file`, `step.in`, `step.out`, the program of `command`) is relative to the manifest's folder, or absolute.
- `command` runs with the manifest's folder as its current directory. Its first element is the program: a path when it contains a `/`, found on `PATH` otherwise. Later elements are passed unchanged.
- Whatever is needed to start the ECU (an emulator, a container, a script) belongs in `command`: the reader knows nothing of it. openEaC's container build goes through its `tools/dev`, for example.
- The command creates the pipes if they are missing.
- The command runs as long as the ECU does: it is the emulator (or what waits for it), not a launcher that returns at once. When it exits, the ECU has stopped; when it exits before the ECU has said its hello, the ECU could not start.
- The command's standard output and standard error are the ECU's console. Stopping the ECU sends it `SIGTERM`, a few more times while it goes on, then `SIGKILL` after 10 s. It gets no other open file of netsim.

## Starting and attaching

Started from its `command`, the ECU says a hello by itself (`spec/step-protocol.md`). Attached to (no `command`, or the reader is told to attach), it already runs, and stands still at the end of a Step: the reader asks it for a hello.

## From `netsim-ecu/1`

In the format before, an ECU's Frames could also go through a socket per controller, and `step` was optional, with a command of its own. To move a manifest that has a `step`:

1. `format` is `"netsim-ecu/2"`;
2. the `command` of `step` replaces the manifest's `command`, without `--step` for an openEaC ECU Application: its `<app>-run` has no option any more;
3. each channel loses its `socket`, and must have its `controller`.

One without a `step` describes an ECU that could not be run one Step at a time: its emulator must speak the step protocol first.
