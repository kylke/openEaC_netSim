<!-- SPDX-License-Identifier: Apache-2.0 -->

# Network Simulator (`netsim`)

netsim plays the CAN buses of emulated ECUs, from the command line or as a GUI in the browser:

- it runs ECU Applications in their emulators, as **ECUs under test**;
- it plays the **Rest of Bus**: every other ECU of the vehicle network sends its Frames;
- it shows the **Trace**: every Frame on the buses, decoded into its Signals;
- it shares its buses with other tools through [SIL Kit](https://github.com/vectorgrp/sil-kit).

All share one clock, **simulation time**: every run gives the same Trace, however busy the computer is.

The ECU Applications come from [openEaC](https://github.com/kylke/openEaC), or from any emulator that speaks its [step protocol](spec/step-protocol.md).

## Build and run

You need Linux (or WSL 2) and a release binary, which holds the GUI already. Or build netsim from a clone, with Rust 1.95+ and, for the GUI, Node 22.12+ or 24:

```bash
(cd gui && npm ci --ignore-scripts && npm run build)   # only for the GUI
cargo install --locked --path rust/netsim
```

The examples use openEaC, cloned next to this repository (`../openEaC`), with its Door ECU built on the host (a [Host Run](https://github.com/kylke/openEaC#without-podman-host-run)):

```bash
netsim show --network ../openEaC/testbed/networks/oem/body.star          # print a network
netsim rest-of-bus --manifest examples/door.host.ecu.json --duration 10  # run the Door for 10 s, print the Trace
netsim gui --manifest examples/door.host.ecu.json                        # the same in the browser
```

An ECU Application is named by its **ECU Manifest**, a small JSON file. [Getting started](docs/user/getting-started.md) explains these steps and what they print.

## Debug an ECU with gdb

Start the ECU under gdb, and let netsim attach to it instead of starting it. In one terminal:

```bash
../openEaC/testbed/build/host-mps2-an386/apps/door/door-debug
```

In another:

```bash
netsim rest-of-bus --manifest examples/door.host.ecu.json --attach
```

Then set breakpoints and type `continue` in gdb. A breakpoint stops the whole Simulation, and no Frame is lost.

## Share buses through SIL Kit

With SIL Kit 5, outside tools (another company's virtual ECU, a simulation model with a CAN interface) join netsim's buses and its clock: `--silkit-bus Body=CAN1` shares a bus. [Sharing buses through SIL Kit](docs/user/sil-kit.md) goes through a run.

To connect an openEaC ECU to SIL Kit without netsim, use openEaC's [SIL Kit Adapter](https://github.com/kylke/openEaC/blob/main/silkit-adapter/README.md).

## Test

```bash
(cd gui && npm test)
(cd rust && cargo test)
```

Tests that miss something they need (openEaC, its built Door, SIL Kit) do not fail: [Development](docs/development.md) says what each one needs.

## Documentation

- Using it: [the command line](docs/user/cli.md), [the GUI](docs/user/gui.md), [writing an ECU Manifest](docs/user/ecu-manifests.md).
- How it works: [the design pages](docs/README.md#how-netsim-works), the formats in [spec/](spec/), the decisions in [adr/](adr/), the words in [GLOSSARY.md](GLOSSARY.md).

[docs/README.md](docs/README.md) is the full index.

## License

Apache-2.0 ([LICENSE](LICENSE)).
