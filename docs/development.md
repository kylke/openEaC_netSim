<!-- SPDX-License-Identifier: Apache-2.0 -->

# Development

## The repository

```
rust/               netsim (adr/0004): a Cargo workspace; netsim-core/ is the library, netsim-silkit/ its connection to SIL Kit, netsim/ the netsim command and its GUI server
gui/                the GUI's front end: React + TypeScript + Vite (dist/static/: its build, embedded in netsim)
bench/              load scenarios and the performance gate (Python's standard library only)
spec/               file formats and protocols: bus-channel.md and step-protocol.md (openEaC's copies), ecu-manifest.md, simulation-file.md
adr/                decisions
docs/               this documentation: user/ (how to use netsim), design/ (how it works)
examples/           an ECU Manifest of openEaC's Door (its Host Run), seen from this clone; openeac-blackbox/, openEaC's Black-box Tests in Rust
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

A clone made before step 7 of [the plan](../PERF_REWRITE_PLAN.md) (so is openEaC's `tools/netsim`, if it ever held the Python netsim) keeps files git ignores or never tracked, which `git pull` leaves: the old front end's build (`src/netsim/gui/static/`), `__pycache__/` and `.venv/`. `git clean -dx -n src tests .venv` lists them (`-x`, not `-X`: the old build folder is no longer ignored, and nothing under these paths is tracked any more); without `-n`, it deletes them.

Clone openEaC next to this repository (`../openEaC`) to run the tests that need it, and build its Door ECU to run the end-to-end tests. Rust 1.95 or later (the workspace's `rust-version`, the Rust of Fedora 44's `cargo`, which openEaC's dev container uses).

## Tests

| Tests | Check |
|---|---|
| `netsim-core/tests/spec_vectors.rs` | The Bus Channel protocol: the spec's test vectors, read from `spec/bus-channel.md` itself. |
| `netsim-core/tests/step_vectors.rs` | The step protocol: the spec's test vectors, read from `spec/step-protocol.md` itself. |
| `netsim-core/tests/spec_copy.rs` | `spec/bus-channel.md` and `spec/step-protocol.md` are openEaC's, verbatim under their header. |
| `netsim-core/tests/bus_channel.rs` | The client: how a channel starts, joining a running ECU, hello requests, sending. |
| `netsim-core/tests/network.rs` | Reading networks: values, choosing one, errors at their file and line, languages; `signal_bits` against `network.star`'s own; the `starlark` crate at openEaC's version. |
| `netsim-core/tests/codec_vectors.rs` | Encoding and decoding Signals, against 818 Signals of random layouts (below). |
| `netsim-core/tests/rest_of_bus.rs` | The Rest of Bus: which Frames, on change, silenced ECUs. |
| `netsim-core/tests/manifest.rs`, `simulation_file.rs` | ECU Manifests and Simulation files: what is read, what is refused, paths. |
| `netsim-core/tests/ecu.rs` | The ECU runner's console (`wait_console`, `drain_console`), on a stand-in process. |
| `netsim-core/tests/simulation.rs`, `simulation_ends.rs` | The Simulation: routers, ECU states, events, falling behind; how it and its ECUs end. |
| `netsim-core/tests/simulation_time.rs` | Simulation time, with fake ECUs on real pipes: Steps, the order of Frames, waiting, pace, ending, taking over. |
| `netsim-core/tests/connections.rs` | Outside connections, with a fake kind: both directions, ECUs played outside, what is flagged or dropped, opening and closing. |
| `netsim-silkit/tests/silkit.rs` | The `silkit` connection against the real SIL Kit: an outside tool in C (`tests/peer/peer.c`, written against SIL Kit's headers), one that follows its virtual time (`clocked.c`), its registry and system controller, and what goes wrong. |
| `netsim/tests/cli.rs` | The `netsim` command, run as a process against fake ECU sides. |
| `netsim/tests/outputs.rs` | What `netsim` prints, whole: `show`, the Trace of edge cases, error messages (below). |
| `netsim/src/gui/tests.rs` | The GUI's server through HTTP: who may call, editing, running, events, history. |
| `netsim/tests/door_e2e.rs` | End to end against openEaC's Door ECU: through the command and an ECU Manifest, and through the library. |
| unit tests in `netsim-core/src/` | The codec, COBS and records, Python's formats of numbers, periods without drift. |
| `gui/src/*.test.ts` | The front end's logic (Vitest): the Trace store, filters, applying events. |

`netsim-core/tests/common/mod.rs` holds the shared parts: where openEaC is, its example networks, temporary folders, a fake ECU side (a Unix socket server that plays the emulator), and helpers to write ECU Manifests and records. `netsim/tests/*.rs` and the GUI server's tests use it too.

- A test that needs a stand-in ECU process runs the test binary itself (`stand_in_ecu` in `netsim/tests/cli.rs`, `slow_stand_in_ecu` in `netsim/src/gui/tests.rs`).
- **Expected outputs** (`netsim/tests/expected/`) were recorded from the Python netsim, before it was removed. A change of output that is meant changes the docs that say it, then `NETSIM_UPDATE_EXPECTED=1 cargo test --test outputs` writes the new ones: review their difference in the same change.
- **The codec's test vectors** (`netsim-core/tests/data/codec_vectors.json`) come from the Python netsim's codec too, from a fixed seed. They stay as they are: a fix that changes a decoded value changes the file in the same change, and says why.

### What the tests need

| Needs | Found through | Without it |
|---|---|---|
| openEaC (its `network.star`, example networks, spec, `generator/Cargo.lock`) | `OPENEAC_DIR`; by default `../..` when this is openEaC's `tools/netsim` submodule, otherwise `../openEaC` | those tests pass with a note on stderr (Rust has no skip), unless `NETSIM_REQUIRE_OPENEAC=1`, which makes a missing openEaC an error |
| the Door ECU, built in openEaC (`testbed/build/mps2-an386/apps/door/`), podman, and openEaC's dev container image | openEaC's `tools/dev` | the end-to-end tests do nothing; they never build the image (it is large) |
| SIL Kit (its library, registry and headers) and a C compiler (`cc`) | `NETSIM_SILKIT_DIR`: the `SilKit/` folder of an unpacked [release](https://github.com/vectorgrp/sil-kit/releases) | those tests pass with a note, unless `NETSIM_REQUIRE_SILKIT=1` |
| the built front end (`gui/dist/static/`) | | its test does nothing, unless `NETSIM_REQUIRE_GUI=1` |

## Performance

The target ([the plan](../PERF_REWRITE_PLAN.md), Q1): 4 full 1 Mbit/s buses, 8 ECUs under test, under one core, the Rest of Bus's period error p99 under 1 ms (in host time: how precisely netsim schedules its own sends), the Trace's lag p99 under 10 ms (60 ms through the GUI). Tools in `bench/` judge it, with Python 3.11 or later and nothing else:

```
python3 bench/load.py small|medium|large|target [--front-end gui] [--seconds 10] [--netsim <command>]
python3 bench/load.py capacity [--netsim <command>]
python3 bench/compare.py record                  # bench/baseline.json, from this machine
python3 bench/compare.py check [--require-target]
python3 bench/compare.py floor                   # CI's check
```

They run `rust/target/release/netsim` unless `--netsim` names another command.

- **`load.py`** is a black box. A paced scenario runs a realistic load: ECU sides sending at a fixed rate, each in a process of its own, and the Rest of Bus playing the other ECUs. After a second's warm-up it measures, for a few seconds:
  - netsim's CPU use, from `/proc`;
  - the rates netsim achieved;
  - how far the Trace lags behind (`time_us` carries the host's monotonic time when the ECU side wrote the Frame);
  - the error of the Rest of Bus's periods.

  It drives `rest-of-bus --format jsonl` (`--front-end cli`), or `netsim gui` through its event stream (`--front-end gui`). `target` is the target above: 32,000 Frames/s. `capacity` floods one Bus Channel, and gives the Frames/s netsim traces flat out, as the best of 3 runs.
- **`compare.py`** is the performance gate.
  - `check` fails when a paced scenario is more than 10% worse than `bench/baseline.json`, and reports whether `target` meets the target.
  - `capacity` varies by 20% or more between runs of the same code, so `check` only reports it.
  - `floor` fails when `capacity` is under a fixed minimum (`FLOOR`, 175,000 Frames/s: half of what the baseline's machine does).

Timing depends on the machine, so the baseline records which machine it came from. The gate is therefore run on a developer's machine, not on CI's shared runners: before merging a change that may cost time, run `compare.py check` and put its table in the pull request. CI runs only `floor`, loose enough for its runners. `criterion` times the codec and the protocol: `cargo bench --bench codec`.

## CI

`.github/workflows/tests.yml` runs on every pull request and every push to `main`, with openEaC checked out next to netsim from its public repository (without its Upstream submodules). The tests that need openEaC must run (`NETSIM_REQUIRE_OPENEAC`). The end-to-end tests do nothing: nothing builds the Door there.

- **gui**: installs the front end's locked dependencies (`npm ci --ignore-scripts`, Node 24), runs its tests, and builds it (type checks first).
- **rust**: the workspace on its oldest Rust (`rust-version`, 1.95) and on stable. It runs `cargo fmt --check`, clippy with warnings as errors, the tests (those of `netsim-silkit` against SIL Kit 5.0.9, downloaded and checked against its checksum), and checks that the benchmarks build. It also formats, lints and builds `examples/openeac-blackbox/`. On stable, it builds the front end first (so that netsim embeds it, and `the_built_front_end_is_served` must pass), and runs `compare.py floor`.
- **crates**: the crate policy: `cargo-deny` (licenses, advisories, sources, `rust/deny.toml`) and `rust/check_crates.py` (the allowed list, exact versions, ages).

`.github/workflows/release.yml` builds `netsim` for Linux x86_64 and aarch64 (cross-compiled, then run under QEMU's user mode), the front end embedded, on pull requests that change it. For a tag `vX.Y.Z` that matches the workspace's version, it publishes them as a GitHub release.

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

Node 22 or later. With `npm run dev`, open `http://localhost:5173/#token=<the token netsim gui printed>`. git ignores the built files; release binaries embed them.

## The link with openEaC

netsim reads four things from openEaC, and openEaC uses netsim:

- **The network model.** Network files `load()` openEaC's `network.star`. netsim never copies it. When openEaC changes how Signals are placed, `signal_bits_is_network_stars` in `netsim-core/tests/network.rs` fails: change `codec::signal_bits` to match ([ADR 0001](../adr/0001-python-reading-network-files-by-path.md)).
- **The Bus Channel spec.** `spec/bus-channel.md` is openEaC's, copied verbatim under a header that says so. When openEaC's changes, `spec_copy.rs` fails: copy it again under the same header, read what changed, and make the client follow.
- **The step protocol.** `spec/step-protocol.md`, in the same way.
- **The Starlark engine's version.** The `starlark` crate is at the version of openEaC's `generator/Cargo.lock`, the engine of its Config Generator. `starlark_is_at_openeacs_version` in `netsim-core/tests/network.rs` checks it.
- **openEaC uses netsim** as its submodule `tools/netsim`, pinned at a commit, for its Black-box Tests (`testbed/blackbox/`, a copy of `examples/openeac-blackbox/` with its own path to `netsim-core`). What they call is an API ([The library API](design/library-api.md)). Work in a clone of this repository, never in openEaC's copy of it.

## Conventions

- Project files start with an `SPDX-License-Identifier: Apache-2.0` line, in a comment. JSON files cannot carry one.
- Linux and WSL 2.
- Rust crates: exact versions in `Cargo.lock`, at least two weeks old when added (but for a fix of an advisory or a yanked version, listed in `check_crates.py`), from the allowed list of [ADR 0004](../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md), checked by `cargo-deny`. npm dependencies are pinned to exact versions, at least two weeks old when added, and installed with `--ignore-scripts`. `bench/` uses Python's standard library only.
- `spec/ecu-manifest.md` and `spec/simulation-file.md` are netsim's: change a format, its reader and its tests together. Any change that an older reader would misread needs a new format version.
- Words follow [GLOSSARY.md](../GLOSSARY.md). A new term goes there first.
- A decision that is hard to reverse, surprising without its context, and the result of a real trade-off gets an ADR in `adr/`.
- The docs say what netsim does. A change of behavior changes the docs with it.
