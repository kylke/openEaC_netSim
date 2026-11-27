# CLAUDE.md

## What this is

The Network Simulator (`netsim`): the Bus Side of openEaC's CAN Bus Channels. It plays the Rest of Bus around an ECU Application running in openEaC's emulator, and shows the Trace. Vocabulary lives in `GLOSSARY.md` (terms marked _(openEaC)_ come unchanged from openEaC's), decisions in `adr/`. openEaC sits next to this repository (`../openEaC`, or `OPENEAC_DIR`). Read it, never edit it.

openEaC's Black-box Tests use netsim: what `openEaC/testbed/blackbox/tests/` calls (`Ecu` with its `channels` and console, `RestOfBus`, `load_network`, `decode`) is an API, and changing it breaks them once openEaC moves to the new commit. openEaC holds this repository as the submodule `tools/netsim`, pinned at a commit: work here, in this clone, never in that copy (run from there, the tests find openEaC around it, at `../..`). openEaC's dev image installs `starlark-pyo3` for netsim, so keep it the only dependency.

```
src/netsim/   channel (Bus Channel protocol v1, v2), codec (Signals <-> bytes), network (Starlark networks),
              manifest (ECU Manifests), simulation (the core every front end drives: ECUs under test, a router
              per bus, the Rest of Bus, events; Simulation files), rest_of_bus, trace, show,
              ecu (runs an ECU Application), cli (the netsim command, a front end of simulation),
              gui/ (the GUI's server: workspace, server; adr/0003; never imported by the library)
gui/          the GUI's front end: React + TypeScript + Vite (adr/0003); npm run build -> src/netsim/gui/static/
              (git-ignored, in the wheel); src/trace.ts, events.ts: logic, with Vitest tests
tests/        pytest; conftest.py finds openEaC and holds a fake ECU side (Unix socket server)
spec/         bus-channel.md: openEaC's, copied verbatim (tests/test_spec_copy.py checks it);
              ecu-manifest.md, simulation-file.md: this repository's (adr/0002)
examples/     an ECU Manifest of openEaC's Door (Host Run) seen from this clone; openEaC keeps its own,
              written by hand, in testbed/apps/<app>/ (its adr/0008)
adr/          decisions (0001: Python, networks read by path with starlark-rust; 0002: the ECU Manifest;
              0003: the GUI, a web front end served on 127.0.0.1)
```

## Commands

```
uv sync                       # .venv with netsim and pytest
uv run pytest                 # every test; openEaC-dependent ones skip without it
uv run netsim show --network ../openEaC/testbed/networks/oem/body.star
uv run netsim gui --manifest examples/door.host.ecu.json
cd gui && npm ci --ignore-scripts && npm test && npm run build   # the GUI's front end
```

## Rules

- Never copy or reimplement openEaC's `network.star`: networks are evaluated from their file's path (adr/0001). The one exception is `codec.signal_bits`, checked against the original by `tests/test_codec.py`.
- Front ends (the CLI, the GUI) only drive a `Simulation` and listen to its events: no channel, decoding or Rest of Bus logic of their own.
- `spec/ecu-manifest.md` and `spec/simulation-file.md` are ours: change their reader (`manifest.py`, `simulation.py`) and its tests with them, and a new format version for any change an older reader would misread.
- `spec/bus-channel.md` is never edited here. When openEaC's changes, copy it again under the same header.
- Judge an ECU's periods and timeouts in ECU time (`time_us`), never in arrival time.
- One client per Bus Channel: anything that must see a channel goes through the one connection (the Trace is printed by `rest-of-bus` for that reason).
- Keep it working on Linux and WSL 2. Python 3.11+, no dependency besides `starlark-pyo3`, at openEaC's version (`STARLARK_PYO3_VERSION` of its Containerfile; `tests/test_openeac_pins.py` checks it).
- Project files carry an `SPDX-License-Identifier: Apache-2.0` header (not JSON files: no comments).
- The front end only displays and sends commands: decoding, states and files stay in Python. Its npm dependencies are pinned to exact versions, at least two weeks old when added, and installed with `--ignore-scripts`.
