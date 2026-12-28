<!-- SPDX-License-Identifier: Apache-2.0 -->

# Development

## The repository

```
rust/               netsim (adr/0004): a Cargo workspace; netsim-core/ is the library, netsim-silkit/ its connection to SIL Kit, netsim/ the netsim command and its GUI server
gui/                the GUI's front end: React + TypeScript + Vite (dist/static/: its build, embedded in netsim)
bench/              load scenarios and the performance gate (Python's standard library only)
spec/               file formats and protocols: step-protocol.md (openEaC's copy), ecu-manifest.md, simulation-file.md
adr/                decisions
docs/               this documentation: user/ (how to use netsim), design/ (how it works)
examples/           an ECU Manifest of openEaC's Door (its Host Run), seen from this clone; openeac-blackbox/, the copy of openEaC's Black-box Tests
GLOSSARY.md         the vocabulary
```

[Architecture](design/architecture.md) maps the crates' modules to their parts.

## Setting up

```
(cd gui && npm ci --ignore-scripts && npm run build)   # the front end, before netsim, which embeds it
cd rust
cargo test                       # every test; those that need openEaC pass with a note without it
cargo build --release            # target/release/netsim
cargo fmt && cargo clippy --all-targets -- -D warnings
```

Clone openEaC next to this repository (`../openEaC`) to run the tests that need it, and build its Door ECU to run the end-to-end tests. Rust 1.95 or later (the workspace's `rust-version`, the Rust of Fedora 44's `cargo`, which openEaC's dev container uses).

## Tests

In `rust/`, by crate:

| `netsim-core/tests/` | Check |
|---|---|
| `step_vectors.rs` | The step protocol: the spec's test vectors, read from `spec/step-protocol.md` itself. |
| `spec_copy.rs` | `spec/step-protocol.md` is openEaC's, verbatim under its header. |
| `network.rs` | Reading networks: values, choosing one, errors at their file and line, languages, lookups; `signal_bits` against `network.star`'s own; the `starlark` crate at openEaC's version. |
| `codec_vectors.rs` | Encoding and decoding Signals, against 818 Signals of random layouts (below). |
| `show.rs` | The text of `netsim show`, where openEaC's networks do not reach it. |
| `python_formats.rs` | Numbers and strings in Python's forms. |
| `manifest.rs` | ECU Manifests: what is read, what is refused, paths. |
| `ecu.rs` | The ECU runner, on a stand-in process: its console, its exit status, stopping. |
| `rest_of_bus.rs` | The Rest of Bus: which Frames, when, on change, silenced ECUs. The test holds the clock. |
| `trace_entry.rs` | A Trace entry made from a Frame. |
| `simulation_file.rs` | Simulation files: what is read, what is refused, what is written; which network a Simulation plays. |
| `simulation.rs` | The Simulation: ECU states, events, who plays which ECU, consoles, notes; how it and its ECUs end. |
| `json.rs` | Its events and infos as JSON. |
| `simulation_time.rs` | Its clock, with fake ECUs on real pipes: Steps, the order of Frames, waiting, pace, ending, taking over. |
| `connections.rs` | Outside connections, with a fake kind: both directions, ECUs played outside, what is flagged or dropped, opening and closing. |
| `shared_clock.rs` | The Simulation following the clock of its outside connection, with a fake kind. |

| Others | Check |
|---|---|
| `netsim-silkit/tests/silkit.rs` | The `silkit` connection against the real SIL Kit: an outside tool in C (`tests/peer/peer.c`, written against SIL Kit's headers), one that follows its virtual time (`clocked.c`), its registry and system controller, and what goes wrong. |
| `netsim/tests/cli.rs`, `cli_silkit.rs` | The `netsim` command, run as a process against fake ECUs: its options, output and exit status. |
| `netsim/tests/outputs.rs` | What `netsim` prints, whole: `show`, the Trace of edge cases, error messages (below). |
| `netsim/src/gui/tests.rs` | The GUI's server through HTTP: who may call, editing, running, events, history. |
| `netsim/tests/gui.rs` | `netsim gui`, run as a process: the command, answers and their headers, booleans, the state's network, the event stream, reconnecting. |
| `netsim/tests/door_e2e.rs` | End to end against openEaC's Door ECU: through the command and an ECU Manifest, and through the library. |
| unit tests in `netsim-core/src/` | The codec, numbers and strings in Python's forms, paths, plain values, `show`, reading a console to its end, the limits of a Step and a duration, the lock on an ECU's pipes. |
| unit tests in `netsim-silkit/src/api.rs` | SIL Kit's structs are laid out as in its headers. |
| unit tests in `netsim/src/gui/` | How the server reads paths and queries, the Workspace's history and speed. |
| `gui/src/*.test.ts` | The front end's logic (Vitest): the Trace store, filters, display rules, applying events, API calls. |

`netsim-core/tests/common/mod.rs` holds the shared parts: where openEaC is, its example networks, temporary folders, `StepEcu`, a fake ECU (a thread that plays the emulator on two pipes), and helpers to write ECU Manifests and records. `netsim/tests/*.rs` and the GUI server's tests use it too.

- A test that needs netsim to start its ECU gives the manifest a shell command (`StepEcu::started_manifest`): it says the ECU's hello, then is its console and exit status, while the thread runs the Steps.
- **Expected outputs** (`netsim/tests/expected/`) are netsim's exact output. A change of output that is meant changes the docs that say it, then `NETSIM_UPDATE_EXPECTED=1 cargo test --test outputs` writes the new ones: review their difference in the same change.
- **The codec's test vectors** (`netsim-core/tests/data/codec_vectors.json`) come from another implementation, the codec of the Python netsim that this one replaced, from a fixed seed. They stay as they are: a fix that changes a decoded value changes the file in the same change, and says why.

### What the tests need

| Needs | Found through | Without it |
|---|---|---|
| openEaC (its `network.star`, example networks, spec, `generator/Cargo.lock`) | `OPENEAC_DIR`; by default `../..` when this is openEaC's `tools/netsim` submodule, otherwise `../openEaC` | those tests pass with a note on stderr (Rust has no skip), unless `NETSIM_REQUIRE_OPENEAC=1`, which makes a missing openEaC an error |
| the Door ECU, built in openEaC (`testbed/build/mps2-an386/apps/door/`), podman, and openEaC's dev container image | openEaC's `tools/dev` | the end-to-end tests do nothing, unless `NETSIM_REQUIRE_DOOR=1`; they never build the image (it is large) |
| SIL Kit (its library, registry and headers) and a C compiler (`cc`) | `NETSIM_SILKIT_DIR`: the `SilKit/` folder of an unpacked [release](https://github.com/vectorgrp/sil-kit/releases) | those tests pass with a note, unless `NETSIM_REQUIRE_SILKIT=1` |
| the built front end (`gui/dist/static/`) | | its test does nothing, unless `NETSIM_REQUIRE_GUI=1` |

## Performance

The target: 4 full 1 Mbit/s buses with 8 ECUs under test, 32,000 Frames/s, cost netsim less than one core at real time (1000 ms of CPU for each second of simulation time). Tools in `bench/` judge it, with Python 3.11 or later and nothing else:

```
python3 bench/load.py small|medium|large|target [--front-end gui] [--seconds 10] [--netsim <command>]
python3 bench/load.py capacity [--netsim <command>]
python3 bench/compare.py record                  # bench/baseline.json, from this machine
python3 bench/compare.py check [--require-target]
python3 bench/compare.py floor                   # CI's check
```

They run `rust/target/release/netsim` unless `--netsim` names another command.

- **`load.py`** is a black box. A realistic scenario runs fake ECUs, each in a process of its own, that send at a fixed rate of simulation time, and the Rest of Bus playing the other ECUs, as fast as netsim can. It measures, over a few seconds of simulation time:
  - netsim's CPU time for each second of simulation time;
  - how many times faster than real time the Simulation goes (the fake ECUs cost time too, and an emulator costs more);
  - how many Frames are missing in the Trace: none may be (`--front-end cli`).

  It drives `rest-of-bus --format jsonl` (`--front-end cli`), or `netsim gui` through its event stream (`--front-end gui`). `target` is the target above. In `capacity`, one ECU sends 2000 Frames in each Step: it gives the Frames/s netsim traces flat out, as the best of 3 runs.
- **`compare.py`** is the performance gate.
  - `check` fails when a realistic scenario costs more than 10% (and 10 ms) more CPU time than in `bench/baseline.json`, or lost a Frame, and reports whether `target` meets the target.
  - `times_real_time` and `capacity` vary by 20% or more between runs of the same code, so `check` only reports them.
  - `record` writes a new baseline.
  - `floor` fails when `capacity` is under a fixed minimum (`FLOOR`), or lost a Frame.

Timing depends on the machine, so the baseline records which machine it came from. The gate is therefore run on a developer's machine, not on CI's shared runners: before merging a change that may cost time, run `compare.py check` and put its table in the pull request. CI runs only `floor`, loose enough for its runners. `criterion` times the codec and the protocol: `cargo bench --bench codec`.

## CI

`.github/workflows/tests.yml` runs on every pull request, on every push to `main`, and every week (openEaC's `main` changes without a change here), with openEaC checked out next to netsim from its public repository (without its Upstream submodules). The tests that need openEaC must run (`NETSIM_REQUIRE_OPENEAC`). The end-to-end tests run only in the `door` job, weekly or started by hand, which builds the Door in openEaC's dev container (`NETSIM_REQUIRE_DOOR`).

- **gui**: installs the front end's locked dependencies (`npm ci --ignore-scripts`, Node 24), runs its tests, and builds it (type checks first).
- **rust**: the workspace on its oldest Rust (`rust-version`, 1.95) and on stable. It runs `cargo fmt --check`, clippy with warnings as errors, the tests (those of `netsim-silkit` against SIL Kit 5.0.9, downloaded and checked against its checksum), and checks that the benchmarks build. It also formats, lints and builds `examples/openeac-blackbox/`. On stable, it builds the front end first (so that netsim embeds it, and `the_built_front_end_is_served` must pass), and runs `compare.py floor`.
- **crates**: the crate policy: `cargo-deny` (licenses, advisories, sources, `rust/deny.toml`) and `rust/check_crates.py` (the allowed list, exact versions, ages).

`.github/workflows/release.yml` builds `netsim` for Linux x86_64 and aarch64 (cross-compiled, then run under QEMU's user mode), the front end embedded, on pull requests that change the workflow. For a tag `vX.Y.Z` that matches the workspace's version, it publishes them as a GitHub release.

Actions are pinned to commit hashes, of releases at least two weeks old when they are added. Two more workflows let `@claude` answer on issues and pull requests, and review pull requests.

## The Rust workspace

- `netsim-core` is [the library API](design/library-api.md). It depends on `starlark` (at openEaC's version: `tests/network.rs` checks it), `serde_json` and `regex`; its benchmarks use `criterion`.
- `netsim-silkit` is the `silkit` kind of outside connection ([The SIL Kit connection](design/sil-kit.md)). It never links SIL Kit: `src/api.rs` declares what it calls and finds it in the user's library. A function added there is declared as SIL Kit's `silkit/capi/*.h` does, and is not an experimental one.
- `netsim` builds the command `netsim`. Its `build.rs` embeds the GUI's front end from `gui/dist/static/` when `npm run build` wrote it there; without it, `netsim gui` serves the page that says how to build it, so `cargo build` never needs Node (build the front end, then `cargo build` again, to embed it). The GUI's server and Workspace live in this binary (`netsim/src/gui/`), never in `netsim-core`.
- **Adding a crate:** it must be on [ADR 0004](../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md)'s allowed list, pinned with `=x.y.z`, and at least two weeks old. After `cargo update` or a new crate, run `python3 check_crates.py --fix`. It moves every crate in `Cargo.lock` that is younger than two weeks back to its newest compatible version that is old enough. A version that fixes a RustSec advisory or replaces a yanked one may be younger: list it in `EXCEPTIONS`, with the advisory or the yanked version, until it is two weeks old (the check then says to remove it). It checks `examples/openeac-blackbox/` too: its lock may hold only crates of `rust/Cargo.lock`, at the same versions.

## The GUI's front end

```
cd gui
npm ci --ignore-scripts
npm test                 # Vitest
npm run build            # type checks, then builds into dist/static/
npm run dev              # hot reload on :5173; /api goes to a netsim gui on port 7420
```

Node 22 (22.12 or later) or 24, which CI uses. With `npm run dev`, open `http://localhost:5173/#token=<the token netsim gui printed>`. git ignores the built files; release binaries embed them.

## The link with openEaC

netsim takes three things from openEaC, openEaC uses netsim, and its SIL Kit Adapter has code for the same jobs:

- **The network model.** Network files `load()` openEaC's `network.star`. netsim never copies it. When openEaC changes how Signals are placed, `signal_bits_is_network_stars` in `netsim-core/tests/network.rs` fails: change `codec::signal_bits` to match ([ADR 0001](../adr/0001-python-reading-network-files-by-path.md)).
- **The step protocol.** `spec/step-protocol.md` is openEaC's, copied verbatim under a header that says so. When openEaC's changes, `spec_copy.rs` fails: copy it again under the same header, read what changed, and make netsim's side follow.
- **The Starlark engine's version.** The `starlark` crate is at the version of openEaC's `generator/Cargo.lock`, the engine of its Config Generator. `starlark_is_at_openeacs_version` in `netsim-core/tests/network.rs` checks it.
- **openEaC's SIL Kit Adapter** joins one ECU to SIL Kit without netsim. It has its own code for what netsim does too: SIL Kit's functions (`netsim-silkit/src/api.rs` is a copy in both), its clock, the step protocol, ECU Manifests, and starting and stopping an ECU. Whoever changes one of these here looks at the adapter in the same piece of work. openEaC's [MAINTAIN.md](https://github.com/kylke/openEaC/blob/main/MAINTAIN.md#changing-the-sil-kit-adapter-or-its-counterpart-in-netsim) says which files belong together, which differences are meant, and what a change needs.
- **openEaC uses netsim** as its submodule `tools/netsim`, pinned at a commit, for its Black-box Tests (`testbed/blackbox/`, the same tests as `examples/openeac-blackbox/`, with its own path to `netsim-core`). What they call is an API ([The library API](design/library-api.md)). Work in a clone of this repository, never in openEaC's copy of it.

## Conventions

- Project files start with an `SPDX-License-Identifier: Apache-2.0` line, in a comment. JSON files cannot carry one.
- Linux and WSL 2.
- Rust crates: exact versions in `Cargo.lock`, at least two weeks old when added (but for a fix of an advisory or a yanked version, listed in `check_crates.py`), from the allowed list of [ADR 0004](../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md), checked by `cargo-deny`. npm dependencies are pinned to exact versions, at least two weeks old when added, and installed with `--ignore-scripts`. `bench/` uses Python's standard library only.
- `spec/ecu-manifest.md` and `spec/simulation-file.md` are netsim's: change a format, its reader and its tests together. Any change that an older reader would misread needs a new format version.
- Words follow [GLOSSARY.md](../GLOSSARY.md). A new term goes there first.
- A decision that is hard to reverse, surprising without its context, and the result of a real trade-off gets an ADR in `adr/`.
- The docs say what netsim does. A change of behavior changes the docs with it.
