# Network Simulator (`netsim`)

netsim plays the CAN buses of emulated ECUs. It runs ECU Applications from [openEaC](https://github.com/kylke/openEaC) (or of any emulator that speaks its [step protocol](spec/step-protocol.md)) as **ECUs under test**, plays the **Rest of Bus** of a vehicle network around them, and shows the **Trace** of every Frame on the bus, decoded into its Signals. All share one clock, **simulation time**: every run gives the same Trace, however busy the computer is. It runs from the command line or as a GUI in the browser, on Linux and WSL 2.

```
(cd gui && npm ci --ignore-scripts && npm run build)   # the GUI's front end, embedded in netsim
cargo install --locked --path rust/netsim              # netsim on your PATH
netsim show --network ../openEaC/testbed/networks/oem/body.star
netsim rest-of-bus --manifest examples/door.host.ecu.json --duration 10
netsim gui --manifest examples/door.host.ecu.json
```

Or take a release binary (Linux x86_64 or aarch64), which holds the front end already.

## Documentation

- **[Getting started](docs/user/getting-started.md)**: install netsim and run a first Simulation.
- Using it: [the command line](docs/user/cli.md), [the GUI](docs/user/gui.md), [sharing buses through SIL Kit](docs/user/sil-kit.md), [writing an ECU Manifest](docs/user/ecu-manifests.md).
- How it works: [the design pages](docs/README.md#how-netsim-works), from the architecture to the library API openEaC uses.
- Formats: the [step protocol](spec/step-protocol.md) (openEaC's), [ECU Manifests](spec/ecu-manifest.md), [Simulation files](spec/simulation-file.md).
- Why it is built as it is: [the ADRs](adr/). Its words: [GLOSSARY.md](GLOSSARY.md).
- Working on it: [development](docs/development.md).

[docs/README.md](docs/README.md) is the full index.

## License

Apache-2.0 ([LICENSE](LICENSE)).
