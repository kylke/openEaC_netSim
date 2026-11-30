# CLAUDE.md

## What this is

The Network Simulator (`netsim`): the Bus Side of openEaC's CAN Bus Channels. It runs ECU Applications as ECUs under test, plays the Rest of Bus around them and shows the Trace, from its command line or its GUI. openEaC sits next to this repository (`../openEaC`, or `OPENEAC_DIR`): read it, never edit it.

Where to look:

- `GLOSSARY.md`: the vocabulary (terms marked _(openEaC)_ come unchanged from openEaC's). Use its words exactly.
- `docs/README.md`: the index. `docs/user/` says how netsim is used, `docs/design/` how it works, precisely enough to rewrite it; `docs/development.md` covers tests, CI and the link with openEaC.
- `spec/`: the Bus Channel protocol (openEaC's, copied verbatim), the ECU Manifest and the Simulation file (netsim's).
- `adr/`: why it is built as it is.

## Commands

```
uv sync                       # .venv with netsim and pytest
uv run pytest                 # every test; openEaC-dependent ones skip without it
uv run netsim show --network ../openEaC/testbed/networks/oem/body.star
uv run netsim gui --manifest examples/door.host.ecu.json
cd gui && npm ci --ignore-scripts && npm test && npm run build   # the GUI's front end
cd rust && cargo test && cargo clippy --all-targets -- -D warnings   # the Rust netsim (adr/0004)
uv run python bench/parity.py check                          # the black-box parity check
```

## Rules

- The docs are the reference for behavior. A change of behavior updates `docs/` (and `spec/` for a format) in the same change.
- openEaC's Black-box Tests use netsim's library (`docs/design/library-api.md`), through openEaC's submodule `tools/netsim`, pinned at a commit. Keep that API working. Work in this clone, never in that copy.
- Never copy or reimplement openEaC's `network.star`: networks are evaluated from their file's path (adr/0001). The one exception is `codec.signal_bits`, checked against the original by `tests/test_codec.py`.
- Front ends (the CLI, the GUI) only drive a `Simulation` and listen to its events: no channel, decoding or Rest of Bus logic of their own. The browser only displays and sends commands. The library never imports `netsim.gui`.
- `spec/bus-channel.md` is never edited here. When openEaC's changes, copy it again under the same header.
- `spec/ecu-manifest.md` and `spec/simulation-file.md` are ours: change their reader and its tests with them, and a new format version for any change an older reader would misread.
- Judge an ECU's periods and timeouts in ECU time (`time_us`), never in arrival time.
- One client per Bus Channel: anything that must see a channel goes through netsim's one connection to it.
- Linux and WSL 2, Python 3.11+. No Python dependency besides `starlark-pyo3`, at openEaC's version (`tests/test_openeac_pins.py`). npm dependencies pinned to exact versions, at least two weeks old when added, installed with `--ignore-scripts`.
- netsim is being rewritten in Rust, step by step (`PERF_REWRITE_PLAN.md`, adr/0004). Until the switch the Python netsim is the shipped one, and the rules above apply to it. Every step keeps `uv run python bench/parity.py check` passing. Goldens are re-recorded only for a Python bug fixed in Python first, with a test.
- Project files carry an `SPDX-License-Identifier: Apache-2.0` header (not JSON files: no comments).
