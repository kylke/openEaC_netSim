// SPDX-License-Identifier: Apache-2.0
//! The Network Simulator's core (adr/0004): the library that the `netsim`
//! binary and openEaC's Black-box Tests use. Its API mirrors the Python
//! library's, call for call (`docs/design/library-api.md`, "The Rust API").
//!
//! - [`channel`]: the Bus Channel protocol (`spec/bus-channel.md`): COBS and records.
//! - [`network`]: networks, read from their Starlark file; [`value`]: their plain data.
//! - [`codec`]: Signal values in Frame data, and their physical values.
//! - [`show`]: a network as text or JSON.
//! - [`manifest`]: ECU Manifests; [`simulation`]: Simulation files.
//! - [`paths`]: paths as the Python netsim handles them.
//!
//! Being ported, step by step (`PERF_REWRITE_PLAN.md`): the Bus Channel
//! client, the Simulation and the Rest of Bus come in step 4.

pub mod channel;
pub mod codec;
mod eval;
pub mod manifest;
pub mod network;
pub mod paths;
mod pyfmt;
pub mod show;
pub mod simulation;
pub mod value;
