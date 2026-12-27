// SPDX-License-Identifier: Apache-2.0
//! Networks (`docs/design/networks.md`): the OEM's Network Description or a
//! Network Extension of it, a plain Starlark value (openEaC adr/0008, adr/0009)
//! read with the Config Generator's engine from its file's path (adr/0001).
//! The file `load()`s openEaC's `network.star` itself. Every object of the
//! value is complete (fields left unset hold their default), so nothing here
//! applies defaults.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use crate::codec::Layout;
pub use crate::eval::Module;
use crate::eval::{self, EvalError};
use crate::value::Value;

/// The Network Languages netsim reads.
pub const LANGUAGES: [i128; 1] = [1];

/// A Signal's byte order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteOrder {
    /// Intel: its bits run up from `start_bit`.
    Little,
    /// Motorola: its bits run up from `start_bit` to the end of its byte, then
    /// on from the first bit of the byte before.
    Big,
}

/// A number of the network value, kept as Starlark gave it: an integer stays
/// one, so that an integer factor and offset give an integer physical value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
    Int(i128),
    Float(f64),
}

/// The rule that turns a Signal's raw value into its physical value.
#[derive(Debug, Clone, PartialEq)]
pub enum Conversion {
    /// `raw * factor + offset`, in `unit`.
    Linear { factor: Number, offset: Number, unit: String },
    /// A name for some raw values, in the order the network gives them.
    Values(Vec<(i128, String)>),
}

/// A Signal: a named value packed at a fixed position in a PDU.
#[derive(Debug, Clone, PartialEq)]
pub struct Signal {
    pub name: String,
    /// The position of its least significant bit (bit b of byte n is n * 8 + b).
    pub start_bit: u32,
    /// 1 to 64.
    pub bits: u32,
    pub byte_order: ByteOrder,
    pub signed: bool,
    /// Its raw value before anything is written or received.
    pub init: i128,
    pub conversion: Option<Conversion>,
    /// The ECUs that receive it, in the network's order.
    pub receivers: Vec<Receiver>,
    pub(crate) layout: Layout,
}

/// An ECU that receives a Signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receiver {
    pub ecu: String,
    /// How long it waits for the Signal before it reports a timeout.
    pub timeout_ms: Option<u64>,
}

/// A Signal that cannot be placed in a Frame of at most 8 bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalError {
    pub signal: String,
    pub reason: String,
}

impl fmt::Display for SignalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "signal `{}`: {}", self.signal, self.reason)
    }
}

impl std::error::Error for SignalError {}

impl Signal {
    /// A Signal, its layout computed once. `network.star` has already checked
    /// it; this refuses only what would not fit in 8 bytes.
    pub fn new(
        name: impl Into<String>,
        start_bit: u32,
        bits: u32,
        byte_order: ByteOrder,
        signed: bool,
        init: i128,
        conversion: Option<Conversion>,
    ) -> Result<Signal, SignalError> {
        let name = name.into();
        let layout = Layout::of(byte_order, start_bit, bits).ok_or_else(|| SignalError {
            signal: name.clone(),
            reason: format!("{bits} bits from bit {start_bit} ({byte_order:?}) do not fit in 8 bytes"),
        })?;
        Ok(Signal {
            name,
            start_bit,
            bits,
            byte_order,
            signed,
            init,
            conversion,
            receivers: Vec::new(),
            layout,
        })
    }
}

/// How a PDU is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendMode {
    Periodic,
    OnChange,
    Mixed,
}

impl SendMode {
    /// Its name in the network value.
    pub fn name(self) -> &'static str {
        match self {
            SendMode::Periodic => "periodic",
            SendMode::OnChange => "on_change",
            SendMode::Mixed => "mixed",
        }
    }
}

/// A PDU: the unit placed in a Frame, with its Signals.
#[derive(Debug, Clone, PartialEq)]
pub struct Pdu {
    pub name: String,
    pub send: SendMode,
    pub period_ms: Option<u32>,
    pub signals: Vec<Signal>,
}

/// A Frame of the network: what one ECU puts on a bus, carrying one PDU.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub name: String,
    pub bus: String,
    pub id: u32,
    pub sender: String,
    /// 1 to 8 bytes.
    pub length: u8,
    pub pdu: Pdu,
}

/// A bus of the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bus {
    pub name: String,
    /// In bit/s.
    pub bitrate: u64,
}

/// An ECU of the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ecu {
    pub name: String,
    /// The Contributor that added it.
    pub origin: String,
    /// The Contributor that builds it, if one claimed it.
    pub claimed_by: Option<String>,
}

