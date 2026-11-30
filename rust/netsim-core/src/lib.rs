// SPDX-License-Identifier: Apache-2.0
//! The Network Simulator's core (adr/0004): the library that the `netsim`
//! binary and openEaC's Black-box Tests use. Its API mirrors the Python
//! library's, call for call (`docs/design/library-api.md`, "The Rust API").
//!
//! - [`channel`]: the Bus Channel protocol (`spec/bus-channel.md`): COBS and records.
//! - [`network`]: the network model's Frames and Signals.
//! - [`codec`]: Signal values in Frame data, and their physical values.
//!
//! Being ported, step by step (`PERF_REWRITE_PLAN.md`): networks from their
//! Starlark files, ECU Manifests and Simulation files come in step 3; the
//! Bus Channel client, the Simulation and the Rest of Bus in step 4.

pub mod channel;
pub mod codec;
pub mod network;
mod pyfmt;
