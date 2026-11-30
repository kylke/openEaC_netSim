<!-- SPDX-License-Identifier: Apache-2.0 -->

# Development

## The repository

```
src/netsim/         the Python package (the library, the CLI, and gui/: the GUI's server)
gui/                the GUI's front end: React + TypeScript + Vite
tests/              pytest
bench/              load scenarios and the black-box parity check (golden/: its golden files)
rust/               netsim (adr/0004): a Cargo workspace; netsim-core/ is the library, netsim/ the netsim command and its GUI server
spec/               file formats and protocols: bus-channel.md (openEaC's copy), ecu-manifest.md, simulation-file.md
adr/                decisions
docs/               this documentation: user/ (how to use netsim), design/ (how it works)
examples/           an ECU Manifest of openEaC's Door (its Host Run), seen from this clone; openeac-blackbox/, openEaC's Black-box Tests ported to Rust
GLOSSARY.md         the vocabulary
```

[Architecture](design/architecture.md) maps the package's modules to their parts.

## Setting up

```
uv sync                       # .venv with netsim and pytest
uv run pytest                 # every test; those that need openEaC skip without it
```

Clone openEaC next to this repository (`../openEaC`) to run the tests that need it, and build its Door ECU to run the end-to-end tests.

## Tests

| Test file | Checks |
|---|---|
| `test_bus_channel.py` | The Bus Channel protocol: the spec's test vectors, read from `spec/bus-channel.md` itself; how a channel starts; hello requests. |
| `test_spec_copy.py` | `spec/bus-channel.md` is openEaC's, verbatim under its header. |
| `test_openeac_pins.py` | `starlark-pyo3` is at the version openEaC's dev container pins, while it pins one. |
| `test_network.py` | Reading networks: values, choosing one, errors at their file and line, languages. |
| `test_codec.py` | Encoding and decoding Signals; `signal_bits` against `network.star`'s own. |
| `test_rest_of_bus.py` | The Rest of Bus: which Frames, periods without drift or bursts, on change. |
| `test_manifest.py` | ECU Manifests: what is read, what is refused. |
| `test_ecu.py` | The ECU runner's console (`wait_console`, `drain_console`), on a stand-in process. |
| `test_simulation.py` | The Simulation: routers, ECU states, events, Simulation files. |
| `test_cli.py` | The `netsim` command, run in-process against a fake ECU side. |
| `test_gui_server.py` | The GUI's server through HTTP: who may call, editing, running, events, history. |
| `test_door_e2e.py` | End to end against openEaC's Door ECU: through the CLI and an ECU Manifest, and through the library. |
| `gui/src/*.test.ts` | The front end's logic (Vitest): the Trace store, filters, applying events. |

`tests/conftest.py` holds the shared parts: where openEaC is, its example networks, a fake ECU side (a Unix socket server that plays the emulator), and helpers to write ECU Manifests and records.

### What the tests need

| Needs | Found through | Without it |
|---|---|---|
| openEaC (its `network.star`, example networks, spec, Containerfile) | `OPENEAC_DIR`; by default `../..` when this is openEaC's `tools/netsim` submodule, otherwise `../openEaC` | those tests skip, unless `NETSIM_REQUIRE_OPENEAC=1`, which makes a missing openEaC an error |
| the Door ECU, built in openEaC (`testbed/build/mps2-an386/apps/door/`), podman, and openEaC's dev container image | openEaC's `tools/dev` | the end-to-end tests skip; they never build the image (it is large) |
| the built front end (`src/netsim/gui/static/`) | | its test skips, unless `NETSIM_REQUIRE_GUI=1` |

## Parity and performance

netsim is rewritten in Rust ([ADR 0004](../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md), [the plan](../PERF_REWRITE_PLAN.md)). Two tools in `bench/` judge it. Each takes the implementation to check, so the same tool judges the Python netsim and the Rust one.

```
uv run python bench/parity.py check                    # the netsim command against bench/golden/
uv run python bench/parity.py check --netsim <command> # another implementation, e.g. rust/target/release/netsim
uv run python bench/parity.py record [CASE ...]        # re-record goldens (only for a fixed bug: say why in the commit)
uv run python bench/load.py small|medium|large|target [--front-end gui] [--seconds 10] [--netsim <command>]
uv run python bench/load.py capacity [--netsim <command>]
uv run python bench/compare.py record                  # bench/baseline.json, from this machine
uv run python bench/compare.py check [--netsim <command>] [--require-target]
uv run python bench/compare.py relative --netsim <command> [--min-ratio 5]
```

