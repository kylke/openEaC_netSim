// SPDX-License-Identifier: Apache-2.0
//! What a Simulation says about itself and its ECUs under test.

use std::path::PathBuf;

/// The state of a Simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimState {
    Stopped,
    Starting,
    Running,
    Stopping,
}

impl SimState {
    pub fn name(self) -> &'static str {
        match self {
            SimState::Stopped => "stopped",
            SimState::Starting => "starting",
            SimState::Running => "running",
            SimState::Stopping => "stopping",
        }
    }
}

/// The state of an ECU under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EcuState {
    Stopped,
    Starting,
    Running,
    /// Its step pipes closed.
    Closed,
    /// Its command ended.
    Exited,
    /// It could not start, or speaks an unknown version of the step protocol.
    Failed,
}

impl EcuState {
    pub fn name(self) -> &'static str {
        match self {
            EcuState::Stopped => "stopped",
            EcuState::Starting => "starting",
            EcuState::Running => "running",
            EcuState::Closed => "closed",
            EcuState::Exited => "exited",
            EcuState::Failed => "failed",
        }
    }
}

/// Why an ECU under test failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// It could not be started or reached.
    Start,
    /// It speaks a version of the step protocol netsim does not know.
    Protocol,
}

impl Failure {
    pub fn name(self) -> &'static str {
        match self {
            Failure::Start => "start",
            Failure::Protocol => "protocol",
        }
    }
}

/// Who sends an ECU under test's Frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramesSentBy {
    Ecu,
    RestOfBus,
}

impl FramesSentBy {
    pub fn name(self) -> &'static str {
        match self {
            FramesSentBy::Ecu => "ecu",
            FramesSentBy::RestOfBus => "rest_of_bus",
        }
    }
}

/// An ECU under test, as events and `info()` show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcuInfo {
    pub application: String,
    pub ecu: String,
    /// Absolute.
    pub manifest: PathBuf,
    pub attach: bool,
    /// Its buses, in the manifest's order.
    pub buses: Vec<String>,
    pub state: EcuState,
    pub reason: Option<String>,
    pub failure: Option<Failure>,
    pub frames_sent_by: Option<FramesSentBy>,
    /// It ran, then ended while the Simulation ran.
    pub ended_mid_run: bool,
}

/// A Simulation, as `info()` shows it.
#[derive(Debug, Clone)]
pub struct SimulationInfo {
    pub state: SimState,
    pub network_name: String,
    pub contributors: Vec<String>,
    pub buses: Vec<String>,
    pub rest_of_bus: bool,
    pub ecus: Vec<EcuInfo>,
}
