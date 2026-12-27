// SPDX-License-Identifier: Apache-2.0
//! ECU Manifests (`spec/ecu-manifest.md`): how to run one ECU Application and
//! attach to it. A build writes them, or anyone can write one by hand.

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value as Json};

use crate::network::Network;
use crate::paths::{abspath, normpath, strerror};

pub const FORMAT: &str = "netsim-ecu/2";
/// The format before, for ECUs whose Frames went through sockets.
const OLD_FORMAT: &str = "netsim-ecu/1";
/// The kinds of bus netsim knows.
pub const KINDS: [&str; 1] = ["can"];
const KEYS: [&str; 7] = ["format", "application", "ecu", "network", "command", "channels", "step"];
const STEP_KEYS: [&str; 2] = ["in", "out"];
/// A hello of the step protocol tells of the controllers 0 to 31.
const CONTROLLERS: u64 = 32;
const NETWORK_KEYS: [&str; 2] = ["file", "value"];
const CHANNEL_KEYS: [&str; 3] = ["bus", "kind", "controller"];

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

/// Which of the ECU's controllers is on which bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestChannel {
    pub bus: String,
    pub kind: String,
    /// From 0 to 31.
    pub controller: u8,
}

/// The pipes that drive the ECU (`spec/step-protocol.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestStep {
    /// The one the ECU reads. Absolute.
    pub input: PathBuf,
    /// The one the ECU writes. Absolute.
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
    pub step: ManifestStep,
}

impl EcuManifest {
    /// Its folder, where its command runs.
    pub fn directory(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("/"))
    }

    /// How to run this ECU Application: its command, from the manifest's
    /// folder; `None` without one. Options go on the returned builder.
    pub fn process(&self) -> Option<crate::ecu::Builder> {
        let builder = crate::ecu::Ecu::new(self.command.clone()?);
        Some(builder.cwd(self.directory()).stands_at(&self.step.input))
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
    let format = data.get("format").and_then(Json::as_str);
    if format == Some(OLD_FORMAT) {
        return Err(fail(format!(
            "format '{OLD_FORMAT}' is of an earlier netsim, which this one no longer reads: write it as '{FORMAT}' \
             (spec/ecu-manifest.md, From netsim-ecu/1)"
        )));
    }
    if format != Some(FORMAT) {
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

    let command = match data.get("command") {
        None => None,
        Some(value) => {
            let words: Option<Vec<String>> = value
                .as_array()
                .filter(|a| !a.is_empty())
                .and_then(|a| a.iter().map(|w| w.as_str().filter(|s| !s.is_empty()).map(str::to_string)).collect());
            let Some(mut words) = words else {
                return Err(fail("command must be a non-empty list of strings".into()));
            };
            // The program is found from the manifest's folder when it is a path, on PATH otherwise.
            if words[0].contains('/') {
                words[0] = here(&words[0]).display().to_string();
            }
            Some(words)
        }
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
        // Its Frames say which controller they are for, not which bus.
        let controller = match channel.get("controller").and_then(Json::as_u64) {
            Some(id) if id < CONTROLLERS => id as u8,
            _ => return Err(fail(format!("{place}.controller must be an integer from 0 to 31"))),
        };
        if result.iter().any(|c| c.controller == controller) {
            return Err(fail(format!("controller {controller} has two channels")));
        }
        result.push(ManifestChannel { bus, kind, controller });
    }

    let step = match data.get("step") {
        Some(Json::Object(step)) => step,
        _ => return Err(fail("step must be an object with in and out".into())),
    };
    if let Some(text) = unknown_keys(step, &STEP_KEYS, "step ") {
        return Err(fail(text));
    }
    let step = ManifestStep {
        input: here(&string(step.get("in"), "step.in")?),
        output: here(&string(step.get("out"), "step.out")?),
    };

    Ok(EcuManifest {
        application: string(data.get("application"), "application")?,
        ecu: string(data.get("ecu"), "ecu")?,
        channels: result,
        command,
        network_file,
        network_value,
        step,
        path,
    })
}
