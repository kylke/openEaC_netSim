// SPDX-License-Identifier: Apache-2.0
//! Simulations (`docs/design/simulation.md`): what one is made of, saved as a
//! Simulation file (`spec/simulation-file.md`), and running it ([`run`]).

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::Value as Json;

use crate::manifest::{self, read_object, unknown_keys, EcuManifest, ManifestError};
use crate::network::{self, Network, NetworkError};
use crate::paths::{abspath, normpath, relpath, share_only_the_root};

mod json;
mod run;

pub use run::{EcuInfo, EcuState, Event, Failure, FramesSentBy, SimState, Simulation, SimulationInfo, Subscription, Timing};

pub const FORMAT: &str = "netsim-simulation/1";
const KEYS: [&str; 4] = ["format", "network", "ecus", "rest_of_bus"];

/// What stops a Simulation from being made. Its `Display` is the Python
/// netsim's message.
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
}

/// What a Simulation is made of, read and checked against each other.
#[derive(Debug, Clone)]
pub struct CheckedSetup {
    pub network: Network,
    /// With whether each is attached to, in the setup's order.
    pub ecus: Vec<(EcuManifest, bool)>,
    pub rest_of_bus: bool,
}

impl SimulationSetup {
    pub fn new(ecus: Vec<SetupEcu>) -> SimulationSetup {
        SimulationSetup {
            ecus,
            network_file: None,
            network_value: None,
            rest_of_bus: true,
        }
    }

    pub fn with_network(mut self, file: impl AsRef<Path>, value: Option<&str>) -> SimulationSetup {
        self.network_file = Some(abspath(file.as_ref()));
        self.network_value = value.map(str::to_string);
        self
    }

    /// Reads a Simulation file. Its paths are relative to its folder.
    pub fn load(path: &Path) -> Result<SimulationSetup, SimulationError> {
        let path = abspath(path);
        let fail = |text: String| SimulationError::Setup(format!("{}: {text}", path.display()));
        let data = read_object(&path, fail)?;
        if data.get("format").and_then(Json::as_str) != Some(FORMAT) {
            return Err(fail(format!(
                "format {} is not known (this netsim reads '{FORMAT}')",
                manifest::json_repr(data.get("format"))
            )));
        }
        if let Some(text) = unknown_keys(&data, &KEYS, "") {
            return Err(fail(text));
        }
        let folder = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let (mut network_file, mut network_value) = (None, None);
        if let Some(network) = data.get("network") {
            let network = match network {
                Json::Object(n) if n.get("file").and_then(Json::as_str).is_some_and(|f| !f.is_empty()) => n,
                _ => return Err(fail("network must be an object with a file".into())),
            };
            if let Some(text) = unknown_keys(network, &["file", "value"], "network ") {
                return Err(fail(text));
            }
            network_file = Some(normpath(&folder.join(network["file"].as_str().expect("a file"))));
            match network.get("value") {
                None | Some(Json::Null) => {}
                Some(Json::String(v)) if !v.is_empty() => network_value = Some(v.clone()),
                Some(_) => return Err(fail("network.value must be a non-empty string".into())),
            }
        }
        let ecus = match data.get("ecus") {
            Some(Json::Array(e)) if !e.is_empty() => e,
            _ => return Err(fail("ecus must be a non-empty list".into())),
        };
        let mut result = Vec::new();
        for (i, e) in ecus.iter().enumerate() {
            let e = match e {
                Json::Object(e) if e.get("manifest").and_then(Json::as_str).is_some_and(|m| !m.is_empty()) => e,
                _ => return Err(fail(format!("ecus[{i}] must be an object with a manifest"))),
            };
            if let Some(text) = unknown_keys(e, &["manifest", "attach"], &format!("ecus[{i}] ")) {
                return Err(fail(text));
            }
            let attach = match e.get("attach") {
                None => false,
                Some(Json::Bool(b)) => *b,
                Some(_) => return Err(fail(format!("ecus[{i}].attach must be true or false"))),
            };
            result.push(SetupEcu {
                manifest: normpath(&folder.join(e["manifest"].as_str().expect("a manifest"))),
                attach,
            });
        }
        let rest_of_bus = match data.get("rest_of_bus") {
            None => true,
            Some(Json::Bool(b)) => *b,
            Some(_) => return Err(fail("rest_of_bus must be true or false".into())),
        };
        Ok(SimulationSetup {
            ecus: result,
            network_file,
            network_value,
            rest_of_bus,
        })
    }

