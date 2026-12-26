// SPDX-License-Identifier: Apache-2.0
//! ECU Manifests (`spec/ecu-manifest.md`): how to run one ECU Application and
//! attach to it. A build writes them, or anyone can write one by hand.

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value as Json};

use crate::network::Network;
use crate::paths::{abspath, normpath, strerror};

pub const FORMAT: &str = "netsim-ecu/1";
/// The kinds of Bus Channel netsim knows.
pub const KINDS: [&str; 1] = ["can"];
const KEYS: [&str; 7] = ["format", "application", "ecu", "network", "command", "channels", "step"];
const STEP_KEYS: [&str; 3] = ["command", "in", "out"];
/// A hello of the step protocol tells of the controllers 0 to 31.
const STEP_CONTROLLERS: u64 = 32;
const NETWORK_KEYS: [&str; 2] = ["file", "value"];
const CHANNEL_KEYS: [&str; 4] = ["bus", "kind", "controller", "socket"];

/// A manifest that cannot be read, or that does not fit its network. Its
/// `Display` is the Python netsim's message, which starts with the manifest's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError(pub String);

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ManifestError {}

/// One Bus Channel of the ECU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestChannel {
    pub bus: String,
    pub kind: String,
    /// Absolute.
    pub socket: PathBuf,
    pub controller: Option<u64>,
}

/// How to run the ECU in simulation time (`spec/step-protocol.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestStep {
    /// `None`: it can only be attached to. Its program, as the manifest's `command`.
    pub command: Option<Vec<String>>,
    /// The pipe the ECU reads. Absolute.
    pub input: PathBuf,
    /// The pipe the ECU writes. Absolute.
    pub output: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcuManifest {
    /// Absolute.
    pub path: PathBuf,
    pub application: String,
    pub ecu: String,
    pub channels: Vec<ManifestChannel>,
    /// `None`: it can only be attached to. The program is absolute when the
    /// manifest gives it as a path, otherwise found on `PATH`.
    pub command: Option<Vec<String>>,
    /// Absolute.
    pub network_file: Option<PathBuf>,
    pub network_value: Option<String>,
    /// `None`: it runs in host time only.
    pub step: Option<ManifestStep>,
}

impl EcuManifest {
    /// Its folder, where its command runs.
    pub fn directory(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("/"))
    }

    /// How to run this ECU Application: its command, from the manifest's
    /// folder, with its Bus Channels in the manifest's order. Options (the
    /// connect timeout, listeners...) go on the returned builder.
    pub fn ecu_process(&self) -> Result<crate::ecu::Builder, ManifestError> {
        let Some(command) = &self.command else {
            return Err(ManifestError(format!(
                "{}: no command: the ECU can only be attached to",
                self.path.display()
            )));
        };
        Ok(crate::ecu::Ecu::new(command.clone(), self.channels.iter().map(|c| (c.bus.clone(), c.socket.clone()))).cwd(self.directory()))
    }

    /// How to run it in simulation time, as `ecu_process`; `None` without a
    /// command for it. Its Frames go through its pipes, not its Bus Channels.
    pub fn step_process(&self) -> Option<crate::ecu::Builder> {
        let step = self.step.as_ref()?;
        let no_channels: [(String, PathBuf); 0] = [];
        let builder = crate::ecu::Ecu::new(step.command.clone()?, no_channels);
        Some(builder.cwd(self.directory()).stands_at(&step.input))
    }

    /// Refuses an ECU or a bus that is not in the network.
    pub fn check(&self, network: &Network) -> Result<(), ManifestError> {
        if network.ecu(&self.ecu).is_none() {
            let names: Vec<&str> = network.ecus().iter().map(|e| e.name.as_str()).collect();
            return Err(ManifestError(format!(
                "{}: ECU `{}` is not in network {} (it has {})",
                self.path.display(),
                self.ecu,
                network.name,
                names.join(", ")
            )));
        }
        for channel in &self.channels {
            if network.bus(&channel.bus).is_none() {
                let names: Vec<&str> = network.buses().iter().map(|b| b.name.as_str()).collect();
                return Err(ManifestError(format!(
                    "{}: bus `{}` is not in network {} (it has {})",
                    self.path.display(),
                    channel.bus,
                    network.name,
                    names.join(", ")
                )));
            }
        }
        Ok(())
    }
}

/// A JSON file's object, read as the Python netsim reads it; `fail` makes the
/// error of the file's format.
pub(crate) fn read_object<E>(path: &Path, fail: impl Fn(String) -> E) -> Result<Map<String, Json>, E> {
    let text = std::fs::read(path).map_err(|e| fail(strerror(&e)))?;
    let data: Json = serde_json::from_slice(&text).map_err(|e| fail(format!("not JSON: {e}")))?;
    match data {
        Json::Object(map) => Ok(map),
        _ => Err(fail("must be a JSON object".into())),
    }
}

/// Python's `repr()` of a JSON value, as messages quote one.
pub(crate) fn json_repr(value: Option<&Json>) -> String {
    match value {
        None | Some(Json::Null) => "None".into(),
        Some(Json::String(s)) => crate::pyfmt::str_repr(s),
        Some(Json::Bool(b)) => (if *b { "True" } else { "False" }).into(),
        Some(other) => other.to_string(),
    }
}

