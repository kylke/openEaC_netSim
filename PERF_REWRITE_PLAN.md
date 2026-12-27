<!-- SPDX-License-Identifier: Apache-2.0 -->

# netsim: performance and the Rust rewrite

Analysis and plan only: nothing in `src/` has changed. The decisions behind it were settled in one design session (Q1–Q24, summarized under [Decisions](#decisions)). Measured on 2026-11-29: Fedora 44, 8 cores, Python 3.14.10, netsim at `d9694f9`.

## 1. What netsim is, as code

netsim is not a batch simulator. It is a **real-time I/O tool**: nothing in it is random, it has no seeds, no graph library, no dataframes, no `deepcopy`. Its only dependency is `starlark-pyo3`. "Faster" therefore means **keeping up with a live bus, on time, with low CPU**, not finishing a run sooner.

| Layer | Modules | Kind |
|---|---|---|
| Entry points | `cli.py` (`netsim show/trace/rest-of-bus/run/gui`), `gui/server.py` (`http.server`, SSE), openEaC's Black-box Tests (the library API) | I/O, presentation |
| Config | `manifest.py` (ECU Manifests), `simulation.py`'s `SimulationSetup` (Simulation files), `network.py` (Starlark through starlark-pyo3) | Loaded once |
| The core loop | `channel.py` (a reader thread per Bus Channel: COBS, records), `simulation.py` (a router per bus, a `_Writer` thread with a 1000-Frame queue per ECU under test per bus, a 50 ms watcher, events), `rest_of_bus.py` (one thread on the host clock) | **Per-Frame computation and I/O** |
| Per-Frame computation | `codec.py` (`signal_bits`, `decode`, `encode`, `physical`), `trace.py` (`Trace.entry`, `text`) | **The hot path** |
| Presentation | `gui/workspace.py` (history of 100k entries under one lock, seq numbers), the React front end in `gui/` | Per-event fan-out |

Data: a network is Starlark's value converted to nested Python dicts and lists; each Frame is a small `Frame` object; each event is a dict (`{"type": "trace", "entry": {...}}`) passed to every listener, synchronously, on the thread that made it.

## 2. Where the time goes

### Scenarios

`bench/load.py` (fake ECU sides in their own processes, sending at a fixed rate; the Rest of Bus playing the other ECUs' 10 ms periodic Frames; synthetic one-bus networks of 8-byte Frames with eight 8-bit Signals each; the CLI's `--format jsonl` work per entry; 10 s each):

| Scenario | CPU | rx Frames/s achieved | tx Frames/s achieved | Rest of Bus 10 ms period: max | Trace lag p99 |
|---|---|---|---|---|---|
| **small**: a fifth of a 500 kbit/s bus (400 + 400 Frames/s) | 27% | 400 / 400 | 400 / 400 | 16.6 ms | 2.4 ms |
| **medium**: a full 500 kbit/s bus, 1 ECU under test (2000 + 2000) | 95% | 2000 / 2000 | 1880 / 2000 | 38 ms | 32 ms |
| **large**: a full 1 Mbit/s bus, 4 ECUs under test (4000 + 2000) | 115% | 1830 / 4000 | 280 / 2000 | 314 ms | **5.6 s** |
| large, with the GUI's Workspace | 104–113% | 1830–3520 / 4000 | 240–370 / 2000 | 620–790 ms | 3.9–5.5 s |

Flat out (fake ECUs flooding, no pacing): 12,400 Frames/s for a 4-Frame network, **2,900 Frames/s** for a 200-Frame network, 1,850 Frames/s with 4 ECUs under test.

So today netsim holds **one** full 500 kbit/s bus, just barely (one core busy, the Rest of Bus already 4× late at worst). Beyond that, it falls behind without bound: the Trace is seconds late, and the Rest of Bus misses most of its periods, which is a *wrong simulation*, not a slow one.

**The baseline** (`bench/baseline.json`, step 1). It was measured as a black box: netsim runs as its own process (`rest-of-bus --format jsonl`, or `netsim gui` with an event-stream client), so neither the harness nor the ECU sides share its CPU or its GIL. That makes it more favorable to Python than the table above, which ran the harness inside netsim's process. Of the scenarios above, `large` now keeps up, but Python sits at its limit there: its Trace lag p99 was 3.6 ms in one run and 255 ms in the next. The Q1 target fails by far:

| `bench/compare.py record`, 10 s each | CPU | rx Frames/s | tx Frames/s | Trace lag p99 | Rest of Bus period error p99 |
|---|---|---|---|---|---|
| small | 27% | 400 / 400 | 400 / 400 | 2.1 ms | 0.7 ms |
| medium | 78% | 2000 / 2000 | 1984 / 2000 | 12.7 ms | 7.6 ms |
| large | 90% | 3999 / 4000 | 1824 / 2000 | 255 ms | 29.7 ms |
| **target**: 4 buses of 1 Mbit/s, 8 ECUs under test | 111% | 8438 / 16000 | 4245 / 16000 | **5.8 s** | 362 ms |
| target, with the GUI | 107% | 15909 / 16000 | 1335 / 16000 | 875 ms | 709 ms |
| capacity: flat out, 200-Frame network | | 2015 Frames/s (best of 3) | | | |

Startup: `netsim --help` 69 ms, `netsim show` of openEaC's Body network 77 ms. Loading a network: 1.2 s for 200 Frames, 3.1 s for 500, **5.0 s for 1000**, of which **76% is starlark-pyo3 converting the value to Python**, 24% evaluating `network.star`. The GUI re-loads the network on every edit.

### Hotspots

py-spy, all threads, medium (2021 samples) and large with the GUI (2802 samples), self time:

| | medium | large + GUI | What it is |
|---|---|---|---|
| `codec.decode` + `signal_bits` + `physical` | **29%** | 11% | Each Signal's bit list rebuilt bit by bit, for every Frame, in Python |
| `codec.encode` | 6% | — | The same, for each Frame the Rest of Bus sends |
| `json` encoding | **14%** | 5% | One `json.dumps` per entry (and again per GUI batch) |
| `BusChannel.send` | 5% | **27%** | One `sendall` per Frame per receiving ECU, from 12 writer threads |
| `BusChannel._read`, `cobs_decode`, `parse_record` | 10% | 8% | Byte-by-byte COBS in Python |
| `Trace.entry` | 7% | 3% | Building the entry dict |
| Locks, `Condition.wait`, `_emit` | 9% | **22%** | Thread hand-offs, the GIL, the listener fan-out |

Per-call costs (single thread): `decode` of 8 Signals 29.6 µs, `Trace.entry` 36.2 µs, `encode` 19.5 µs, `Trace.text` 17.9 µs, `json.dumps(entry)` 14.9 µs, `cobs_decode` 4.3 µs, `parse_record` 1.5 µs. **A traced rx Frame costs about 80 µs of Python**, so one core handles about 12,000 per second at best, and the GIL makes it one core no matter how many threads.

### What makes it slow

1. **Pure-Python per-bit loops** in the codec, recomputing a layout that never changes (it is fixed by the network).
2. **One thread per ECU under test per bus, one system call per Frame**, all serialized by the **GIL**: threads add contention, not parallelism (CPU stays near 100% while work is left undone).
3. **Dicts as the data model**: every Frame becomes a fresh dict of dicts, then JSON, then (in the GUI) a dict again under a lock.
4. **Synchronous listener fan-out** on the reader thread: a slow front end slows the bus.
5. **starlark-pyo3's conversion** of the whole network value to Python.

None of these is Python-the-language alone, and the Rust design below fixes each one by design, not only by speed.

## 3. Parity baseline

`bench/parity.py` is **black box**: it drives the `netsim` command with fake ECU sides over real Unix sockets, so the same check judges the Python netsim of today and the Rust one (`--netsim <command>`). It contains its own COBS and record code, so it doesn't depend on what it judges.

```
uv run python bench/parity.py record                # goldens into bench/golden/ (from the Python netsim)
uv run python bench/parity.py check                 # 18 passed, 0 failed, also with every core busy
uv run python bench/parity.py check --netsim rust/target/release/netsim-rs
```

The 18 cases:
- **`show`**: text and JSON, for openEaC's Body and Door and a 200-Frame synthetic network.
- **`trace`**: text and JSONL, for Body edge cases: unknown id, wrong length, ECU time wrapping at 2³², an extended id.
- **`trace` on a seeded stream**: text and JSONL, 2000 Frames from seed `20261129`, with mixed byte orders, signed Signals, short and empty Frames, and Frames sent by the wrong ECU.
- **`rest-of-bus`** with the Door: rx entries, plus the first data of each Frame netsim sent.
- **An unknown protocol version**: exit 3.
- **Usage, manifest and network errors**: exit 2.
- **`rest-of-bus --save`, then `run`** of the saved Simulation file: the file itself, and both runs.
- **Two ECUs under test** on one bus: each one's Frames forwarded to the other, in order, and the Rest of Bus around them.
- **An ECU under test that stops reading**: the note says its Frames are dropped, and all 30,000 Frames of the other one are still traced.
- **Joining an ECU already running** (`attach`): its first run is dropped, and netsim sends one hello request and reads what follows.
- **`netsim gui` through its HTTP API**:
  - who may call (token, Host, Origin);
  - editing and its errors, saving, browsing, 404, 405 and 415;
  - a run with its event stream;
  - the Trace export.

What it compares:
- **Exactly:** stdout (minus host times), exit codes and notes (as a sorted list).
- **With tolerance:** numbers, within a relative 1e-9.
- **Left out:** anything that depends on timing. That covers:
  - `host_us`, and how many times a periodic Frame went out;
  - `seq` numbers;
  - the order of entries between two sources ([The Trace](docs/design/trace.md));
  - the state the GUI was in at the moment of an answer or event that a busy machine can catch mid-change.

  Timing is judged by the load scenarios instead.
- **The input is timed by what netsim does, not by sleeps.** A case waits for a Frame from netsim, or for one of its notes, before its next move. That way a slow machine gives the same result.

## 4. Architecture

### Option A: a Rust core behind PyO3/maturin, Python API kept

- Crates: `pyo3`, `maturin`, `starlark`, `crossbeam-channel`.
- Data mapping: codec layouts and Frames become Rust structs, and each event becomes a Python dict at the boundary.
- Expected speedup: 5–10× on the codec and channel. The boundary would cap it, though, since events still become Python objects, get JSON-encoded in Python and go through a Python GUI server.
- Risks:
  - two languages and two build systems for good;
  - GIL release and re-entry at every callback;
  - wheels to build per platform for openEaC's image.

Its only reason to exist was keeping openEaC's Black-box Tests in Python unchanged, and that constraint is gone: openEaC may rewrite them.

### Option B: a full Rust rewrite (recommended)

```
rust/                     a Cargo workspace
  netsim-core/            library, no I/O framework: protocol (COBS, records), codec (layouts compiled once per
                          network), networks (the `starlark` crate, at openEaC's Config Generator version, 0.14.2),
                          ECU Manifests and Simulation files (serde, serde_json), the Simulation (threads +
                          crossbeam-channel), the Rest of Bus, the Trace. Its public API replaces the Python library API.
  netsim/                 binary: the CLI (clap) and the GUI server (axum on tokio, SSE), the front end embedded
gui/                      the React front end, unchanged: same HTTP API, same Vitest tests
```

Key choices:
- **Python to Rust mapping:**
  - Network dicts become typed `Network`/`Frame`/`Signal` structs, read directly from Starlark values with no Python conversion.
  - Each Signal gets a precomputed `Layout`: masks and shifts per byte, so decoding is a few instructions.
  - `Frame` becomes a `Copy` struct with `[u8; 8]` data.
  - Events become an `enum Event` that is serialized only where a front end needs it, and once only, shared through `Arc`.
- **Concurrency:**
  - one reader thread per Bus Channel;
  - one writer thread per bus that writes in batches (`writev`), still dropping with a note past 1000 Frames waiting per ECU under test;
  - the Rest of Bus sleeping to absolute deadlines;
  - the watcher;
  - front ends fed through bounded channels, so a slow front end can no longer slow the bus.

  No async in the core: tokio only behind axum.
- **What is dropped or replaced:**
  - starlark-pyo3: replaced by the `starlark` crate, the same engine (ADR 0001's by-path rule holds).
  - `http.server`: replaced by axum.
  - The Python package's built front end: the binary embeds `src/netsim/gui/static/` (where Vite writes it) when it exists at build time, through a `build.rs` with no dependencies. A build without it still serves the "not built" page, so `cargo build` never needs Node. CI and release binaries always build the front end first.
  - The per-ECU writer threads: replaced by one writer per bus.
  - The re-evaluation of the network on every GUI edit: now only when one of its files changes.
  - The Python package and `pyproject.toml`: deleted at the end.
  - Behavior, notes, error texts, formats and the HTTP API stay as `docs/` describes them.
- **openEaC:**
  - Its Black-box Tests become Rust integration tests on `netsim-core`, through the `tools/netsim` submodule as a path dependency.
  - The submodule commit stays the pin. openEaC would rather use a released binary or crate in the long run, but it is too early for that ([openEaC#51](https://github.com/kylke/openEaC/issues/51)).
  - openEaC's `generator/` and netsim stay separate Cargo workspaces.
  - openEaC's container already has `cargo`, and its Config Generator already uses `starlark`.
- **Crate policy:** the npm policy applies to Rust too. Exact versions in `Cargo.lock`, at least two weeks old when added, `cargo-deny` in CI (licenses, advisories), and a short allowed list:
  - `starlark`, `serde`, `serde_json`, `crossbeam-channel`, `clap`, `axum`, `tokio`, `futures-core`, `regex`;
  - `criterion`, for development only.

  No `petgraph`, `ndarray` or `rayon`: there is no graph, matrix or data-parallel work.

**Expected speedup.** The per-Frame cost goes from about 80 µs to about 1–2 µs: a table-driven decode, no allocation on the hot path, and JSON written straight to a buffer. One core then handles more than 300k Frames/s, and the work runs on real parallel threads. The target fixed in Q1 then holds with a wide margin. That target is 4 fully loaded 1 Mbit/s buses (about 32,000 Frames/s), 8 ECUs under test and the GUI attached, with:
- the Rest of Bus's period jitter under 1 ms at p99;
- the Trace under 10 ms behind at p99 for the CLI. The GUI sends events in batches of up to 50 ms by design (ADR 0003), so for the GUI the limit is 60 ms;
- under one core of CPU.

Network loading drops by about 76%, since there is no conversion. What remains is `network.star` evaluating, which openEaC owns.

**Risks:**
- **The rewrite is large: about 2,600 lines of Python and 154 tests.** Mitigated by the black-box parity check and a command-by-command switch-over.
- **`starlark` API changes between versions:** pinned to openEaC's version, and checked by a test (`test_openeac_pins` reads `generator/Cargo.lock`).
- **The library API openEaC uses changes language:** coordinated as one openEaC change at the switch-over (step 6).
- **The real-time behavior** (hello waits, grace periods, SIGTERM then SIGKILL): ported from `docs/design/simulation.md`, which is precise enough for it, and judged by the load scenarios.

## 5. Migration steps

Each step lands on its own branch and pull request, keeps `uv run pytest` and `npm test` green, ports the pytest tests of the module it replaces to Rust (a checklist maps each test to its replacement), and ends with two checks:
- **Parity:** `bench/parity.py check` passes, against Python before step 2 and against `netsim-rs` for every command it already has.
- **Benchmark:** its number, compared with the stored baseline. A regression above 10% fails. This gate runs on the developer's machine (`bench/compare.py`, numbers pasted in the pull request), not on CI's shared runners, which vary by 20–30%. CI runs parity, `criterion` as information, and a coarse relative check: `netsim-rs` at least 5× Python's Frames/s, in the same job. After step 7, that becomes fixed minimums at half the local numbers (done: `compare.py floor`, 175,000 Frames/s).

Python stays the shipped `netsim` until step 6.

| # | Step | Benchmark | Done when |
|---|---|---|---|
| 0 | **ADR 0004** and docs (done): supersedes ADR 0001's choice of Python, amends ADR 0003, the crate policy; CLAUDE.md, `docs/development.md`, the Trace's order (`docs/design/trace.md`). Also an **openEaC issue** describing what step 6 needs there ([openEaC#51](https://github.com/kylke/openEaC/issues/51)), and **the Rust API** in `docs/design/library-api.md`, mirroring today's calls one for one. | — | Reviewed; openEaC has answered the issue |
| 1 | **Harness** (done): parity's 5 new cases (GUI, `run`/`--save`, two ECUs under test, an ECU that stops reading, attaching to a running ECU); `bench/load.py` as a black box, with the `target` scenario and `capacity`; `bench/baseline.json` (Python) and `bench/compare.py`; parity in CI; [PORTING.md](PORTING.md), the checklist of the 154 tests. The toolchain and `cargo-deny` moved to step 2, which creates the workspace they act on. | `bench/compare.py record` (the table in section 2) | 18 cases pass, also with every core busy; CI runs them |
| 2 | **The workspace and `netsim-core`'s protocol and codec** (done; see below): `rust/Cargo.toml`, edition 2021, with `rust-version` at the Rust of Fedora 44's `cargo` (1.100 today; openEaC's container uses Fedora's `cargo`, not rustup, so `rust-toolchain.toml` would not apply there); `cargo-deny` and its CI job; COBS, records, layouts, `decode`/`encode`/`physical`/`raw`, and the `signal_bits` rule, checked against openEaC's `network.star` as today. | `criterion`: decode 8 Signals < 0.2 µs, COBS + parse < 0.1 µs | Unit tests ported from `test_bus_channel` and `test_codec` (PORTING.md) |
| 3 | **Networks, manifests, Simulation files** (`starlark` 0.14.2, serde), then **`netsim-rs show`** (done; see below). | `hyperfine`: `show` of a 1000-Frame network ≤ its evaluation time (Python: 5.0 s) | `show-*` parity cases pass |
| 4 | **The Simulation**: channel client, router per bus with batching writer, Rest of Bus, watcher, ECU processes, events; then **`trace`, `rest-of-bus`, `run`** (done; see below). | `bench/load.py` against `netsim-rs`: Q1 target (jitter, lag, CPU) | All CLI parity cases pass; load scenarios meet the target |
| 5 | **The GUI server** (axum, SSE, the Workspace history), the front end embedded; then **`netsim-rs gui`** (done; see below). | Load scenario with a browser client attached: same target | GUI parity cases pass; `npm test` unchanged |
| 6 | **Switch-over.** Rename `netsim-rs` to `netsim`; port openEaC's Black-box Tests to Rust on `netsim-core` (one openEaC change, then move its `tools/netsim` pin); release binaries from CI for Linux x86_64 and aarch64 (netsim's side done; see below). | Full suite, against the baseline | openEaC's tests green on the new pin |
| 7 | **Remove Python**: `src/netsim/`, `pyproject.toml`, the pytest suite, and the parity check, its exact-output cases ported to Rust. Update `docs/` and `docs/design/library-api.md` for the Rust API (done; see below). | `compare.py` re-baselined on the Rust netsim | Docs describe only the Rust netsim |

### Step 2, measured

`cargo bench --bench codec` (criterion), against the Python per-call costs of section 2:

| | Python | Rust | |
|---|---|---|---|
| decode 8 Signals | 29.6 µs | 38 ns (17 ns without allocating) | ~780× |
| encode 8 Signals | 19.5 µs | 143 ns | ~135× |
| COBS + parse a frame record | 5.8 µs | 27 ns | ~215× |
| frame record + COBS | 4.4 µs | 35 ns | ~125× |

Parity at this step is unit-level, since there is no `netsim-rs` command yet:
- the spec's test vectors, read from `spec/bus-channel.md`;
- 818 Signals of random layouts whose bits, decoding, encoding, physical values (floats bit for bit) and raw values (with the error messages) must match the Python codec's (`bench/codec_vectors.py`).

The black-box parity check still passes on Python.

Found on the way:
- **Raw values are `i128`:** an unsigned 64-bit Signal goes beyond `i64`.
- **Python's `round()` rounds half to even:** the Rust codec does the same.
- **Integer arithmetic stays integer, as in Python:** an integer factor and offset give an integer physical value.
- **The Python codec wraps a Motorola Signal that goes before the first byte to the last byte.** `network.star` refuses such Signals, so this never happens in a real network, and the Rust codec refuses them when it makes the Signal.
- **The crate check found 11 crates younger than two weeks** in criterion's dependency tree. `check_crates.py --fix` moved them back.

### Step 3, measured

`show` of a synthetic network (`bench/synthetic.py`: 10 ECUs, 8 Signals per Frame), best of 5 runs, the whole process:

| Frames | Python | `netsim-rs` | of which evaluating `network.star` |
|---|---|---|---|
| 200 | 1.18 s | 0.16 s | |
| 1000 | 5.7 s | 0.72 s (JSON: 0.84 s) | 0.57 s |
| openEaC's Body | 77 ms | 8 ms | |

The target was "at most the evaluation time". The Python netsim spent 1.2 s evaluating 1000 Frames, and `netsim-rs show` does everything in 0.72 s. Its own evaluation, by the `starlark` crate, is 0.57 s, so reading the value, typing it and writing the text add about a quarter on top. That cost is spent once per load, and the GUI will reload only when a file changes.

Parity:
- the `show-*` cases and `errors` pass against `netsim-rs`, and CI runs them;
- `trace`, `rest-of-bus` and `run` already read and check their Simulation (ECU Manifests, Simulation file, network) with the Python netsim's messages, then say that running one is not in `netsim-rs` yet.

Found on the way:
- **The engine's own messages differ from starlark-pyo3's.** The Python netsim's `starlark-pyo3` bundles another release of starlark-rust than openEaC's Config Generator, which uses the `starlark` crate 0.14.2. A parse error then reads "unexpected new line, expected expression" in `netsim-rs` instead of the longer list Python prints. `netsim-rs` now says what the Config Generator says, which is the point of adr/0001. No parity case depends on it.
- **A `load()` of a missing file** reads "…/nowhere.star: No such file or directory" instead of Python's "FileNotFoundError: [Errno 2] …".
- **`load` without a value used to convert every top-level value just to find the network,** a large `FRAMES` list included. Looking at the Starlark dict's keys first saved 150 ms on 1000 Frames.
- **Step 3's crates (`starlark`, `clap`) bring 165 more.** 9 were younger than two weeks, and `check_crates.py --fix` moved them back. Three are marked unmaintained by RustSec: `derivative`, `paste` and `fxhash`. They come with openEaC's engine, at openEaC's version, so `deny.toml` ignores these three advisories by ID, each with its reason. A vulnerability in them would still fail.

### Step 4, measured

`bench/load.py` against `netsim-rs` (`rest-of-bus --format jsonl`, 10 s each, this machine, 8 cores), with the Q1 target in the last row:

| | CPU | rx Frames/s | tx Frames/s | Trace lag p99 | Rest of Bus period error p99 |
|---|---|---|---|---|---|
| small | 5% | 400 / 400 | 400 / 400 | 1.6 ms | 0.18 ms |
| medium | 8% | 2000 / 2000 | 2000 / 2000 | 1.9 ms | 0.14 ms |
| large | 32% | 4001 / 4000 | 2000 / 2000 | 1.8 ms | 0.27 ms |
| **target**: 4 buses of 1 Mbit/s, 8 ECUs under test | **68–77%** | 16001 / 16000 | 16000 / 16000 | **3.1–3.9 ms** | **0.34–0.44 ms** |
| the Q1 target | < 100% | | | < 10 ms | < 1 ms |
| Python, target (same harness) | 111% | 9366 / 16000 | 3634 / 16000 | 5.3 s | 446 ms |

Flat out (`capacity`, a 200-Frame network): **446,000 Frames/s** traced, against 2,187 for Python on the same run of `bench/compare.py relative`, which is **206×** (the CI check asks for 5×). The GUI's half of Q1 (a browser attached, lag < 60 ms) is step 5's.

Parity: the 17 CLI cases pass against `netsim-rs` (all but `gui`), three runs in a row, and CI runs them. 57 more pytest tests are ported (98 of 123 in all; the 25 left are the GUI server's), the Door's end-to-end tests among them, run here against openEaC's Door in QEMU.

Found on the way:
- **The harness measured itself.** At 32,000 lines/s, `bench/load.py` parsed each JSON line as it came, and Python's garbage collector, over the hundreds of thousands of entries it kept, paused the reader for hundreds of milliseconds. Its Trace lag p99 then read 360–390 ms whatever netsim did: split into ECU write to netsim read (p99 0.4 ms) and netsim read to the harness (p99 15 ms, mostly the harness), the lag was the harness's. It now keeps raw lines, parses them once the run is over, and turns the garbage collector off while it measures. Python's numbers with the new harness (the last row above) fail the target as before.
- **A slow reader of the output must not slow the bus.** The Python netsim's printer was a listener: when stdout could not take more, the Simulation waited, and so did the Rest of Bus. `netsim-rs` prints through `subscribe`, as the GUI will: past about 65,000 waiting events, Trace lines are lost and a note says how many (`docs/user/cli.md`). Under the target, nothing is lost.
- **Where the CPU went**, by thread, before the fixes below: the printer 50%, the writers 26%, the channel readers 19%, the Rest of Bus 14%. Then:
  - the printer wakes up every millisecond and writes all that waits in one go, instead of one write and one wake-up per line;
  - JSON strings with nothing to escape are copied whole, and floats are written without a temporary `String` (whole floats, the usual physical value, without Grisu at all);
  - the Rest of Bus finds each Signal's value by a slot computed at start, instead of hashing its name for every Frame it sends;
  - the subscriber list is copy-on-write: an event clones one `Arc` instead of a `Vec`.
  Together: from 108% to 68–77% of a core on `target`, and the Rest of Bus's period error p99 from 0.5–1.03 ms to 0.35 ms.
- **The writer batches.** It writes everything waiting for its ECU, up to 64 Frames, in one `write`. An ECU that does not read then fills its socket's buffer later than with Python's one `sendall` per Frame, so `test_an_ecu_that_does_not_read_delays_only_itself` sends 30,000 Frames instead of 3000 before the "not reading" note.

### Step 5, measured

`bench/load.py target --front-end gui` (a browser client attached through `/api/events`, 10 s, this machine, 8 cores):

| | CPU | rx Frames/s | tx Frames/s | Trace lag p50 | Trace lag p99 | Rest of Bus period error p99 |
|---|---|---|---|---|---|---|
| `netsim-rs gui` | **34–38%** | 16011–16062 / 16000 | 16000–16048 / 16000 | 28 ms | **53 ms** | **0.41–0.42 ms** |
| the Q1 target | < 100% | | | | < 60 ms | < 1 ms |
| Python `netsim gui` (same harness) | 107% | 15937 / 16000 | 1603 / 16000 | 179 ms | 664 ms | 446 ms |

The lag is the 50 ms batching of ADR 0003, by design: an event waits up to 50 ms for its batch. The GUI costs half of what the command line does (68–77%), since nothing is printed.

Parity: all 18 cases pass against `netsim-rs`, three runs in a row, and CI runs them. The 25 tests of `test_gui_server.py` are ported (123 of 123 in all): 23 are unit tests of the binary (`rust/netsim/src/gui/tests.rs`, since they need its modules), and the 2 that run `netsim-rs` itself are in `rust/netsim/tests/cli.rs`. `npm test` is unchanged: the front end did not change.

Found on the way:
- **A streaming body needs a trait off the allowed list.** `Body::from_stream` takes a `Stream`, a trait of `futures-core`. axum already brings that crate (and `futures-util`) as dependencies of its own, but implementing the trait needs it as a direct dependency, so `futures-core` joined the allowed list. Each event stream runs on a thread of its own, as in Python, and writes into a tokio channel that the body reads.
- **The Workspace's last `state` comes after the Simulation's last events.** Its runner unsubscribes from the Simulation and waits for its forwarder before it says the Simulation stopped, or the parity case's event order would differ.
- **`start()` must not join the previous run's thread while it holds the Workspace's lock:** that thread takes the lock on its way out. It finishes on its own.
- **axum and tokio bring 28 crates.** 3 were younger than two weeks (`bytes`, `hyper`, `pin-project-lite`), and `check_crates.py --fix` moved them back. All are MIT or Apache-2.0.
- **The front end is embedded from `src/netsim/gui/static/`,** where `npm run build` writes it, not from `gui/dist` as planned. A `build.rs` of 40 lines does what `include_dir` would have, so that crate is off the list.
- **Not done: Q14's "no needless network reloads".** The preview is made again after each edit, as in Python. With `show` of 1000 Frames at 0.72 s, an edit of a large network's setup still waits that long.

### Step 6, netsim's side

- **`netsim-rs` is `netsim`:** the binary takes its package's name, and the docs install it (`cargo install --locked --path rust/netsim`, or a release binary). The Python netsim stays, unchanged but for bug fixes, as the parity reference until step 7.
- **openEaC's Black-box Tests are ported** in `examples/openeac-blackbox/`: a crate laid out as openEaC's `testbed/blackbox/` will be, in openEaC's `rustfmt` style, with its own lock (only crates of `rust/Cargo.lock`, at the same versions: `check_crates.py` checks it). Against openEaC's Door (its Host Run), its 11 tests pass, as the 11 pytest tests do, four runs in a row. CI formats, lints and builds it; nothing there runs the Door.
- **The API gained what the port needed:** `BusChannel::send_raw`, for the test that writes a record one byte short (Python's `channel.sock.sendall`), and `RestOfBus::new` taking an ECU's channels as they are (`door.channels()`, through `IntoFrameSink`), as the porting example of `docs/design/library-api.md` already showed.
- **Release binaries:** `.github/workflows/release.yml` builds `netsim` for x86_64 and aarch64 (cross-compiled, then run under QEMU's user mode), the front end embedded, and publishes them as a GitHub release for a tag `vX.Y.Z` that matches the workspace's version (now 0.1.0, the Python package's). It runs on pull requests that change it, without publishing.
- **The full suite against the baseline** (`bench/compare.py check`, this machine): no regression; `target` meets Q1 through the command line (72% CPU, lag p99 3.2 ms) and through the GUI (33%, 52 ms); capacity 351,000–412,000 Frames/s against Python's 2,015.

**Left to openEaC** (openEaC#51; netsim never edits it): copy `examples/openeac-blackbox/` to `testbed/blackbox/` with `path = "../../tools/netsim/rust/netsim-core"`, run it from ctest with `cargo test` instead of pytest, drop `starlark-pyo3` from its image, and move the `tools/netsim` pin to this step's merge. The step is done when openEaC's tests pass on that pin.

### Step 7, measured

- **The Python netsim is gone:** `src/netsim/`, the pytest suite, `pyproject.toml`, `uv.lock`, and `bench/codec_vectors.py` (its vectors stay, as `rust/netsim-core/tests/data/codec_vectors.json`). The docs describe only the Rust netsim; ADRs 0001, 0003 and 0004 say what changed.
- **The parity check went with it.** Its cases that compared exact output are now Rust tests (`rust/netsim/tests/outputs.rs`) against files recorded from the Python netsim: `show` of openEaC's networks, the Trace of edge cases, error messages. Its other cases were already covered by Rust tests; [PORTING.md](PORTING.md) maps each one.
- **The front end builds into `gui/dist/static/`**, where `rust/netsim/build.rs` embeds it from, instead of into the Python package.
- **`bench/` stays**, Python's standard library only, run against `rust/target/release/netsim` by default. `bench/baseline.json` is now the Rust netsim's, on this machine: `target` at 70% CPU and a lag p99 of 3.4 ms through the command line, 37% and 53 ms through the GUI; capacity 413,000 Frames/s. CI's relative check against Python became `compare.py floor`: at least 175,000 Frames/s, half of this machine's.

## Decisions

- **Q1. The target:** 4 full 1 Mbit/s buses, 8 ECUs under test with the GUI attached, Rest of Bus jitter p99 < 1 ms, Trace lag p99 < 10 ms (60 ms through the GUI, which sends events in 50 ms batches), under one core. Network load becomes "at most the evaluation time, and no reload unless a file changed".
- **Q2. Parity:** exact goldens for behavior; tolerances only for timing.
- **Q3. Python fixes:** dropped, since that code goes. The measured Python numbers stay as the baseline.
- **Q4, Q11. openEaC:** it uses `netsim-core` through the submodule; its tests move to Rust.
- **Q5. Starlark:** the `starlark` crate at openEaC's version.
- **Q6. Approach:** B, a full rewrite, with Python kept until parity.
- **Q7. Concurrency and the GUI server:** threads in the core; the GUI server in Rust on axum.
- **Q8. The API:** the library API moves to Rust.
- **Q9. Where tooling lives:** benchmarks in `bench/`, `criterion` for the core, `hyperfine` for the commands.
- **Q10. Crates:** the crate policy above.
- **Q12. Parity check:** black box.
- **Q13. Switch-over:** command by command.
- **Q14. Deliberate changes:** batched writers, an embedded front end, no needless network reloads.
- **Q15. ADR 0004:** written in step 0.
- **Q16. Branches:** `docs-restructure` merged through its pull request first. Then this plan, `bench/` and ADR 0004, then one branch and pull request per step.
- **Q17. openEaC:** netsim never edits it. An issue there describes the plan and what step 6 needs (Black-box Tests in Rust, no `starlark-pyo3` in its image, CMake wiring, the pin); openEaC's people make those changes. openEaC answered: the submodule for now (releases later), and separate Cargo workspaces.
- **Q18. The Rust API:** mirrors today's library API one for one (Rust naming, `Result`, `Duration` timeouts), documented before step 2.
- **Q19. The Trace's order:** each source in its own order; between sources, the order netsim handled them, not reproducible. Parity with several ECUs under test compares each source on its own.
- **Q20. Python bugs found while porting:** fixed in Python first with a test, only that golden re-recorded, the reason in the commit.
- **Q21. The front end:** embedded when it is built at build time (`src/netsim/gui/static/`, by `build.rs`; `gui/dist/static/` since step 7); the "not built" page stays for other builds. This replaces part of Q14.
- **Q22. Where performance is judged:** the 10% gate and the Q1 target on the developer's machine, numbers in each pull request; CI runs a coarse relative check against Python.
- **Q23. Toolchain:** edition 2021, the Rust of openEaC's Fedora 44 container, Linux x86_64 and aarch64 (WSL 2 included), `cargo install` or release binaries, SPDX headers in Rust files.
- **Q24. The pytest tests:** each step ports its module's tests to Rust. The pytest files go in step 7, once every test has a counterpart or a parity case.