    /// Writes it as a Simulation file. Paths are written relative to its
    /// folder, unless they share only the root with it (then absolute).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let folder = abspath(path).parent().unwrap_or(Path::new("/")).to_path_buf();
        let relative = |p: &Path| -> String {
            if share_only_the_root(p, &folder) {
                p.display().to_string()
            } else {
                relpath(p, &folder).display().to_string()
            }
        };
        let mut out = vec![("format", Json::from(FORMAT))];
        if let Some(file) = &self.network_file {
            let mut network = serde_json::Map::new();
            network.insert("file".into(), Json::from(relative(file)));
            if let Some(value) = &self.network_value {
                network.insert("value".into(), Json::from(value.clone()));
            }
            out.push(("network", Json::Object(network)));
        }
        let ecus = self
            .ecus
            .iter()
            .map(|e| {
                let mut m = serde_json::Map::new();
                m.insert("manifest".into(), Json::from(relative(&e.manifest)));
                m.insert("attach".into(), Json::from(e.attach));
                Json::Object(m)
            })
            .collect();
        out.push(("ecus", Json::Array(ecus)));
        out.push(("rest_of_bus", Json::from(self.rest_of_bus)));
        std::fs::write(path, python_json(&out) + "\n")
    }

    /// Loads the manifests and the network, checks them against each other,
    /// and makes the Simulation (stopped).
    pub fn create(&self, connect_timeout: std::time::Duration) -> Result<Simulation, SimulationError> {
        let checked = self.check()?;
        Ok(Simulation::new(checked.network, checked.ecus, checked.rest_of_bus, connect_timeout))
    }

    /// Loads the manifests and the network and checks them against each other.
    pub fn check(&self) -> Result<CheckedSetup, SimulationError> {
        if self.ecus.is_empty() {
            return Err(SimulationError::Setup("a Simulation needs at least one ECU under test".into()));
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
        Ok(CheckedSetup {
            network,
            ecus: manifests.into_iter().zip(&self.ecus).map(|(m, e)| (m, e.attach)).collect(),
            rest_of_bus: self.rest_of_bus,
        })
    }
}

/// An object as Python's `json.dump(data, f, indent=2)` writes it, in this
/// order (serde_json's map sorts its keys).
fn python_json(items: &[(&str, Json)]) -> String {
    fn write(value: &Json, depth: usize, out: &mut String) {
        let pad = |d: usize| "  ".repeat(d);
        match value {
            Json::Array(a) if !a.is_empty() => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    out.push_str(if i > 0 { ",\n" } else { "\n" });
                    out.push_str(&pad(depth + 1));
                    write(v, depth + 1, out);
                }
                out.push('\n');
                out.push_str(&pad(depth));
                out.push(']');
            }
            Json::Object(m) if !m.is_empty() => {
                let keys = ordered_keys(m);
                out.push('{');
                for (i, k) in keys.iter().enumerate() {
                    out.push_str(if i > 0 { ",\n" } else { "\n" });
                    out.push_str(&pad(depth + 1));
                    crate::pyfmt::json_str(k, out);
                    out.push_str(": ");
                    write(&m[*k], depth + 1, out);
                }
                out.push('\n');
                out.push_str(&pad(depth));
                out.push('}');
            }
            Json::String(s) => crate::pyfmt::json_str(s, out),
            other => out.push_str(&other.to_string()),
        }
    }
    /// The order the Python netsim inserts the keys of the objects it saves.
    fn ordered_keys(m: &serde_json::Map<String, Json>) -> Vec<&str> {
        let order = ["file", "value", "manifest", "attach"];
        let mut keys: Vec<&str> = m.keys().map(String::as_str).collect();
        keys.sort_by_key(|k| order.iter().position(|o| o == k).unwrap_or(order.len()));
        keys
    }
    let mut out = String::from("{");
    for (i, (k, v)) in items.iter().enumerate() {
        out.push_str(if i > 0 { ",\n  " } else { "\n  " });
        crate::pyfmt::json_str(k, &mut out);
        out.push_str(": ");
        write(v, 1, &mut out);
    }
    out.push_str("\n}");
    out
}
