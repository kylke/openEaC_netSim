# Network Simulator (`netsim`)

The Bus Side of the CAN Bus Channels of emulated ECUs: it plays the Rest of Bus of a network around an ECU Application running in [openEaC](https://github.com/kylke/openEaC)'s emulator, and shows the Trace of what goes over the bus. Vocabulary: [GLOSSARY.md](GLOSSARY.md); decisions: [adr/](adr/); the protocol: [spec/bus-channel.md](spec/bus-channel.md) (openEaC's); ECU Manifests and Simulation files: [spec/ecu-manifest.md](spec/ecu-manifest.md), [spec/simulation-file.md](spec/simulation-file.md) (this repository's).

Works on Linux and WSL 2. Bus Channels are Unix sockets, so on WSL keep them on the Linux file system, not under `/mnt/c`.

## Install

```
uv sync                 # a .venv with netsim and pytest
uv run netsim --help
```

or `uv tool install .` to put `netsim` on your PATH. Requires Python 3.11+. The GUI's front end is not in the repository: build it first (see [GUI](#gui)), or `netsim gui` serves a page that says how.

## Commands

An ECU under test is named by its **ECU Manifest** ([spec/ecu-manifest.md](spec/ecu-manifest.md), adr/0002): a small JSON file that says which ECU it plays, which network it implements, how to start it and which Bus Channel is on which bus. It is written by hand, next to the ECU Application, once per build of it. openEaC keeps the Door's beside its Config Source: `testbed/apps/door/door.ecu.json` (its container build, started through `tools/dev`) and `door.host.ecu.json` (its Host Run). A customer with another toolchain writes their own, and a build may write it. [examples/door.host.ecu.json](examples/door.host.ecu.json) is the Door's Host Run seen from this clone, with openEaC next to it.

The network is a Starlark file: normally the OEM's Network Description, or a Network Extension of it. It `load()`s openEaC's `network.star` itself (adr/0001). `--network` gives it, and `--value` names the network value the file defines (it can be left out when the file defines only one). Without `--network`, the manifest's network is used.

```
netsim show --network ../openEaC/testbed/networks/oem/body.star [--format json]
```

prints the Contributors, buses, ECUs, and Frames (id, length, sender, transmission mode) with their Signals (layout, initial value, Conversion, Receivers).

```
netsim rest-of-bus --manifest examples/door.host.ecu.json [--manifest other.ecu.json ...] [--save door.sim.json]
```

starts each ECU under test with its manifest's command, and plays every other ECU of the network on their Bus Channels. Periodic and mixed Frames go out every period (host clock), and on-change Frames go out once at start, all with their Signals' initial values. A Frame an ECU under test sends also goes to the other ECUs under test on its bus. It prints the Trace, and each ECU's console on stderr (`door| …`), until stopped (Ctrl-C), or until no ECU under test runs any more (each closed a channel or exited); one that ends or cannot start leaves the others running. One that cannot start is played by the Rest of Bus instead; one that ends while the others run falls silent, as on a real bus where it died: the Rest of Bus does not take it over, and a note says so. An ECU under test that stops reading delays only itself: once 1000 Frames wait for it, later ones to it are dropped, with a note. `--quiet` turns off the Trace. With `--attach`, netsim connects to ECUs already running (started by hand, or under a debugger) instead of starting them; a manifest without a command is always attached to.

`--save` also writes the Simulation as a Simulation file ([spec/simulation-file.md](spec/simulation-file.md)), and

```
netsim run door.sim.json [--network ...] [--format jsonl] [--quiet]
```

runs it again.

```
netsim trace --manifest examples/door.host.ecu.json --attach
```

only listens: it prints each Frame the ECU sends, decoded into Signals, with its ECU time. `rest-of-bus` prints the same Trace, plus the Frames it sends:

```
ecu     100000 us  rx Body 0x120 DoorStatus  DoorOpen=closed DoorLocked=1 DoorAngle=291 DoorTemp=21 degC
host     50000 us  tx Body 0x200 BcmCommand  LockRequest=0 VehicleSpeed=0 km/h
```

`rx` lines carry the ECU's time (`time_us`), the one to judge its periods in. `tx` lines (Frames netsim sends) carry the host time since the Simulation started. `--format jsonl` writes one JSON object per Frame. Notes go to stderr.

Exit status: 0 when stopped, or when every ECU under test closed a channel or exited; 1 when an ECU under test cannot be started or a channel cannot be reached; 2 on a usage, manifest, Simulation file or network error; 3 on an unknown protocol version.

## GUI

```
netsim gui [door.sim.json] [--manifest door.ecu.json ...] [--network ... [--value ...]] [--port 7420] [--no-browser]
```

serves the GUI on `127.0.0.1` and opens it in the browser (adr/0003). It prints its URL, which carries a token: open that URL (on WSL, in the Windows browser). In the GUI you add ECUs under test by their ECU Manifests, pick the network, start and stop the Simulation, and watch its Trace and each ECU's console. Ctrl-C stops it, along with the Simulation.

The GUI has three parts:
- **Left: the ECUs under test.** Add one with its ECU Manifest, picked from the machine netsim runs on. Each shows its state (starting, running, failed, closed, exited) and why it ended. You also choose the network (by default, the one the manifests name) and whether netsim plays the Rest of Bus.
- **Middle: the Trace.** It's a table that only draws the rows on screen, so it keeps up with a busy bus. It holds the last 100,000 Frames, in ECU time for `rx` and host time for `tx`. You can filter it by Frame, id, Signal, ECU or problem, pause it, follow the newest Frames, and export the Frames shown as `trace.jsonl` (the API also serves everything netsim kept, at `/api/trace.jsonl`). Clicking a Frame shows its Signals, raw and physical.
- **Bottom: notes and consoles.** netsim's notes, and the last 500 lines of each ECU's console.

Clear and Pause act on your browser's view only. A browser that opens late, or reconnects, gets the Trace, notes and console lines it missed, as far as netsim still keeps them; a console marks the lines that are gone (`[netsim: earlier lines are no longer kept]`). Several browsers can watch one `netsim gui`. A new Simulation (Start), or a restarted `netsim gui`, starts every browser's view anew.

Open, Save and Save as… use Simulation files (`*.sim.json`, as `netsim run` reads them).

The front end lives in `gui/` (React, TypeScript, Vite) and is built into `src/netsim/gui/static/`. The wheel carries it, and git ignores it. A clone that has not built it serves a page that says so, and the API stays available. To work on it (Node 22 or later):

```
cd gui
npm ci --ignore-scripts
npm test                 # Vitest: the Trace store, filters, event handling
npm run build            # type checks, then builds into src/netsim/gui/static/
npm run dev              # hot reload on :5173; /api goes to a netsim gui on port 7420
```

With `npm run dev`, open `http://localhost:5173/#token=<the token netsim gui printed>`.

## Tests

```
uv run pytest
cd gui && npm test       # the front end's logic (Vitest)
```

Tests that need openEaC (its `network.star`, example networks and spec) find it through `OPENEAC_DIR` (default `../openEaC`, or `../..` when this is openEaC's `tools/netsim` submodule), and are skipped without it. Two end-to-end tests run openEaC's Door ECU (`testbed/build/mps2-an386/apps/door/`) through openEaC's `tools/dev`, in its dev container: one through the CLI and an ECU Manifest, one through the library. They are skipped when the Door is not built, or when podman or the container image is missing.

CI (`.github/workflows/tests.yml`) runs pytest on Python 3.11 and 3.14 with openEaC checked out next to netsim, and a `gui` job that tests and builds the front end, then checks that netsim serves it and that the wheel holds it.
