<!-- SPDX-License-Identifier: Apache-2.0 -->

# Simulation file, format `netsim-simulation/1`

A Simulation file saves what a Simulation is made of: its network, its ECUs under test by their ECU Manifests (`spec/ecu-manifest.md`), and the buses it shares through outside connections. The GUI and `netsim rest-of-bus --save` write it, and `netsim run` runs it. It is JSON, UTF-8, conventionally named `<name>.sim.json`.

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
| `ecus` | non-empty list of objects | yes, without `connections` | The ECUs under test, in the order they are started. With `connections`, it may be empty or left out (`network` is then required, since no ECU Manifest names one). Each: `manifest` (a non-empty string: the path of its ECU Manifest), and `attach` (a boolean, default `false`): connect to the ECU already running instead of starting it with its manifest's command. |
| `connections` | list of objects | no | The outside connections ([below](#outside-connections)): at most one, since the Simulation follows its clock. Default: none. |
| `rest_of_bus` | boolean | no | Whether netsim plays the other ECUs of the network (default `true`); `false` only traces. |

Paths are relative to the Simulation file's folder, or absolute. Any other field, at any level, is an error (a connection's own settings are checked by its kind, when the Simulation is made). The file must be a JSON object, and the `format` is checked first.

Reading the file checks only the file. The rest is checked when the Simulation is made from it (`docs/design/simulation.md`): that its manifests and its network load, that the ECUs and buses they name are in that network, that no ECU and no ECU Application is under test twice, and that its outside connections fit that network.

A netsim older than `connections` refuses a file that has them, as any field it does not know, so the format is still `netsim-simulation/1`.

## Outside connections

Each object of `connections` shares some buses of the network with programs or hardware outside the Simulation (`adr/0006`):

```json
"connections": [
  {"kind": "silkit", "buses": [{"bus": "Body", "name": "CAN1"}], "ecus": ["Bcm"]}
]
```

| Field | Type | Required | Meaning |
|---|---|---|---|
| `kind` | non-empty string | yes | What connects it. A kind this netsim does not have is an error when the Simulation is made. |
| `buses` | non-empty list of objects | yes | The buses it shares; the others stay inside the Simulation. Each: `bus` (a bus of the network), and `name` (a non-empty string, optional): its name outside, when it differs. |
| `ecus` | list of strings | no | The ECUs of the network played outside. The Rest of Bus leaves them out, even when nothing outside plays them. |
| any other | | | A setting of its kind, which its kind checks. |

The settings of kind `silkit` (SIL Kit, `docs/design/sil-kit.md`):

| Field | Type | Required | Meaning |
|---|---|---|---|
| `registry` | non-empty string | no | The URI of SIL Kit's registry (default `silkit://localhost:8500`). |
| `name` | non-empty string | no | The name netsim joins under (default `netsim`), which no other program on that registry may have. |

A connection shares a bus once at most, and gives each of its buses a different name outside. An ECU is played outside once at most, and not while it is under test.

## Writing

A writer (the GUI, `netsim rest-of-bus --save`) writes:

- the fields in the order `format`, `network` (only when the Simulation has its own network; `value` only when there is one), `ecus` (each with `manifest` and `attach`, always), `connections` (only when there are some; each with `kind`, `buses`, `ecus` when not empty, then its kind's settings in alphabetical order), `rest_of_bus` (always);
- each path relative to the file's folder, except a path that shares only the root of the file system with that folder, which stays absolute;
- JSON indented by 2 spaces, with a final newline. netsim writes a character beyond ASCII as `\uXXXX`.
