// SPDX-License-Identifier: Apache-2.0
//! What a Simulation is made of, and whether its parts fit each other.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{Simulation, SimulationError, SimulationTime};
use crate::connection::{ConnectionKind, SetupConnection};
use crate::manifest::{self, EcuManifest};
use crate::network::{self, Network};
use crate::paths::abspath;

/// An ECU under test of a Simulation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupEcu {
    /// The absolute path of its ECU Manifest.
    pub manifest: PathBuf,
    /// Connect to it already running, instead of starting its command.
    pub attach: bool,
}

impl SetupEcu {
    pub fn new(manifest: impl AsRef<Path>, attach: bool) -> SetupEcu {
        SetupEcu {
            manifest: abspath(manifest.as_ref()),
            attach,
        }
    }
}

/// What a Simulation is made of, as a Simulation file saves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimulationSetup {
    pub ecus: Vec<SetupEcu>,
    /// Absolute; `None`: the ECU Manifests' network.
    pub network_file: Option<PathBuf>,
    pub network_value: Option<String>,
    pub rest_of_bus: bool,
    pub connections: Vec<SetupConnection>,
}

/// An outside connection with its kind.
type Connected = (Arc<dyn ConnectionKind>, SetupConnection);

/// What a Simulation is made of, read and checked against each other.
#[derive(Debug, Clone)]
pub struct CheckedSetup {
    pub network: Network,
    /// With whether each is attached to, in the setup's order.
    pub ecus: Vec<(EcuManifest, bool)>,
    pub rest_of_bus: bool,
    pub connections: Vec<SetupConnection>,
}

impl CheckedSetup {
    /// Whether it can run with these kinds of outside connections; the error
    /// says why not.
    pub fn check_kinds(&self, kinds: &[Arc<dyn ConnectionKind>]) -> Result<(), SimulationError> {
        self.connect(kinds).map(|_| ())
    }

    /// Its outside connection with its kind, which has checked it.
    fn connect(&self, kinds: &[Arc<dyn ConnectionKind>]) -> Result<Option<Connected>, SimulationError> {
        let mut connections = Vec::new();
        for (i, c) in self.connections.iter().enumerate() {
            let fail = |text: String| SimulationError::Setup(format!("connections[{i}]: {text}"));
            let kind = kinds
                .iter()
                .find(|k| k.name() == c.kind)
                .ok_or_else(|| fail(format!("this netsim has no outside connection of kind `{}`", c.kind)))?;
            kind.check(c).map_err(fail)?;
            connections.push((kind.clone(), c.clone()));
        }
        if connections.len() > 1 {
            let text = "connections[1]: there can be only one: the Simulation follows its clock";
            return Err(SimulationError::Setup(text.into()));
        }
        Ok(connections.pop())
    }
}

impl SimulationSetup {
    pub fn new(ecus: Vec<SetupEcu>) -> SimulationSetup {
        SimulationSetup {
            ecus,
            network_file: None,
            network_value: None,
            rest_of_bus: true,
            connections: Vec::new(),
        }
    }

    pub fn with_network(mut self, file: impl AsRef<Path>, value: Option<&str>) -> SimulationSetup {
        self.network_file = Some(abspath(file.as_ref()));
        self.network_value = value.map(str::to_string);
        self
    }

    /// Loads the manifests and the network, checks them against each other,
    /// and makes the Simulation (stopped), which runs as fast as the computer can
    /// (adr/0007). It has no outside connections: [`create_with`](Self::create_with)
    /// makes one that does.
    pub fn create(&self, connect_timeout: std::time::Duration) -> Result<Simulation, SimulationError> {
        self.create_with(connect_timeout, SimulationTime::default(), &[])
    }

    /// As `create`, with how simulation time goes and the kinds of outside
    /// connections it may use.
    pub fn create_with(
        &self,
        connect_timeout: std::time::Duration,
        time: SimulationTime,
        kinds: &[Arc<dyn ConnectionKind>],
    ) -> Result<Simulation, SimulationError> {
        let checked = self.check()?;
        let connection = checked.connect(kinds)?;
        Simulation::with_connection(
            checked.network,
            checked.ecus,
            checked.rest_of_bus,
            connect_timeout,
            time,
            connection,
        )
    }

