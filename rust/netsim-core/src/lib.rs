// SPDX-License-Identifier: Apache-2.0
//! The Network Simulator's core (adr/0004): the library that the `netsim`
//! binary and openEaC's Black-box Tests use. Its API mirrors the Python
//! library's, call for call (`docs/design/library-api.md`, "The Rust API").
//!
//! - [`channel`]: the Bus Channel protocol (`spec/bus-channel.md`) and its client.
//! - [`step`]: the step protocol (`spec/step-protocol.md`) and netsim's end of its pipes.
//! - [`network`]: networks, read from their Starlark file; [`value`]: their plain data.
//! - [`codec`]: Signal values in Frame data, and their physical values.
//! - [`show`]: a network as text or JSON.
//! - [`manifest`]: ECU Manifests; [`simulation`]: Simulation files.
//! - [`paths`]: paths as the Python netsim handles them.
//!
//! - [`connection`]: outside connections, which share a Simulation's buses (adr/0006).
//! - [`ecu`]: running an ECU Application; [`rest_of_bus`]: playing the other ECUs.
//! - [`simulation`]: the Simulation, every front end's one core; [`trace`]: its entries.

pub mod channel;
pub mod codec;
pub mod connection;
pub mod ecu;
mod eval;
pub mod manifest;
pub mod network;
pub mod paths;
mod pyfmt;
pub mod rest_of_bus;
pub mod show;
pub mod simulation;
pub mod step;
mod sys;
pub mod trace;
pub mod value;