/// Why a network cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkError {
    /// The file cannot be read.
    Io { path: String, reason: String },
    /// An error in the file, or in a file it loads, with its traceback (the
    /// file and line of the faulty call).
    Starlark { path: String, message: String },
    /// The file defines no network value, or not the one asked for.
    NoValue { path: String, name: Option<String> },
    /// The file defines several, and none was asked for.
    Ambiguous { path: String, names: Vec<String> },
    /// The value asked for is not a network.
    NotANetwork { path: String, name: String },
    /// A Network Language netsim does not read.
    UnknownLanguage(String),
    /// A value netsim cannot use: `network.star` makes none.
    Invalid(String),
}

impl fmt::Display for NetworkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetworkError::Io { path, reason } => write!(f, "{path}: {reason}"),
            NetworkError::Starlark { path, message } => write!(f, "{path}: the network does not load:\n{message}"),
            NetworkError::NoValue { path, name: None } => write!(f, "{path}: defines no network value; name one with --value"),
            NetworkError::NoValue { path, name: Some(name) } => write!(f, "{path}: defines no value `{name}`"),
            NetworkError::Ambiguous { path, names } => {
                write!(
                    f,
                    "{path}: defines several network values: {}; name one with --value",
                    names.join(", ")
                )
            }
            NetworkError::NotANetwork { path, name } => write!(f, "{path}: `{name}` is not a network(...) or extend(...) value"),
            NetworkError::UnknownLanguage(language) => {
                write!(
                    f,
                    "network language {language} is not supported (known: [{}])",
                    LANGUAGES.map(|l| l.to_string()).join(", ")
                )
            }
            NetworkError::Invalid(reason) => write!(f, "{reason}"),
        }
    }
}

impl std::error::Error for NetworkError {}

/// A network(...) or extend(...) value: buses, ECUs, Frames (each with its PDU
/// and the PDU's Signals), and the Contributors, in order.
#[derive(Debug, Clone)]
pub struct Network {
    /// The name of the value in its file.
    pub name: String,
    pub language: i128,
    pub contributors: Vec<String>,
    buses: Vec<Bus>,
    ecus: Vec<Ecu>,
    frames: Vec<Frame>,
    value: Value,
    frame_index: HashMap<String, usize>,
    /// Signal name -> (frame, signal) indexes.
    signal_index: HashMap<String, (usize, usize)>,
    /// bus -> CAN id -> frame index.
    by_id: HashMap<String, HashMap<u32, usize>>,
}

impl Network {
    /// The network of a value (`name`: its name in its file).
    pub fn from_value(value: Value, name: impl Into<String>) -> Result<Network, NetworkError> {
        let language = field(&value, "language", "network")?;
        let language = match language {
            Value::Int(l) if LANGUAGES.contains(l) => *l,
            Value::Float(x) if LANGUAGES.iter().any(|l| *l as f64 == *x) => *x as i128,
            other => return Err(NetworkError::UnknownLanguage(other.to_string())),
        };
        let contributors = list(&value, "contributors", "network")?
            .iter()
            .map(|c| text(c, "contributor"))
            .collect::<Result<_, _>>()?;
        let buses = list(&value, "buses", "network")?
            .iter()
            .map(|b| {
                Ok(Bus {
                    name: string(b, "name", "bus")?,
                    bitrate: integer(b, "bitrate", "bus")?,
                })
            })
            .collect::<Result<Vec<_>, NetworkError>>()?;
        let ecus = list(&value, "ecus", "network")?
            .iter()
            .map(|e| {
                Ok(Ecu {
                    name: string(e, "name", "ecu")?,
                    origin: string(e, "origin", "ecu")?,
                    claimed_by: optional(e, "claimed_by", "ecu", |v| text(v, "claimed_by"))?,
                })
            })
            .collect::<Result<Vec<_>, NetworkError>>()?;
        let frames = list(&value, "frames", "network")?
            .iter()
            .map(frame)
            .collect::<Result<Vec<_>, _>>()?;
        let mut network = Network {
            name: name.into(),
            language,
            contributors,
            buses,
            ecus,
            frames,
            value,
            frame_index: HashMap::new(),
            signal_index: HashMap::new(),
            by_id: HashMap::new(),
        };
        for (i, f) in network.frames.iter().enumerate() {
            network.frame_index.insert(f.name.clone(), i);
            network.by_id.entry(f.bus.clone()).or_default().insert(f.id, i);
            for (j, s) in f.pdu.signals.iter().enumerate() {
                network.signal_index.insert(s.name.clone(), (i, j));
            }
        }
        Ok(network)
    }

    pub fn buses(&self) -> &[Bus] {
        &self.buses
    }

    pub fn bus(&self, name: &str) -> Option<&Bus> {
        self.buses.iter().find(|b| b.name == name)
    }

    pub fn ecus(&self) -> &[Ecu] {
        &self.ecus
    }

    pub fn ecu(&self, name: &str) -> Option<&Ecu> {
        self.ecus.iter().find(|e| e.name == name)
    }