    /// Loads the manifests and the network and checks them, and the outside
    /// connections, against each other; [`CheckedSetup::check_kinds`] checks the
    /// rest of these.
    pub fn check(&self) -> Result<CheckedSetup, SimulationError> {
        if self.ecus.is_empty() && self.connections.is_empty() {
            return Err(SimulationError::Setup(
                "a Simulation needs at least one ECU under test, or an outside connection".into(),
            ));
        }
        let manifests = self
            .ecus
            .iter()
            .map(|e| manifest::load(&e.manifest))
            .collect::<Result<Vec<_>, _>>()?;
        let (file, value) = match &self.network_file {
            Some(f) => (f.clone(), self.network_value.clone()),
            None => {
                let mut named: Vec<(PathBuf, Option<String>)> = Vec::new();
                for m in &manifests {
                    if let Some(f) = &m.network_file {
                        let pair = (f.clone(), m.network_value.clone());
                        if !named.contains(&pair) {
                            named.push(pair);
                        }
                    }
                }
                match named.len() {
                    0 => {
                        return Err(SimulationError::Setup(
                            "no network: give one, or ECU Manifests that name one".into(),
                        ))
                    }
                    1 => named.remove(0),
                    _ => {
                        let mut names: Vec<String> = named
                            .iter()
                            .map(|(f, v)| {
                                let base = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                match v {
                                    Some(v) => format!("{base} {v}"),
                                    None => base,
                                }
                            })
                            .collect();
                        names.sort();
                        return Err(SimulationError::Setup(format!(
                            "the ECU Manifests name different networks ({}): give the Simulation's",
                            names.join(", ")
                        )));
                    }
                }
            }
        };
        let network = network::load(&file, value.as_deref()).map_err(SimulationError::Network)?;
        for (label, names) in [
            ("ECU", manifests.iter().map(|m| m.ecu.as_str()).collect::<Vec<_>>()),
            ("ECU Application", manifests.iter().map(|m| m.application.as_str()).collect()),
        ] {
            let mut twice: Vec<&str> = names
                .iter()
                .copied()
                .filter(|n| names.iter().filter(|m| *m == n).count() > 1)
                .collect();
            twice.sort();
            twice.dedup();
            if !twice.is_empty() {
                let quoted: Vec<String> = twice.iter().map(|n| format!("`{n}`")).collect();
                return Err(SimulationError::Setup(format!("{label} {} is under test twice", quoted.join(", "))));
            }
        }
        for m in &manifests {
            m.check(&network)?;
        }
        let under_test: Vec<&str> = manifests.iter().map(|m| m.ecu.as_str()).collect();
        check_connections(&self.connections, &network, &under_test).map_err(SimulationError::Setup)?;
        Ok(CheckedSetup {
            network,
            ecus: manifests.into_iter().zip(&self.ecus).map(|(m, e)| (m, e.attach)).collect(),
            rest_of_bus: self.rest_of_bus,
            connections: self.connections.clone(),
        })
    }
}

/// Checks the outside connections against the network, the ECUs under test
/// and each other.
fn check_connections(connections: &[SetupConnection], network: &Network, under_test: &[&str]) -> Result<(), String> {
    let (mut shared, mut outside): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    for (i, c) in connections.iter().enumerate() {
        let fail = |text: String| Err(format!("connections[{i}]: {text}"));
        if c.buses.is_empty() {
            return fail("it shares no bus".into());
        }
        let mut names: Vec<&str> = Vec::new();
        for b in &c.buses {
            if let Err(text) = network.check_bus(&b.bus) {
                return fail(text);
            }
            // Twice, its Frames would come back in from outside.
            if shared.contains(&b.bus.as_str()) {
                return fail(format!("bus `{}` is shared twice", b.bus));
            }
            // Under one name outside, the two buses would be one.
            if names.contains(&b.outside_name()) {
                return fail(format!("two buses are shared under the name `{}`", b.outside_name()));
            }
            shared.push(&b.bus);
            names.push(b.outside_name());
        }
        for ecu in &c.ecus {
            if let Err(text) = network.check_ecu(ecu) {
                return fail(text);
            }
            if under_test.contains(&ecu.as_str()) {
                return fail(format!("ECU `{ecu}` is under test: it cannot be played outside too"));
            }
            if outside.contains(&ecu.as_str()) {
                return fail(format!("ECU `{ecu}` is played outside twice"));
            }
            outside.push(ecu);
        }
    }
    Ok(())
}
