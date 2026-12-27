<!-- SPDX-License-Identifier: Apache-2.0 -->

---
status: accepted; its choice of Python is superseded by 0004; since 0007 the spec copied from openEaC is the step protocol's (`spec/step-protocol.md`)
---

# Python, reading network files by path with starlark-rust

The Network Simulator is the Bus Side of openEaC's Bus Channels (openEaC adr/0008, adr/0010). It started from the Python code of openEaC's Black-box Tests, which loaded networks, encoded Signals, spoke the Bus Channel protocol, ran ECU Applications and played the Rest of Bus. That code was free of openEaC specifics and moved here; openEaC's Black-box Tests now use netsim, whose repository is openEaC's submodule `tools/netsim`, pinned at a commit. The network model is openEaC's `domains/communication/network.star`, pure Starlark that any reader evaluates (openEaC adr/0008, adr/0009). This tool is one such reader.

## Decisions

- **Python** (superseded by [ADR 0004](0004-netsim-is-a-rust-workspace-its-core-is-the-api.md): netsim is being rewritten in Rust; the rest of this ADR holds. The Rust netsim links the `starlark` crate at the Config Generator's version, so it evaluates networks with the very engine the Config Generator uses, error messages included). The code it started from is Python, and openEaC's Black-box Tests use pytest, so both projects share one language for bus-side code.
- **Networks are evaluated with starlark-rust, through `starlark-pyo3`**, the engine of openEaC's Config Generator. A network therefore gives the same value here as in the Config Generator: the same quirks (a shift result between 2^31 and 2^32 is negative) and errors at the same file and line. The version is openEaC's: its dev container pins it (`STARLARK_PYO3_VERSION` in `tools/container/Containerfile`), with the engine of its Config Generator, and `pyproject.toml` pins the same one (`tests/test_openeac_pins.py` checks it). The Rust netsim links the `starlark` crate at the version of openEaC's `generator/Cargo.lock` instead.
- **A network file is given by its path.** netsim takes the path of a network file (normally the OEM's Network Description, or a Network Extension when the OEM's file is incomplete) and evaluates it. The file `load()`s `network.star` itself, by a path relative to the file. netsim never copies `network.star`, never looks for it, and never exports the network to another format. It reads the value as dicts and lists, where every field is already at its default.
- **Unknown Network Languages are refused**: netsim knows language 1.
- **The Bus Channel spec stays openEaC's.** `spec/bus-channel.md` is a verbatim copy under a header, so that its test vectors always run here. A test fails when it differs from openEaC's copy.

## Considered Options

- **Rust, linking starlark-rust directly**: the same engine and a single binary, but a rewrite of working, tested code before its interfaces have settled.
- **Go, with starlark-go**: a different engine, which could give a different value or a different error for the same file. The model is only meant to be read one way.
- **Exporting networks to JSON or DBC**: already rejected by openEaC adr/0008. It would be a second format to keep in step with the Starlark one.
- **A copy of `network.star` here**: two models that would drift apart.

## Consequences

- The only model logic held here is `codec.signal_bits`, which places a Signal's bits in its Frame. It is a copy of `network.star`'s `signal_bits`, which netsim cannot call: it does not know where `network.star` is, and the value carries only data. `tests/test_codec.py` (now `signal_bits_is_network_stars` in `rust/netsim-core/tests/network.rs`) compares the two on openEaC's networks and on a grid of Signals built by `network.star`, so a change in openEaC fails a test instead of mis-encoding Frames. A cleaner path for later, in openEaC: let `network.star` put each Signal's bit positions in the value, and drop the copy.
- Tests that need the model find openEaC through `OPENEAC_DIR` (default `../openEaC`) and are skipped without it. The protocol tests run everywhere.
