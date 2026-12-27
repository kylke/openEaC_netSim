// SPDX-License-Identifier: Apache-2.0
//! Simulation files: reading and writing them (`spec/simulation-file.md`).

use std::path::Path;

use serde_json::Value as Json;

use super::{SetupEcu, SimulationError, SimulationSetup};
use crate::connection::{SetupConnection, SharedBus};
use crate::manifest::{self, read_object, unknown_keys};
use crate::paths::{abspath, normpath, relpath, share_only_the_root};
use crate::value::Value;

/// The format of the Simulation files netsim reads and writes.
pub const FORMAT: &str = "netsim-simulation/1";
const KEYS: [&str; 5] = ["format", "network", "ecus", "connections", "rest_of_bus"];

impl SimulationSetup {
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
                None => {}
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
        let mut out = vec![("format", Value::from(FORMAT))];
        if let Some(file) = &self.network_file {
            let mut network = vec![("file", Value::from(relative(file)))];
            network.extend(self.network_value.as_deref().map(|v| ("value", v.into())));
            out.push(("network", Value::dict(network)));
        }
        let ecu = |e: &SetupEcu| Value::dict([("manifest", relative(&e.manifest).into()), ("attach", Value::Bool(e.attach))]);
        out.push(("ecus", Value::List(self.ecus.iter().map(ecu).collect())));
        if !self.connections.is_empty() {
            out.push(("connections", Value::List(self.connections.iter().map(connection_value).collect())));
        }
        out.push(("rest_of_bus", Value::Bool(self.rest_of_bus)));
        std::fs::write(path, Value::dict(out).to_json(2) + "\n")
    }
}

/// The fields every kind of connection has; the others are its settings.
const COMMON: [&str; 3] = ["kind", "buses", "ecus"];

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
    let settings = c.iter().filter(|(k, _)| !COMMON.contains(&k.as_str()));
    Ok(SetupConnection {
        kind,
        buses,
        ecus,
        settings: settings.map(|(k, v)| (k.clone(), v.clone())).collect(),
    })
}

/// As a Simulation file writes it (spec/simulation-file.md, Writing).
fn connection_value(c: &SetupConnection) -> Value {
    let bus = |b: &SharedBus| {
        let mut bus = vec![("bus", Value::from(b.bus.as_str()))];
        bus.extend(b.name.as_deref().map(|n| ("name", n.into())));
        Value::dict(bus)
    };
    let mut out = vec![
        ("kind", Value::from(c.kind.as_str())),
        ("buses", Value::List(c.buses.iter().map(bus).collect())),
    ];
    if !c.ecus.is_empty() {
        out.push(("ecus", Value::List(c.ecus.iter().map(|e| e.as_str().into()).collect())));
    }
    let settings = c.settings.iter().filter(|(k, _)| !COMMON.contains(&k.as_str()));
    out.extend(settings.map(|(k, v)| (k.as_str(), Value::from(v))));
    Value::dict(out)
}
