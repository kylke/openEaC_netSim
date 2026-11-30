// SPDX-License-Identifier: Apache-2.0
//! `netsim gui` (adr/0003): a front end of the Simulation, like the command
//! line. The Workspace holds what the GUI edits and runs; the server turns
//! HTTP requests into calls on it, and its events into a stream per browser.

pub mod server;
pub mod workspace;

#[cfg(test)]
mod tests;
