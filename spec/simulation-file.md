<!-- SPDX-License-Identifier: Apache-2.0 -->

# Simulation file, format `netsim-simulation/1`

A Simulation file saves what a Simulation is made of: its network, and its ECUs under test by their ECU Manifests (`spec/ecu-manifest.md`). The GUI and `netsim rest-of-bus --save` write it, and `netsim run` runs it. It is JSON, UTF-8, conventionally named `<name>.sim.json`.

```json
{
  "format": "netsim-simulation/1",
  "network": {"file": "../openEaC/testbed/networks/oem/body.star", "value": "BODY"},
  "ecus": [
    {"manifest": "examples/door.host.ecu.json", "attach": false}
  ],
  "rest_of_bus": true
}
```

| Field | Type | Required | Meaning |
|---|---|---|---|
| `format` | string | yes | `"netsim-simulation/1"`. A reader refuses a format it does not know. |
| `network` | object | no | The network the Simulation plays: `file` (a non-empty string: the path of a `.star` file) and `value` (a non-empty string, optional: the network value it defines, needed when it defines more than one). Without it, the network the ECU Manifests name: those that name one must all name the same file and value, and at least one must. |
| `ecus` | non-empty list of objects | yes | The ECUs under test, in the order they are started. Each: `manifest` (a non-empty string: the path of its ECU Manifest), and `attach` (a boolean, default `false`): connect to the ECU already running instead of starting it with its manifest's command. |
| `rest_of_bus` | boolean | no | Whether netsim plays the other ECUs of the network (default `true`); `false` only traces. |

Paths are relative to the Simulation file's folder, or absolute. Any other field, at any level, is an error. The file must be a JSON object, and the `format` is checked first.

Reading the file checks only the file. Whether its manifests load, its network loads, its ECUs and buses are in that network, and no ECU and no ECU Application is under test twice is checked when the Simulation is made from it (`spec/ecu-manifest.md`, `docs/design/simulation.md`).

## Writing

A writer (the GUI, `netsim rest-of-bus --save`) writes:

- the fields in the order `format`, `network` (only when the Simulation has its own network; `value` only when there is one), `ecus` (each with `manifest` and `attach`, always), `rest_of_bus` (always);
- each path relative to the file's folder, except a path that shares only the root of the file system with that folder, which stays absolute;
- JSON indented by 2 spaces, in UTF-8, with a final newline.