    /// An error that says which buses there are, when it has no such bus.
    pub(crate) fn check_bus(&self, name: &str) -> Result<(), String> {
        self.check_has("bus", name, self.buses.iter().map(|b| b.name.as_str()))
    }

    /// An error that says which ECUs there are, when it has no such ECU.
    pub(crate) fn check_ecu(&self, name: &str) -> Result<(), String> {
        self.check_has("ECU", name, self.ecus.iter().map(|e| e.name.as_str()))
    }

    fn check_has<'a>(&self, what: &str, name: &str, has: impl Iterator<Item = &'a str>) -> Result<(), String> {
        let has: Vec<&str> = has.collect();
        if has.contains(&name) {
            return Ok(());
        }
        Err(format!(
            "{what} `{name}` is not in network {} (it has {})",
            self.name,
            has.join(", ")
        ))
    }

    /// Every Frame, in the network's order.
    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    pub fn frame(&self, name: &str) -> Option<&Frame> {
        self.frame_index.get(name).map(|&i| &self.frames[i])
    }

    pub fn signal(&self, name: &str) -> Option<&Signal> {
        self.signal_index.get(name).map(|&(i, j)| &self.frames[i].pdu.signals[j])
    }

    /// The Frame that carries a Signal.
    pub fn frame_of(&self, signal: &str) -> Option<&Frame> {
        self.signal_index.get(signal).map(|&(i, _)| &self.frames[i])
    }

    pub fn frame_by_id(&self, bus: &str, can_id: u32) -> Option<&Frame> {
        self.frame_index_by_id(bus, can_id).map(|i| &self.frames[i])
    }

    /// The index in [`Network::frames`] of the Frame with that id on that bus.
    pub fn frame_index_by_id(&self, bus: &str, can_id: u32) -> Option<usize> {
        self.by_id.get(bus)?.get(&can_id).copied()
    }

    /// The Frames an ECU sends, in order.
    pub fn sent_by<'n>(&'n self, ecu: &'n str) -> impl Iterator<Item = &'n Frame> + 'n {
        self.frames.iter().filter(move |f| f.sender == ecu)
    }

    /// The whole value, as the file gives it (origin, unset and filled included).
    pub fn value(&self) -> &Value {
        &self.value
    }
}

fn invalid(what: &str, reason: impl fmt::Display) -> NetworkError {
    NetworkError::Invalid(format!("{what}: {reason}"))
}

fn field<'v>(object: &'v Value, key: &str, what: &str) -> Result<&'v Value, NetworkError> {
    object.get(key).ok_or_else(|| invalid(what, format!("has no `{key}`")))
}

fn text(value: &Value, what: &str) -> Result<String, NetworkError> {
    value
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| invalid(what, format!("{value} is not a string")))
}

fn string(object: &Value, key: &str, what: &str) -> Result<String, NetworkError> {
    text(field(object, key, what)?, &format!("{what} {key}"))
}

fn list<'v>(object: &'v Value, key: &str, what: &str) -> Result<&'v [Value], NetworkError> {
    let value = field(object, key, what)?;
    value.as_list().ok_or_else(|| invalid(what, format!("{key} {value} is not a list")))
}

fn integer<T: TryFrom<i128>>(object: &Value, key: &str, what: &str) -> Result<T, NetworkError> {
    let value = field(object, key, what)?;
    value
        .as_int()
        .and_then(|i| T::try_from(i).ok())
        .ok_or_else(|| invalid(what, format!("{key} {value} is not an integer netsim can use")))
}

fn optional<T>(object: &Value, key: &str, what: &str, f: impl Fn(&Value) -> Result<T, NetworkError>) -> Result<Option<T>, NetworkError> {
    let value = field(object, key, what)?;
    if value.is_none() {
        Ok(None)
    } else {
        f(value).map(Some)
    }
}

fn number(value: &Value, what: &str) -> Result<Number, NetworkError> {
    match value {
        Value::Int(i) => Ok(Number::Int(*i)),
        Value::Float(x) => Ok(Number::Float(*x)),
        other => Err(invalid(what, format!("{other} is not a number"))),
    }
}

fn conversion(value: &Value, signal: &str) -> Result<Conversion, NetworkError> {
    let what = format!("signal `{signal}` conversion");
    match string(value, "kind", &what)?.as_str() {
        "linear" => Ok(Conversion::Linear {
            factor: number(field(value, "factor", &what)?, &what)?,
            offset: number(field(value, "offset", &what)?, &what)?,
            unit: string(value, "unit", &what)?,
        }),
        "values" => {
            let values = field(value, "values", &what)?;
            let items = values.as_dict().ok_or_else(|| invalid(&what, "values is not a dict"))?;
            items
                .iter()
                .map(|(raw, name)| {
                    let raw = raw.as_int().ok_or_else(|| invalid(&what, format!("{raw} is not an integer")))?;
                    Ok((raw, text(name, &what)?))
                })
                .collect::<Result<_, _>>()
                .map(Conversion::Values)
        }
        kind => Err(invalid(&what, format!("kind {kind:?} is not known"))),
    }
}

