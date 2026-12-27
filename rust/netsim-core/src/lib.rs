// SPDX-License-Identifier: Apache-2.0
//! The Network Simulator's core (adr/0004): the library that the `netsim`
//! binary and openEaC's Black-box Tests use (`docs/design/library-api.md`).
//!
//! - [`frame`]: a CAN frame.
//! - [`step`]: the step protocol (`spec/step-protocol.md`) and netsim's end of its pipes.
//! - [`network`]: networks, read from their Starlark file; [`value`]: their plain data.
//! - [`codec`]: Signal values in Frame data, and their physical values.
//! - [`show`]: a network as text or JSON.
//! - [`manifest`]: ECU Manifests.
//! - [`paths`]: paths, as netsim writes them in files and messages.
//! - [`connection`]: outside connections, which share a Simulation's buses (adr/0006).
//! - [`ecu`]: running an ECU Application; [`rest_of_bus`]: playing the other ECUs.
//! - [`simulation`]: the Simulation, every front end's one core, and Simulation files;
//!   [`trace`]: the entries of its Trace.

pub mod codec;
pub mod connection;
pub mod ecu;
mod eval;
pub mod frame;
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

/// The mutex's lock, whether or not a thread panicked while it held it.
pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
