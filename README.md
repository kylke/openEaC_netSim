# Network Simulator (`netsim`)

The Bus Side of the CAN Bus Channels of emulated ECUs. netsim runs ECU Applications from [openEaC](https://github.com/kylke/openEaC) (or any emulator that speaks the Bus Channel protocol) as **ECUs under test**, plays the **Rest of Bus** of a vehicle network around them, and shows the **Trace** of every Frame on the bus, decoded into its Signals. It runs from the command line or as a GUI in the browser, on Linux and WSL 2.

```
uv sync
uv run netsim show --network ../openEaC/testbed/networks/oem/body.star
uv run netsim rest-of-bus --manifest examples/door.host.ecu.json
uv run netsim gui --manifest examples/door.host.ecu.json
```

## Documentation

- **[Getting started](docs/user/getting-started.md)**: install netsim and run a first Simulation.
- Using it: [the command line](docs/user/cli.md), [the GUI](docs/user/gui.md), [writing an ECU Manifest](docs/user/ecu-manifests.md).
- How it works: [the design pages](docs/README.md#how-netsim-works), from the architecture to the library API openEaC uses.
- Formats: the [Bus Channel protocol](spec/bus-channel.md) (openEaC's), [ECU Manifests](spec/ecu-manifest.md), [Simulation files](spec/simulation-file.md).
- Why it is built as it is: [the ADRs](adr/). Its words: [GLOSSARY.md](GLOSSARY.md).
- Working on it: [development](docs/development.md).

[docs/README.md](docs/README.md) is the full index.

## License

Apache-2.0 ([LICENSE](LICENSE)).