fn signal(value: &Value) -> Result<Signal, NetworkError> {
    let name = string(value, "name", "signal")?;
    let what = format!("signal `{name}`");
    let byte_order = match string(value, "byte_order", &what)?.as_str() {
        "little" => ByteOrder::Little,
        "big" => ByteOrder::Big,
        other => return Err(invalid(&what, format!("byte order {other:?} is not known"))),
    };
    let signed = field(value, "signed", &what)?
        .as_bool()
        .ok_or_else(|| invalid(&what, "signed is not a boolean"))?;
    let conversion = optional(value, "conversion", &what, |c| conversion(c, &name))?;
    let mut s = Signal::new(
        name.clone(),
        integer(value, "start_bit", &what)?,
        integer(value, "bits", &what)?,
        byte_order,
        signed,
        integer(value, "init", &what)?,
        conversion,
    )
    .map_err(|e| NetworkError::Invalid(e.to_string()))?;
    let receivers = field(value, "receivers", &what)?
        .as_dict()
        .ok_or_else(|| invalid(&what, "receivers is not a dict"))?;
    s.receivers = receivers
        .iter()
        .map(|(ecu, r)| {
            Ok(Receiver {
                ecu: text(ecu, &what)?,
                timeout_ms: optional(r, "timeout_ms", &what, |t| {
                    t.as_int()
                        .and_then(|i| u64::try_from(i).ok())
                        .ok_or_else(|| invalid(&what, "timeout_ms is not an integer"))
                })?,
            })
        })
        .collect::<Result<_, NetworkError>>()?;
    Ok(s)
}

fn frame(value: &Value) -> Result<Frame, NetworkError> {
    let name = string(value, "name", "frame")?;
    let what = format!("frame `{name}`");
    let pdu = field(value, "pdu", &what)?;
    let pdu_name = string(pdu, "name", &what)?;
    let send = match string(pdu, "send", &what)?.as_str() {
        "periodic" => SendMode::Periodic,
        "on_change" => SendMode::OnChange,
        "mixed" => SendMode::Mixed,
        other => return Err(invalid(&what, format!("send {other:?} is not known"))),
    };
    Ok(Frame {
        bus: string(value, "bus", &what)?,
        id: integer(value, "id", &what)?,
        sender: string(value, "sender", &what)?,
        length: integer(value, "length", &what)?,
        pdu: Pdu {
            name: pdu_name,
            send,
            period_ms: optional(pdu, "period_ms", &what, |p| {
                p.as_int()
                    .and_then(|i| u32::try_from(i).ok())
                    .ok_or_else(|| invalid(&what, "period_ms is not an integer"))
            })?,
            signals: list(pdu, "signals", &what)?.iter().map(signal).collect::<Result<_, _>>()?,
        },
        name,
    })
}

/// What makes a dict a network value.
const NETWORK_KEYS: [&str; 2] = ["language", "contributors"];

fn is_network(value: &Value) -> bool {
    matches!(value, Value::Dict(_)) && NETWORK_KEYS.iter().all(|k| value.get(k).is_some())
}

/// Evaluates the Starlark file at `path`.
pub fn evaluate(path: &Path) -> Result<Module, NetworkError> {
    eval::evaluate(path).map_err(|e| match e {
        EvalError::Io(reason) => NetworkError::Io {
            path: path.display().to_string(),
            reason,
        },
        EvalError::Starlark(message) => NetworkError::Starlark {
            path: path.display().to_string(),
            message,
        },
    })
}

/// The network `value` the file at `path` defines; without `value`, the one
/// network value it defines.
pub fn load(path: &Path, value: Option<&str>) -> Result<Network, NetworkError> {
    let module = evaluate(path)?;
    let shown = path.display().to_string();
    let name = match value {
        Some(name) => name.to_string(),
        None => {
            let found: Vec<String> = module
                .top_level_names()
                .into_iter()
                .filter(|n| module.is_dict_with(n, &NETWORK_KEYS))
                .collect();
            match found.len() {
                0 => return Err(NetworkError::NoValue { path: shown, name: None }),
                1 => found.into_iter().next().expect("one name"),
                _ => return Err(NetworkError::Ambiguous { path: shown, names: found }),
            }
        }
    };
    let value = match module.get(&name) {
        None | Some(Value::None) => {
            return Err(NetworkError::NoValue {
                path: shown,
                name: Some(name),
            })
        }
        Some(v) => v,
    };
    if !is_network(&value) {
        return Err(NetworkError::NotANetwork { path: shown, name });
    }
    Network::from_value(value, name)
}
