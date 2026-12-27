# CLAUDE.md

## What this is

The Network Simulator (`netsim`): the Bus Side of openEaC's CAN Bus Channels. It runs ECU Applications as ECUs under test, plays the Rest of Bus around them and shows the Trace, from its command line or its GUI. openEaC sits next to this repository (`../openEaC`, or `OPENEAC_DIR`): read it, never edit it.

Where to look:

- `GLOSSARY.md`: the vocabulary (terms marked _(openEaC)_ are openEaC's, with the same meaning, defined in full in openEaC's `GLOSSARY.md`). Use its words exactly.
- `docs/README.md`: the index. `docs/user/` says how netsim is used, `docs/design/` how it works, precisely enough to rewrite it; `docs/development.md` covers tests, CI and the link with openEaC.
- `spec/`: the Bus Channel protocol and the step protocol (openEaC's, copied verbatim), the ECU Manifest and the Simulation file (netsim's).
- `adr/`: why it is built as it is.

## Commands

```
cd gui && npm ci --ignore-scripts && npm test && npm run build   # the GUI's front end (netsim embeds it)
cd rust && cargo test && cargo clippy --all-targets -- -D warnings   # netsim (adr/0004)
cd rust && cargo run --release -- show --network ../../openEaC/testbed/networks/oem/body.star
cd rust && cargo run --release -- gui --manifest ../examples/door.host.ecu.json
python3 bench/compare.py check   # the performance gate, on rust/target/release/netsim (docs/development.md)
```

## Rules

- The docs are the reference for behavior. A change of behavior updates `docs/` (and `spec/` for a format) in the same change.
- openEaC's Black-box Tests use `netsim-core` (`docs/design/library-api.md`) through openEaC's submodule `tools/netsim`, pinned at a commit. Keep that API working: `examples/openeac-blackbox/` is the copy of those tests built here, which openEaC takes changes from. Work in this clone, never in openEaC's copy.
- Never copy or reimplement openEaC's `network.star`: networks are evaluated from their file's path (adr/0001). The one exception is `codec::signal_bits`, checked against the original by `rust/netsim-core/tests/network.rs`.
- Front ends (the CLI, the GUI) only drive a `Simulation` and listen to its events: no channel, decoding or Rest of Bus logic of their own. The browser only displays and sends commands. `netsim-core` never knows the GUI: its server lives in the `netsim` binary.
- `spec/bus-channel.md` and `spec/step-protocol.md` are never edited here. When openEaC's change, copy them again under the same header.
- `spec/ecu-manifest.md` and `spec/simulation-file.md` are ours: change their reader and its tests with them, and a new format version for any change an older reader would misread.
- Judge an ECU's periods and timeouts in ECU time (`time_us`), never in arrival time.
- In simulation time, nothing but the pace and the notes may depend on the host's clock or on the order of threads: two runs must give the same Trace (adr/0007).
- One client per Bus Channel: anything that must see a channel goes through netsim's one connection to it.
- Linux and WSL 2. Rust crates: exact versions, at least two weeks old (but for a fix of an advisory or a yanked version, listed in `EXCEPTIONS`), on adr/0004's allowed list (`rust/check_crates.py`). `bench/` is Python 3.11+, standard library only. npm dependencies pinned to exact versions, at least two weeks old when added, installed with `--ignore-scripts`.
- `rust/netsim/tests/expected/` is netsim's exact output, first recorded from the Python netsim it replaced (adr/0004). Re-record it (`NETSIM_UPDATE_EXPECTED=1`) only for a change of output the docs already say, and review the difference.
- Project files carry an `SPDX-License-Identifier: Apache-2.0` header (not JSON files: no comments).
