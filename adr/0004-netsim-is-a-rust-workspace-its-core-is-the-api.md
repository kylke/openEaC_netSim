<!-- SPDX-License-Identifier: Apache-2.0 -->

---
status: accepted; amended by 0006 (a crate for SIL Kit, and `libloading`) and by 0007 (one clock's thread, in place of the reader and writer threads)
---

# netsim is a Rust workspace, and its core is the API

ADR 0001 chose Python because the code netsim started from was Python, and it set aside Rust as "a rewrite of working, tested code before its interfaces have settled". The interfaces have settled since: the docs describe netsim precisely enough to rewrite it from them (`docs/design/`), and its formats are specified (`spec/`). Python has also become the limit. Measured ([below](#measured)), netsim keeps up with one full 500 kbit/s bus at one core's worth of CPU. Past that, it falls behind without bound: with four ECUs under test on a 1 Mbit/s bus, the Rest of Bus sends 280 of its 2000 Frames per second, and the Trace runs seconds late. That is a wrong simulation, not a slow one. Each traced Frame costs about 80 µs of Python, and the GIL keeps every thread on one core.

## Decisions

- **netsim is rewritten in Rust**, as a Cargo workspace in `rust/`:
  - `netsim-core` is a library holding the Bus Channel protocol, the codec, networks, ECU Manifests and Simulation files, the Simulation, the Rest of Bus and the Trace;
  - `netsim` is the binary: the command line (clap) and the GUI's server (axum).
- **`netsim-core`'s public API is netsim's API.** It replaces the Python library API (`docs/design/library-api.md`). openEaC's Black-box Tests move to Rust and use it through the `tools/netsim` submodule; the submodule's commit stays the pin.
- **ADR 0001 holds for everything but the language.** Networks are still evaluated from their file's path, with starlark-rust: the `starlark` crate, at the version of openEaC's Config Generator (its `generator/Cargo.lock`), which a test checks. `network.star` is still never copied; `signal_bits` stays the one exception, checked against the original.
- **The core runs on threads, not async.** Each Bus Channel gets a reader thread, each bus a writer thread that writes in batches, and the Rest of Bus and the watcher get one thread each. They pass messages over `crossbeam-channel`, and front ends are fed through bounded channels, so a slow front end never slows a bus. tokio runs only behind axum, in the binary.
- **ADR 0003 holds, with its server in Rust.** `netsim gui` keeps the same HTTP API, Server-Sent Events, history, `127.0.0.1` binding, Host and Origin checks, and token. The React front end does not change. The binary embeds the built front end when it exists at build time (Vite writes it to `src/netsim/gui/static/`; a `build.rs` without dependencies embeds it, in place of `include_dir`); release binaries always contain it.
- **Crate policy**, replacing "no dependency besides `starlark-pyo3`":
  - Exact versions in `Cargo.lock`, each at least two weeks old when added: a release taken over by an attacker is usually found and yanked within days.
  - One exception (amended 2026-12-17): a version that fixes a RustSec advisory, or replaces a yanked version, may be taken before it is two weeks old, since `cargo-deny` refuses the old one and the age check the new one. It is listed in `check_crates.py`'s `EXCEPTIONS`, with the advisory or the yanked version, and named in the pull request; the entry goes once the version is two weeks old.
  - `cargo-deny` in CI, for licenses and advisories.
  - A short allowed list: `starlark`, `serde`, `serde_json`, `crossbeam-channel`, `clap`, `axum`, `tokio`, `futures-core` (the `Stream` trait of the event stream's body, added in step 5), `regex` (for `wait_console`'s patterns), `libloading` (to load SIL Kit's library, added by [ADR 0006](0006-outside-tools-join-buses-through-outside-connections.md)), and `criterion` (for development only).
  - Adding a crate to the list is a reviewed change.
- **The switch is made command by command, judged by a black-box parity check.** `bench/parity.py` drives the `netsim` command with fake ECU sides and compares its output with golden files recorded from the Python netsim. The Rust binary is built as `netsim-rs` until it passes every case. It then becomes `netsim`, and the Python package is deleted. (Done: the switch in step 6, the deletion in step 7. The parity check went with it; its exact-output cases live on as `rust/netsim/tests/outputs.rs`, against files first recorded from the Python netsim.)

## Measured

At the rewrite (8 cores; fake ECUs sending at a fixed rate, 8-byte Frames of eight Signals, 10 s each). The target: four full 1 Mbit/s buses with eight ECUs under test, under one core of CPU.

| Four full 1 Mbit/s buses, 8 ECUs under test | Python | Rust | Target |
|---|---|---|---|
| CPU | 111% | 68–77% | < 100% |
| Frames of the ECUs under test, per second | 9366 of 16000 | 16000 of 16000 | all |
| Frames of the Rest of Bus, per second | 3634 of 16000 | 16000 of 16000 | all |
| How late the Trace is (99th percentile) | 5.3 s | 3.1–3.9 ms | < 10 ms |
| Error of the Rest of Bus's periods (99th percentile) | 446 ms | 0.34–0.44 ms | < 1 ms |
| Capacity, a network of 200 Frames | 2,187 Frames/s | 446,000 Frames/s | |

## Considered Options

- **A Rust core behind PyO3 and maturin, keeping the Python API.** This would have kept openEaC's Black-box Tests in Python. But it means two languages and two build systems for good, a GIL boundary at every event, and wheels to build per platform for openEaC's image. Event conversion and the Python GUI server would also cap the speedup. Once openEaC agreed to move its tests, nothing required the Python API any more.
- **Fixing the Python.** Precomputed Signal layouts, batched writers and JSON encoded once would gain perhaps 2–3×, still on one core. The target (four full 1 Mbit/s buses, eight ECUs under test) is far beyond that.
- **Async throughout (tokio in the core).** For tens of channels, threads are enough, they match the documented design, and their timing is easier to reason about.

## Consequences

- netsim needs a Rust toolchain to build (edition 2021, at least the Rust that openEaC's Fedora container ships, pinned in `rust-toolchain.toml`) and no Python to run. It installs with `cargo install --path rust/netsim`, or from release binaries for Linux x86_64 and aarch64.
- openEaC changes once, at the switch: its Black-box Tests in Rust, its dev image without `starlark-pyo3`, and its `tools/netsim` pin. netsim does not edit openEaC.
- Until the switch, both implementations live here. The Python one is the shipped `netsim`, and its rules (CLAUDE.md) apply to it. A Python bug found while porting is fixed in Python first, with a test, and only that golden case is re-recorded.
- Performance is judged on the machine where the target was set: `bench/compare.py`, run before merging each step, with its numbers in the pull request. CI checks parity, and runs a coarse relative check (`netsim-rs` against Python, in the same job). Since step 7 there is no Python netsim to compare with: CI checks capacity against a fixed floor instead (`compare.py floor`).
