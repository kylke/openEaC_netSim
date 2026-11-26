# Network Simulator (`netsim`)

The Bus Side of the CAN Bus Channels of emulated ECUs: it plays the Rest of Bus of a network around an ECU Application running in [openEaC](https://github.com/kylke/openEaC)'s emulator, and shows the Trace of what goes over the bus. Vocabulary: [GLOSSARY.md](GLOSSARY.md); decisions: [adr/](adr/); the protocol: [spec/bus-channel.md](spec/bus-channel.md) (openEaC's); ECU Manifests: [spec/ecu-manifest.md](spec/ecu-manifest.md) (this repository's).

Works on Linux and WSL 2. Bus Channels are Unix sockets, so on WSL keep them on the Linux file system, not under `/mnt/c`.

## Install

```
uv sync                 # a .venv with netsim and pytest
uv run netsim --help
```

or `uv tool install .` to put `netsim` on your PATH. Requires Python 3.11+.

## Commands

An ECU under test is named by its **ECU Manifest** ([spec/ecu-manifest.md](spec/ecu-manifest.md), adr/0002): a small JSON file that says which ECU it plays, which network it implements, how to start it and which Bus Channel is on which bus. A build writes it next to the ECU Application, or you write one by hand; [examples/door.host.ecu.json](examples/door.host.ecu.json) is one for openEaC's host build of the Door.

The network is a Starlark file: normally the OEM's Network Description, or a Network Extension of it. It `load()`s openEaC's `network.star` itself (adr/0001). `--network` gives it, and `--value` names the network value the file defines (it can be left out when the file defines only one). Without `--network`, the manifest's network is used.

```
netsim show --network ../openEaC/testbed/networks/oem/body.star [--format json]
```

prints the Contributors, buses, ECUs, and Frames (id, length, sender, transmission mode) with their Signals (layout, initial value, Conversion, Receivers).

```
netsim rest-of-bus --manifest examples/door.host.ecu.json
```

starts the ECU under test with its manifest's command, and plays every other ECU of the network on its Bus Channels. Periodic and mixed Frames go out every period (host clock), and on-change Frames go out once at start, all with their Signals' initial values. It prints the Trace, and the ECU's console on stderr (`door| …`), until stopped (Ctrl-C), until the ECU closes a channel or exits. `--quiet` turns off the Trace. With `--attach`, netsim connects to the ECU already running (started by hand, or under a debugger) instead of starting it; a manifest without a command is always attached to.

```
netsim trace --manifest examples/door.host.ecu.json --attach
```

only listens: it prints each Frame the ECU sends, decoded into Signals, with its ECU time. `rest-of-bus` prints the same Trace, plus the Frames it sends:

```
ecu     100000 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC
host     50000 us  tx Body 0x200 BcmCommand  LockRequest=0 VehicleSpeed=0 km/h
```

`rx` lines carry the ECU's time (`time_us`), the one to judge its periods in. `tx` lines (Frames netsim sends) carry the host time since start. `--format jsonl` writes one JSON object per Frame. Notes go to stderr.

Exit status: 0 when stopped, or when the ECU closed a channel or exited; 1 when the ECU cannot be started or a channel cannot be reached; 2 on a usage, manifest or network error; 3 on an unknown protocol version.

## Tests

```
uv run pytest
```

Tests that need openEaC (its `network.star`, example networks and spec) find it through `OPENEAC_DIR` (default `../openEaC`, or `../..` when this is openEaC's `tools/netsim` submodule), and are skipped without it. Two end-to-end tests run openEaC's Door ECU (`testbed/build/mps2-an386/apps/door/`) through openEaC's `tools/dev`, in its dev container: one through the CLI and an ECU Manifest, one through the library. They are skipped when the Door is not built, or when podman or the container image is missing.
