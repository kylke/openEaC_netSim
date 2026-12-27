// SPDX-License-Identifier: Apache-2.0
//! Simulations (`docs/design/simulation.md`): what one is made of (`setup.rs`),
//! saved as a Simulation file (`file.rs`), and running it (`run.rs`).

use std::fmt;

use crate::manifest::ManifestError;
use crate::network::NetworkError;

mod file;
mod json;
mod run;
mod setup;

pub use file::FORMAT;
pub use run::{
    EcuInfo, EcuState, Event, Failure, FramesSentBy, Pace, SimState, Simulation, SimulationInfo, SimulationTime, Subscription, MAX_STEP,
    MIN_STEP,
};
pub use setup::{CheckedSetup, SetupEcu, SimulationSetup};

/// What stops a Simulation from being made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimulationError {
    /// A Simulation file that cannot be read, or a Simulation that cannot be made.
    Setup(String),
    Manifest(ManifestError),
    Network(NetworkError),
}

impl fmt::Display for SimulationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SimulationError::Setup(text) => f.write_str(text),
            SimulationError::Manifest(e) => e.fmt(f),
            SimulationError::Network(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SimulationError {}

impl From<ManifestError> for SimulationError {
    fn from(e: ManifestError) -> Self {
        SimulationError::Manifest(e)
    }
}