- **`parity.py`** is a black box. It drives the `netsim` command with fake ECU sides over Unix sockets, from streams built with a fixed seed. Most of what it compares must match exactly: stdout, exit status, notes (sorted), and what netsim sent. Numbers may differ by a relative 1e-9. It leaves out what depends on timing: host times, and how many times a periodic Frame went out.
  A case times its input by what netsim does (a Frame it sent, a note it printed), never by a sleep alone, so that a slow machine gives the same result. CI runs it, with openEaC.
- **`load.py`** is a black box too. A paced scenario runs a realistic load: ECU sides sending at a fixed rate, each in a process of its own, and the Rest of Bus playing the other ECUs. After a second's warm-up it measures, for a few seconds:
  - netsim's CPU use, from `/proc`;
  - the rates netsim achieved;
  - how far the Trace lags behind (`time_us` carries the host's monotonic time when the ECU side wrote the Frame);
  - the error of the Rest of Bus's periods.

  It drives `rest-of-bus --format jsonl` (`--front-end cli`), or `netsim gui` through its event stream (`--front-end gui`). `target` is the target of the plan: 4 buses of 1 Mbit/s, 8 ECUs under test, 32,000 Frames/s. `capacity` floods one Bus Channel, and gives the Frames/s netsim traces flat out, as the best of 3 runs.
- **`compare.py`** is the performance gate.
  - `check` fails when a paced scenario is more than 10% worse than `bench/baseline.json`, and reports whether `target` meets the plan's target.
  - `capacity` varies by 20% or more between runs of the same code, so `check` only reports it.
  - `relative` runs `capacity` on two implementations, one after the other on the same machine, and fails when the first one is not at least `--min-ratio` times faster.

Timing depends on the machine, so the baseline records which machine it came from. The gate is therefore run on a developer's machine, not on CI's shared runners: before merging a step of the rewrite, run `compare.py check` and put its table in the pull request. `relative` is robust to noise, and CI runs it once a Rust build exists.

[PORTING.md](../PORTING.md) lists every pytest test and where it goes in Rust.

## CI

`.github/workflows/tests.yml` runs on every pull request and every push to `main`:

- **pytest**, on Python 3.11 and 3.14, then the parity check once, with openEaC checked out next to netsim through a read-only deploy key (secret `OPENEAC_DEPLOY_KEY`, without its Upstream submodules). With the key, the tests that need openEaC must run (`NETSIM_REQUIRE_OPENEAC`); without it, they skip. The end-to-end tests skip: nothing builds the Door there.
- **gui**: installs the front end's locked dependencies (`npm ci --ignore-scripts`, Node 24), runs its tests, builds it, then checks that netsim serves it (`NETSIM_REQUIRE_GUI`) and that the wheel holds `netsim/gui/static/index.html`.

- **rust**: the Rust workspace on its oldest Rust (`rust-version`, 1.95) and on stable. It runs `cargo fmt --check`, clippy with warnings as errors, the tests (with openEaC, like pytest), and checks that the benchmarks build. It also formats, lints and builds `examples/openeac-blackbox/`. On stable, it builds the front end first (so that netsim embeds it, and `the_built_front_end_is_served` must pass), then runs every parity case against the Rust netsim.
- **crates**: the crate policy: `cargo-deny` (licenses, advisories, sources, `rust/deny.toml`) and `rust/check_crates.py` (the allowed list, exact versions, ages).

Actions are pinned to commit hashes, of releases at least two weeks old when they are added. Two more workflows let `@claude` answer on issues and pull requests, and review pull requests.

## The Rust workspace

```
cd rust
cargo test                       # netsim-core's tests; those that need openEaC pass with a note without it
cargo bench --bench codec        # criterion: the codec and the protocol
cargo build --release            # target/release/netsim; gui embeds the front end if built
cargo fmt && cargo clippy --all-targets -- -D warnings
python3 check_crates.py [--fix]  # the allowed list, exact versions, crates at least two weeks old
```

- `netsim-core` follows [the Rust API](design/library-api.md#the-rust-api), and is being filled step by step ([the plan](../PERF_REWRITE_PLAN.md)). It depends on `starlark` (at openEaC's version: `tests/network.rs` checks it) and `serde_json`; its benchmarks use `criterion`.
- `netsim` builds the command `netsim`. Its `build.rs` embeds the GUI's front end from `src/netsim/gui/static/` when `npm run build` wrote it there; without it, `netsim gui` serves the page that says how to build it, so `cargo build` never needs Node (build the front end, then `cargo build` again, to embed it). The GUI's server and Workspace live in this binary (`netsim/src/gui/`), never in `netsim-core`. Run the parity check against it: `uv run python bench/parity.py check --netsim rust/target/release/netsim`, and the load scenarios: `uv run python bench/load.py target --netsim rust/target/release/netsim`.
- Its tests port the pytest suite one test at a time ([PORTING.md](../PORTING.md)). `tests/door_e2e.rs` runs openEaC's Door, like `test_door_e2e.py`, and skips the same way. A test that needs a stand-in ECU process runs the test binary itself (`stand_in_ecu` in `netsim/tests/cli.rs`), so that the Rust tests need no Python.
- `netsim-core/tests/common/mod.rs` is the tests' conftest: openEaC's folder, temporary folders, ECU Manifests. `netsim/tests/cli.rs` uses it too, and so do the GUI server's tests, `netsim/src/gui/tests.rs`: unit tests of the binary, since they need its modules, with an HTTP client of their own.
- The tests find openEaC as pytest does (`OPENEAC_DIR`, `../..`, `../openEaC`). Without it, a test that needs it passes with a note on stderr, since Rust has no skip; with `NETSIM_REQUIRE_OPENEAC` set, it fails.
- **The codec's test vectors** (`netsim-core/tests/data/codec_vectors.json`) come from the Python netsim's codec, the reference: `uv run python bench/codec_vectors.py` writes them, from a fixed seed. Write them again only when the Python codec changes for a fixed bug.
- **Adding a crate:** it must be on [ADR 0004](../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md)'s allowed list, pinned with `=x.y.z`, and at least two weeks old. After `cargo update` or a new crate, run `python3 check_crates.py --fix`. It moves every crate in `Cargo.lock` that is younger than two weeks back to its newest compatible version that is old enough.

## The GUI's front end

```
cd gui
npm ci --ignore-scripts
npm test                 # Vitest
npm run build            # type checks, then builds into src/netsim/gui/static/
npm run dev              # hot reload on :5173; /api goes to a netsim gui on port 7420
```

Node 22 or later. With `npm run dev`, open `http://localhost:5173/#token=<the token netsim gui printed>`. The wheel includes the built files (`artifacts` in `pyproject.toml`) although git ignores them.

## The link with openEaC

netsim reads three things from openEaC, and openEaC uses netsim:

- **The network model.** Network files `load()` openEaC's `network.star`. netsim never copies it. When openEaC changes how Signals are placed, `test_codec.py` fails: change `codec.signal_bits` to match ([ADR 0001](../adr/0001-python-reading-network-files-by-path.md)).
- **The Bus Channel spec.** `spec/bus-channel.md` is openEaC's, copied verbatim under a header that says so. When openEaC's changes, `test_spec_copy.py` fails: copy it again under the same header, read what changed, and make the client follow.
- **The Starlark engine's version.** `pyproject.toml` (and `uv.lock`) pin `starlark-pyo3` at `STARLARK_PYO3_VERSION` of openEaC's `tools/container/Containerfile`. `test_openeac_pins.py` checks it, and skips once openEaC no longer pins one: its Black-box Tests then use the Rust netsim, whose `starlark` crate `rust/netsim-core/tests/network.rs` checks against `generator/Cargo.lock`.
- **openEaC uses netsim** as its submodule `tools/netsim`, pinned at a commit, for its Black-box Tests. What they call is an API ([The library API](design/library-api.md)). openEaC's dev image installs `starlark-pyo3` for netsim, so it must stay netsim's only dependency. Work in a clone of this repository, never in openEaC's copy of it.

## Conventions

- Project files start with an `SPDX-License-Identifier: Apache-2.0` line, in a comment. JSON files cannot carry one.
- Python 3.11 or later; Linux and WSL 2.
- No Python dependency other than `starlark-pyo3`. Rust crates: exact versions in `Cargo.lock`, at least two weeks old when added, from the allowed list of [ADR 0004](../adr/0004-netsim-is-a-rust-workspace-its-core-is-the-api.md), checked by `cargo-deny`. npm dependencies are pinned to exact versions, at least two weeks old when added, and installed with `--ignore-scripts`.
- `spec/ecu-manifest.md` and `spec/simulation-file.md` are netsim's: change a format, its reader and its tests together. Any change that an older reader would misread needs a new format version.
- Words follow [GLOSSARY.md](../GLOSSARY.md). A new term goes there first.
- A decision that is hard to reverse, surprising without its context, and the result of a real trade-off gets an ADR in `adr/`.
- The docs say what netsim does. A change of behavior changes the docs with it.
