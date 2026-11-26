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

| Field | Required | Meaning |
|---|---|---|
| `format` | yes | `"netsim-simulation/1"`. A reader refuses a format it does not know. |
| `network` | no | The network the Simulation plays: `file` (a `.star` file) and `value` (the network value it defines, needed when it defines more than one). Without it, the network the ECU Manifests name, when they all name the same one. |
| `ecus` | yes | The ECUs under test, in the order they are started: `manifest`, the path of its ECU Manifest, and `attach` (default `false`): connect to the ECU already running instead of starting it with its manifest's command. |
| `rest_of_bus` | no | Whether netsim plays the other ECUs of the network (default `true`); `false` only traces. |

Paths are relative to the Simulation file's folder, or absolute. Any other field is an error. Each ECU and each ECU Application may be under test once.
