<!-- SPDX-License-Identifier: Apache-2.0 -->

# Network Simulator (`netsim`)

netsim plays the CAN buses of emulated ECUs. It does three things:

- it runs ECU Applications in their emulators, as **ECUs under test**;
- it plays the **Rest of Bus**: every other ECU of the vehicle network sends its Frames;
- it shows the **Trace**: every Frame on the buses, decoded into its Signals.

All share one clock, **simulation time**: every run gives the same Trace, however busy the computer is. netsim runs from the command line or as a GUI in the browser.

The ECU Applications come from [openEaC](https://github.com/kylke/openEaC), or from any emulator that speaks its [step protocol](spec/step-protocol.md).

## What it needs

- Linux, or WSL 2 on Windows.
- netsim itself: a release binary (Linux x86_64 or aarch64), or Rust 1.95 or later to build it. The GUI's front end also needs Node 22 (22.12 or later) or 24, only to build it.
- For the examples below: openEaC cloned next to this repository (`../openEaC`), with its Door ECU built on the host (a Host Run). `netsim show` needs only the clone.

## Build and run

A release binary holds the GUI already. From a clone:

```
(cd gui && npm ci --ignore-scripts && npm run build)   # the GUI's front end, embedded in netsim
cargo install --locked --path rust/netsim              # netsim on your PATH
```

Without the first line, netsim does everything but the GUI. Then:

```
netsim show --network ../openEaC/testbed/networks/oem/body.star          # print a network
netsim rest-of-bus --manifest examples/door.host.ecu.json --duration 10  # run the Door for 10 s, print the Trace
netsim gui --manifest examples/door.host.ecu.json                        # the same in the browser
```

An ECU Application is named by its **ECU Manifest**, a small JSON file. [Getting started](docs/user/getting-started.md) goes through these steps and explains what they print.

## Test

```
(cd gui && npm test)
(cd rust && cargo test)
```

A test that needs something that is missing (openEaC, its built Door, SIL Kit) passes with a note or does nothing. [Development](docs/development.md) says what each test needs, and how to work on netsim.

## Documentation

- Using it: [the command line](docs/user/cli.md), [the GUI](docs/user/gui.md), [sharing buses through SIL Kit](docs/user/sil-kit.md), [writing an ECU Manifest](docs/user/ecu-manifests.md).
- How it works: [the design pages](docs/README.md#how-netsim-works), from the architecture to the library API openEaC uses.
- Formats: [ECU Manifests](spec/ecu-manifest.md), [Simulation files](spec/simulation-file.md), and openEaC's [step protocol](spec/step-protocol.md).
- Why it is built as it is: [the ADRs](adr/). Its words: [GLOSSARY.md](GLOSSARY.md).

[docs/README.md](docs/README.md) is the full index.

## License

Apache-2.0 ([LICENSE](LICENSE)).
