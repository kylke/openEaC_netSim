// SPDX-License-Identifier: Apache-2.0
//! The network model's Frames and Signals, as `network.star` describes them
//! (Network Language 1, `docs/design/networks.md`). Loading a network from its
//! Starlark file comes in step 3 of the rewrite; until then they are made by
//! hand.

use std::fmt;

use crate::codec::Layout;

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
/// one, so that arithmetic on it gives what the Python netsim gives (an integer
/// factor and offset give an integer physical value).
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
    pub(crate) layout: Layout,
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
