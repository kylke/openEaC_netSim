// SPDX-License-Identifier: Apache-2.0
//! Simulations (`docs/design/simulation.md`): what one is made of, saved as a
//! Simulation file (`spec/simulation-file.md`), and running it ([`run`]).

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value as Json;

use crate::connection::{ConnectionKind, SetupConnection, SharedBus};
use crate::manifest::{self, read_object, unknown_keys, EcuManifest, ManifestError};
use crate::network::{self, Network, NetworkError};
use crate::paths::{abspath, normpath, relpath, share_only_the_root};

mod json;
mod run;

pub use run::{
    EcuInfo, EcuState, Event, Failure, FramesSentBy, Pace, SimState, Simulation, SimulationInfo, SimulationTime, Subscription, MAX_STEP,
    MIN_STEP,
};

pub const FORMAT: &str = "netsim-simulation/1";
const KEYS: [&str; 5] = ["format", "network", "ecus", "connections", "rest_of_bus"];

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
    /// Whether it can run in simulation time, with these kinds of outside
    /// connections; the error says what cannot.
    pub fn check_simulation_time(&self, kinds: &[Arc<dyn ConnectionKind>]) -> Result<(), SimulationError> {
        let connections = self.connect(kinds)?;
        if let Some((kind, _)) = connections.first().filter(|(kind, _)| !kind.has_clock()) {
            return Err(SimulationError::Setup(format!(
                "connections[0]: buses cannot be shared through {} in simulation time",
                kind.name()
            )));
        }
        if connections.len() > 1 {
            let text = "connections[1]: in simulation time there can be only one: the Simulation follows its clock";
            return Err(SimulationError::Setup(text.into()));
        }
        run::check_steps(&self.ecus)
    }

    /// Its outside connections, each with its kind, which has checked it.
    fn connect(&self, kinds: &[Arc<dyn ConnectionKind>]) -> Result<Vec<Connected>, SimulationError> {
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
        Ok(connections)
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
        let connections = match data.get("connections") {
            None => Vec::new(),
            Some(Json::Array(c)) => c
                .iter()
                .enumerate()
                .map(|(i, c)| read_connection(c).map_err(|text| fail(format!("connections[{i}]{text}"))))
                .collect::<Result<_, _>>()?,
            Some(_) => return Err(fail("connections must be a list".into())),
        };
        let ecus = match data.get("ecus") {
            Some(Json::Array(e)) if !e.is_empty() || !connections.is_empty() => e.as_slice(),
            None if !connections.is_empty() => &[],
            _ => return Err(fail("ecus must be a non-empty list (without connections)".into())),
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
            connections,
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
        if !self.connections.is_empty() {
            let connections = self.connections.iter().map(connection_json).collect();
            out.push(("connections", Json::Array(connections)));
        }
        out.push(("rest_of_bus", Json::from(self.rest_of_bus)));
        std::fs::write(path, python_json(&out) + "\n")
    }

    /// Loads the manifests and the network, checks them against each other,
    /// and makes the Simulation (stopped), which runs in simulation time, as fast
    /// as the computer can (adr/0007). Fails when an ECU under test cannot, and
    /// names it. It has no outside connections: [`create_with`](Self::create_with)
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
        checked.check_simulation_time(kinds)?;
        let connection = checked.connect(kinds)?.pop(); // one at most
        Simulation::on_shared_clock(
            checked.network,
            checked.ecus,
            checked.rest_of_bus,
            connect_timeout,
            time,
            connection,
        )
    }

    /// As `create_with`, to run in host time, through the ECUs' Bus Channels.
    pub fn create_in_host_time(
        &self,
        connect_timeout: std::time::Duration,
        kinds: &[Arc<dyn ConnectionKind>],
    ) -> Result<Simulation, SimulationError> {
        let checked = self.check()?;
        let connections = checked.connect(kinds)?;
        Ok(Simulation::with_connections(
            checked.network,
            checked.ecus,
            checked.rest_of_bus,
            connect_timeout,
            connections,
        ))
    }

    /// Loads the manifests and the network and checks them against each other.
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

/// One of a Simulation file's `connections`. An error starts with what follows
/// `connections[i]` in its message.
fn read_connection(c: &Json) -> Result<SetupConnection, String> {
    let text = |v: Option<&Json>| v.and_then(Json::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let Json::Object(c) = c else {
        return Err(" must be an object with a kind".into());
    };
    let kind = text(c.get("kind")).ok_or(" must be an object with a kind")?;
    let mut buses = Vec::new();
    match c.get("buses") {
        Some(Json::Array(list)) if !list.is_empty() => {
            for (j, b) in list.iter().enumerate() {
                let (Some(bus), Json::Object(b)) = (text(b.get("bus")), b) else {
                    return Err(format!(".buses[{j}] must be an object with a bus"));
                };
                if let Some(text) = unknown_keys(b, &["bus", "name"], &format!("buses[{j}] ")) {
                    return Err(format!(": {text}"));
                }
                let name = text(b.get("name"));
                if b.contains_key("name") && name.is_none() {
                    return Err(format!(".buses[{j}].name must be a non-empty string"));
                }
                buses.push(SharedBus { bus, name });
            }
        }
        _ => return Err(".buses must be a non-empty list".into()),
    }
    let ecus = match c.get("ecus") {
        None => Vec::new(),
        Some(Json::Array(list)) => list
            .iter()
            .map(|e| text(Some(e)))
            .collect::<Option<Vec<_>>>()
            .ok_or(".ecus must be a list of ECU names")?,
        Some(_) => return Err(".ecus must be a list of ECU names".into()),
    };
    let common = ["kind", "buses", "ecus"];
    let settings = c.iter().filter(|(k, _)| !common.contains(&k.as_str()));
    Ok(SetupConnection {
        kind,
        buses,
        ecus,
        settings: settings.map(|(k, v)| (k.clone(), v.clone())).collect(),
    })
}

fn connection_json(c: &SetupConnection) -> Json {
    let buses = c.buses.iter().map(|b| {
        let mut m = serde_json::Map::new();
        m.insert("bus".into(), Json::from(b.bus.clone()));
        if let Some(name) = &b.name {
            m.insert("name".into(), Json::from(name.clone()));
        }
        Json::Object(m)
    });
    let mut m = c.settings.clone();
    m.insert("kind".into(), Json::from(c.kind.clone()));
    m.insert("buses".into(), buses.collect());
    if !c.ecus.is_empty() {
        m.insert("ecus".into(), Json::from(c.ecus.clone()));
    }
    Json::Object(m)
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
            if network.bus(&b.bus).is_none() {
                let has: Vec<&str> = network.buses().iter().map(|b| b.name.as_str()).collect();
                return fail(format!(
                    "bus `{}` is not in network {} (it has {})",
                    b.bus,
                    network.name,
                    has.join(", ")
                ));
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
            if network.ecu(ecu).is_none() {
                let has: Vec<&str> = network.ecus().iter().map(|e| e.name.as_str()).collect();
                return fail(format!(
                    "ECU `{ecu}` is not in network {} (it has {})",
                    network.name,
                    has.join(", ")
                ));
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
        let order = ["file", "value", "manifest", "attach", "kind", "bus", "buses", "ecus", "name"];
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