/// The keys of `data` not in `known`, as "unknown {where}key 'a'" (sorted).
pub(crate) fn unknown_keys(data: &Map<String, Json>, known: &[&str], place: &str) -> Option<String> {
    let mut extra: Vec<&String> = data.keys().filter(|k| !known.contains(&k.as_str())).collect();
    if extra.is_empty() {
        return None;
    }
    extra.sort();
    let quoted: Vec<String> = extra.iter().map(|k| crate::pyfmt::str_repr(k)).collect();
    Some(format!(
        "unknown {place}key{} {}",
        if extra.len() > 1 { "s" } else { "" },
        quoted.join(", ")
    ))
}

/// Reads and checks an ECU Manifest. Relative paths in it are relative to its
/// folder; the result holds them absolute.
pub fn load(path: &Path) -> Result<EcuManifest, ManifestError> {
    let path = abspath(path);
    let fail = |text: String| ManifestError(format!("{}: {text}", path.display()));
    let data = read_object(&path, fail)?;
    if data.get("format").and_then(Json::as_str) != Some(FORMAT) {
        return Err(fail(format!(
            "format {} is not known (this netsim reads '{FORMAT}')",
            json_repr(data.get("format"))
        )));
    }
    if let Some(text) = unknown_keys(&data, &KEYS, "") {
        return Err(fail(text));
    }
    let folder = path.parent().unwrap_or(Path::new("/")).to_path_buf();
    let here = |p: &str| normpath(&folder.join(p));
    let string = |value: Option<&Json>, place: &str| -> Result<String, ManifestError> {
        match value {
            Some(Json::String(s)) if !s.is_empty() => Ok(s.clone()),
            _ => Err(fail(format!("{place} must be a non-empty string"))),
        }
    };

    let (mut network_file, mut network_value) = (None, None);
    if let Some(network) = data.get("network") {
        let Json::Object(network) = network else {
            return Err(fail("network must be an object".into()));
        };
        if let Some(text) = unknown_keys(network, &NETWORK_KEYS, "network ") {
            return Err(fail(text));
        }
        network_file = Some(here(&string(network.get("file"), "network.file")?));
        if network.contains_key("value") {
            network_value = Some(string(network.get("value"), "network.value")?);
        }
    }

    let command = |value: Option<&Json>, place: &str| -> Result<Option<Vec<String>>, ManifestError> {
        let Some(value) = value else { return Ok(None) };
        let words: Option<Vec<String>> = value
            .as_array()
            .filter(|a| !a.is_empty())
            .and_then(|a| a.iter().map(|w| w.as_str().filter(|s| !s.is_empty()).map(str::to_string)).collect());
        let Some(mut words) = words else {
            return Err(fail(format!("{place} must be a non-empty list of strings")));
        };
        // The program is found from the manifest's folder when it is a path, on PATH otherwise.
        if words[0].contains('/') {
            words[0] = here(&words[0]).display().to_string();
        }
        Ok(Some(words))
    };

    let channels = match data.get("channels") {
        Some(Json::Array(c)) if !c.is_empty() => c,
        _ => return Err(fail("channels must be a non-empty list".into())),
    };
    let mut result: Vec<ManifestChannel> = Vec::new();
    for (i, channel) in channels.iter().enumerate() {
        let place = format!("channels[{i}]");
        let Json::Object(channel) = channel else {
            return Err(fail(format!("{place} must be an object")));
        };
        if let Some(text) = unknown_keys(channel, &CHANNEL_KEYS, &format!("{place} ")) {
            return Err(fail(text));
        }
        let bus = string(channel.get("bus"), &format!("{place}.bus"))?;
        if result.iter().any(|c| c.bus == bus) {
            return Err(fail(format!("bus `{bus}` has two channels")));
        }
        let kind = string(channel.get("kind"), &format!("{place}.kind"))?;
        if !KINDS.contains(&kind.as_str()) {
            return Err(fail(format!(
                "{place}: channel kind {} is not known (this netsim knows {})",
                crate::pyfmt::str_repr(&kind),
                KINDS.join(", ")
            )));
        }
        let controller = match channel.get("controller") {
            None | Some(Json::Null) => None,
            Some(c) => Some(
                c.as_u64()
                    .ok_or_else(|| fail(format!("{place}.controller must be a non-negative integer")))?,
            ),
        };
        let socket = here(&string(channel.get("socket"), &format!("{place}.socket"))?);
        result.push(ManifestChannel {
            bus,
            kind,
            socket,
            controller,
        });
    }

    let mut step = None;
    if let Some(value) = data.get("step") {
        let Json::Object(value) = value else {
            return Err(fail("step must be an object".into()));
        };
        if let Some(text) = unknown_keys(value, &STEP_KEYS, "step ") {
            return Err(fail(text));
        }
        // Its Frames say which controller they are for, not which bus.
        for (i, c) in result.iter().enumerate() {
            match c.controller {
                Some(id) if id < STEP_CONTROLLERS => {
                    if result[..i].iter().any(|other| other.controller == Some(id)) {
                        return Err(fail(format!("step: controller {id} has two channels")));
                    }
                }
                Some(id) => return Err(fail(format!("step: channels[{i}].controller {id} is not between 0 and 31"))),
                None => return Err(fail(format!("step: channels[{i}] needs its controller"))),
            }
        }
        step = Some(ManifestStep {
            command: command(value.get("command"), "step.command")?,
            input: here(&string(value.get("in"), "step.in")?),
            output: here(&string(value.get("out"), "step.out")?),
        });
    }

    Ok(EcuManifest {
        application: string(data.get("application"), "application")?,
        ecu: string(data.get("ecu"), "ecu")?,
        channels: result,
        command: command(data.get("command"), "command")?,
        network_file,
        network_value,
        step,
        path,
    })
}
