// SPDX-License-Identifier: Apache-2.0
//! Signal values in Frame data, with the Communication Domain's meaning
//! (`docs/design/networks.md`): `start_bit` is the least significant bit (bit b
//! of byte n is n * 8 + b) for both byte orders; a big-endian (Motorola)
//! Signal grows towards the first byte. A Frame carries one PDU, which spans it.
//!
//! A Signal of 1 to 64 bits that fits in 8 bytes is a run of consecutive bits
//! in one 64-bit word: the data read little-endian for an Intel Signal,
//! big-endian for a Motorola one. Each Signal's [`Layout`] (the word, a shift,
//! a mask) is computed once, when it is made, so that decoding a Signal is a
//! shift and a mask.

use std::fmt;

use crate::network::{ByteOrder, Conversion, Frame, Number, Signal};
use crate::pyfmt;

/// Where a Signal's bits are: `bits` consecutive bits from `shift` of one word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layout {
    word: ByteOrder,
    shift: u32,
    mask: u64,
}

impl Layout {
    /// The layout of a Signal, or `None` when it does not fit in 8 bytes.
    pub(crate) fn of(byte_order: ByteOrder, start_bit: u32, bits: u32) -> Option<Layout> {
        if !(1..=64).contains(&bits) {
            return None;
        }
        // In the big-endian word, bit b of byte n is at (7 - n) * 8 + b: the
        // Motorola rule (to the end of the byte, then the first bit of the byte
        // before) is then one bit up each time.
        let shift = match byte_order {
            ByteOrder::Little => start_bit,
            ByteOrder::Big => {
                let (byte, bit) = (start_bit / 8, start_bit % 8);
                if byte > 7 {
                    return None;
                }
                (7 - byte) * 8 + bit
            }
        };
        if shift + bits > 64 {
            return None;
        }
        let mask = if bits == 64 { u64::MAX } else { (1u64 << bits) - 1 };
        Some(Layout {
            word: byte_order,
            shift,
            mask,
        })
    }
}

/// The frame bit numbers of a Signal, least significant first: `network.star`'s
/// `signal_bits()`, the one rule of the model held here (adr/0001). A number
/// is negative when the Signal goes before the first byte.
pub fn signal_bits(signal: &Signal) -> Vec<i64> {
    bits_of(signal.byte_order, signal.start_bit, signal.bits)
}

/// [`signal_bits`] of a Signal placed so, whether it fits in 8 bytes or not.
pub fn bits_of(byte_order: ByteOrder, start_bit: u32, bits: u32) -> Vec<i64> {
    let start = start_bit as i64;
    match byte_order {
        ByteOrder::Little => (start..start + bits as i64).collect(),
        ByteOrder::Big => {
            let mut out = Vec::with_capacity(bits as usize);
            let mut p = start;
            for _ in 0..bits {
                out.push(p);
                p = if p.rem_euclid(8) != 7 { p + 1 } else { (p.div_euclid(8) - 1) * 8 };
            }
            out
        }
    }
}

/// The data as both words, missing bytes read as 0.
fn words(data: &[u8]) -> (u64, u64) {
    let mut bytes = [0u8; 8];
    let n = data.len().min(8);
    bytes[..n].copy_from_slice(&data[..n]);
    (u64::from_le_bytes(bytes), u64::from_be_bytes(bytes))
}

fn read(signal: &Signal, little: u64, big: u64) -> i128 {
    let l = signal.layout;
    let word = if l.word == ByteOrder::Little { little } else { big };
    let raw = ((word >> l.shift) & l.mask) as i128;
    if signal.signed && raw >> (signal.bits - 1) & 1 == 1 {
        raw - (1i128 << signal.bits)
    } else {
        raw
    }
}

/// The raw value of one Signal in `data` (a bit beyond the data reads as 0).
pub fn decode_signal(signal: &Signal, data: &[u8]) -> i128 {
    let (little, big) = words(data);
    read(signal, little, big)
}

/// Calls `f` with each Signal of the Frame and its raw value in `data`, in
/// the PDU's order, without allocating.
pub fn decode_each<'f>(frame: &'f Frame, data: &[u8], mut f: impl FnMut(&'f Signal, i128)) {
    let (little, big) = words(data);
    for signal in &frame.pdu.signals {
        f(signal, read(signal, little, big));
    }
}

/// Signal name -> raw value of every Signal of the Frame in `data`, in the PDU's order.
pub fn decode<'f>(frame: &'f Frame, data: &[u8]) -> Vec<(&'f str, i128)> {
    let mut out = Vec::with_capacity(frame.pdu.signals.len());
    decode_each(frame, data, |s, raw| out.push((s.name.as_str(), raw)));
    out
}

/// The data of a Frame: `length` bytes, each Signal at the value `value_of`
/// gives it, or at its `init`. A value is masked to the Signal's bits, so a
/// negative one is written in two's complement.
pub fn encode_with(frame: &Frame, mut value_of: impl FnMut(&Signal) -> Option<i128>) -> Vec<u8> {
    let (mut little, mut big) = (0u64, 0u64);
    for signal in &frame.pdu.signals {
        let l = signal.layout;
        let raw = value_of(signal).unwrap_or(signal.init);
        let bits = (raw as u64) & l.mask; // the low 64 bits of two's complement, masked
        if l.word == ByteOrder::Little {
            little |= bits << l.shift;
        } else {
            big |= bits << l.shift;
        }
    }
    let (l, b) = (little.to_le_bytes(), big.to_be_bytes());
    (0..frame.length as usize).map(|i| l[i] | b[i]).collect()
}

/// The data of a Frame with `values` (Signal name -> raw value); the other
/// Signals at their `init`. Names of no Signal of the Frame are ignored.
pub fn encode(frame: &Frame, values: &[(&str, i128)]) -> Vec<u8> {
    encode_with(frame, |s| values.iter().find(|(name, _)| *name == s.name).map(|&(_, v)| v))
}

/// A physical value: a number, or the name a `values` Conversion gives a raw value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Physical<'a> {
    Number(Number),
    Named(&'a str),
}

impl fmt::Display for Physical<'_> {
    /// As Python's `repr()` shows it, as in the Python netsim's messages.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Physical::Number(Number::Int(i)) => write!(f, "{i}"),
            Physical::Number(Number::Float(x)) => f.write_str(&pyfmt::float_repr(*x)),
            Physical::Named(name) => f.write_str(&pyfmt::str_repr(name)),
        }
    }
}

fn as_f64(n: Number) -> f64 {
    match n {
        // Through i64 when it fits: the same value (both round to nearest),
        // without i128's conversion in software.
        Number::Int(i) => match i64::try_from(i) {
            Ok(small) => small as f64,
            Err(_) => i as f64,
        },
        Number::Float(x) => x,
    }
}

/// a * b, as Python computes it: integers stay integers.
fn mul(a: Number, b: Number) -> Number {
    match (a, b) {
        (Number::Int(x), Number::Int(y)) => x.checked_mul(y).map(Number::Int).unwrap_or(Number::Float(x as f64 * y as f64)),
        _ => Number::Float(as_f64(a) * as_f64(b)),
    }
}

fn add(a: Number, b: Number) -> Number {
    match (a, b) {
        (Number::Int(x), Number::Int(y)) => x.checked_add(y).map(Number::Int).unwrap_or(Number::Float(x as f64 + y as f64)),
        _ => Number::Float(as_f64(a) + as_f64(b)),
    }
}

fn sub(a: Number, b: Number) -> Number {
    match (a, b) {
        (Number::Int(x), Number::Int(y)) => x.checked_sub(y).map(Number::Int).unwrap_or(Number::Float(x as f64 - y as f64)),
        _ => Number::Float(as_f64(a) - as_f64(b)),
    }
}

/// The physical value of a raw value of the Signal: `raw * factor + offset`
/// for a linear Conversion, the name a `values` Conversion gives it (the raw
/// value when it has none), the raw value without a Conversion.
pub fn physical(signal: &Signal, raw: i128) -> Physical<'_> {
    match &signal.conversion {
        None => Physical::Number(Number::Int(raw)),
        Some(Conversion::Linear { factor, offset, .. }) => Physical::Number(add(mul(Number::Int(raw), *factor), *offset)),
        Some(Conversion::Values(table)) => match table.iter().find(|(r, _)| *r == raw) {
            Some((_, name)) => Physical::Named(name),
            None => Physical::Number(Number::Int(raw)),
        },
    }
}

/// A physical value that gives no raw value of a Signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecError(pub String);

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CodecError {}

/// The raw value of a physical value of the Signal, the inverse of [`physical`]:
/// without a Conversion, or an integer for a `values` Conversion, it is the raw
/// value; for a linear one, `(value - offset) / factor` rounded to the nearest
/// integer, half to even (as Python's `round()`); a name of a `values`
/// Conversion gives its raw value.
pub fn raw(signal: &Signal, value: Physical<'_>) -> Result<i128, CodecError> {
    match (&signal.conversion, value) {
        (None, Physical::Number(Number::Int(i))) | (Some(Conversion::Values(_)), Physical::Number(Number::Int(i))) => Ok(i),
        (Some(Conversion::Linear { factor, offset, .. }), Physical::Number(n)) => {
            let quotient = as_f64(sub(n, *offset)) / as_f64(*factor);
            if !quotient.is_finite() {
                return Err(CodecError(format!("{}: {} gives no raw value", signal.name, value)));
            }
            Ok(quotient.round_ties_even() as i128)
        }
        (Some(Conversion::Values(table)), _) => match value {
            Physical::Named(name) => table
                .iter()
                .find(|(_, n)| n == name)
                .map(|(r, _)| *r)
                .ok_or_else(|| CodecError(format!("{} has no value named {}", signal.name, value))),
            _ => Err(CodecError(format!("{} has no value named {}", signal.name, value))),
        },
        (_, value) => Err(CodecError(format!("{}: {} is not a raw value", signal.name, value))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{Pdu, SendMode};

    #[test]
    fn an_integer_becomes_the_float_nearest_to_it() {
        let two_53 = 1i128 << 53;
        for i in [
            0,
            -1,
            two_53 + 1,
            -(two_53 + 1),
            i64::MAX as i128,
            i64::MIN as i128,
            i64::MAX as i128 + 1,
            i128::MAX,
        ] {
            assert_eq!(as_f64(Number::Int(i)).to_bits(), (i as f64).to_bits(), "{i}");
        }
    }

    fn signal(
        name: &str,
        start_bit: u32,
        bits: u32,
        byte_order: ByteOrder,
        signed: bool,
        init: i128,
        conversion: Option<Conversion>,
    ) -> Signal {
        Signal::new(name, start_bit, bits, byte_order, signed, init, conversion).unwrap()
    }

    fn frame(name: &str, length: u8, signals: Vec<Signal>) -> Frame {
        Frame {
            name: name.into(),
            bus: "Body".into(),
            id: 0x120,
            sender: "Door".into(),
            length,
            pdu: Pdu {
                name: name.into(),
                send: SendMode::Periodic,
                period_ms: Some(100),
                signals,
            },
        }
    }

    /// openEaC's Body network (testbed/networks/oem/body.star), by hand until
    /// networks load (step 3): DoorStatus and BcmCommand.
    fn door_status() -> Frame {
        let values = Conversion::Values(vec![(0, "closed".into()), (1, "open".into())]);
        let celsius = Conversion::Linear {
            factor: Number::Int(1),
            offset: Number::Int(0),
            unit: "degC".into(),
        };
        frame(
            "DoorStatus",
            8,
            vec![
                signal("DoorOpen", 0, 1, ByteOrder::Little, false, 0, Some(values)),
                signal("DoorLocked", 1, 1, ByteOrder::Little, false, 1, None),
                signal("DoorAngle", 16, 12, ByteOrder::Big, false, 0, None),
                signal("DoorTemp", 24, 8, ByteOrder::Little, true, -40, Some(celsius)),
            ],
        )
    }

    fn bcm_command() -> Frame {
        let speed = Conversion::Linear {
            factor: Number::Float(0.01),
            offset: Number::Int(0),
            unit: "km/h".into(),
        };
        frame(
            "BcmCommand",
            4,
            vec![
                signal("LockRequest", 0, 2, ByteOrder::Little, false, 0, None),
                signal("VehicleSpeed", 8, 16, ByteOrder::Little, false, 0, Some(speed)),
            ],
        )
    }

    #[test]
    fn initial_values() {
        assert_eq!(encode(&door_status(), &[])[..4], [0x02, 0x00, 0x00, 0xd8]);
    }

    #[test]
    fn little_big_endian_and_signed_signals() {
        let status = door_status();
        let values = [("DoorOpen", 1), ("DoorLocked", 1), ("DoorAngle", 0xABC), ("DoorTemp", -5)];
        let data = encode(&status, &values);
        assert_eq!(data[..4], [0x03, 0x0a, 0xbc, 0xfb]);
        assert_eq!(decode(&status, &data), values);
    }

    #[test]
    fn command() {
        assert_eq!(
            encode(&bcm_command(), &[("LockRequest", 2), ("VehicleSpeed", 0x1234)]),
            [0x02, 0x34, 0x12, 0x00]
        );
    }

    #[test]
    fn physical_values() {
        let command = bcm_command();
        let speed = &command.pdu.signals[1];
        assert_eq!(physical(speed, 5000), Physical::Number(Number::Float(50.0)));
        assert_eq!(raw(speed, Physical::Number(Number::Float(50.0))), Ok(5000));
        let status = door_status();
        let door_open = &status.pdu.signals[0];
        assert_eq!(physical(door_open, 1), Physical::Named("open"));
        assert_eq!(raw(door_open, Physical::Named("closed")), Ok(0));
        assert_eq!(physical(&status.pdu.signals[2], 7), Physical::Number(Number::Int(7)));
        assert_eq!(
            physical(&status.pdu.signals[3], 7),
            Physical::Number(Number::Int(7)),
            "an integer factor and offset give an integer"
        );
        assert_eq!(
            physical(door_open, 5),
            Physical::Number(Number::Int(5)),
            "a raw value without a name"
        );
        assert_eq!(
            raw(door_open, Physical::Named("ajar")).unwrap_err().to_string(),
            "DoorOpen has no value named 'ajar'"
        );
    }

    #[test]
    fn raw_rounds_half_to_even_as_python() {
        let half = signal(
            "H",
            0,
            8,
            ByteOrder::Little,
            false,
            0,
            Some(Conversion::Linear {
                factor: Number::Int(2),
                offset: Number::Int(0),
                unit: String::new(),
            }),
        );
        assert_eq!(raw(&half, Physical::Number(Number::Int(5))), Ok(2)); // 2.5 -> 2
        assert_eq!(raw(&half, Physical::Number(Number::Int(7))), Ok(4)); // 3.5 -> 4
    }

    #[test]
    fn the_motorola_rule() {
        let angle = signal("DoorAngle", 16, 12, ByteOrder::Big, false, 0, None);
        assert_eq!(signal_bits(&angle), [16, 17, 18, 19, 20, 21, 22, 23, 8, 9, 10, 11]);
        let early = signal("E", 6, 4, ByteOrder::Little, false, 0, None);
        assert_eq!(signal_bits(&early), [6, 7, 8, 9]);
    }

    #[test]
    fn signals_that_do_not_fit_in_8_bytes() {
        assert!(Signal::new("A", 60, 8, ByteOrder::Little, false, 0, None).is_err());
        assert!(
            Signal::new("B", 7, 9, ByteOrder::Big, false, 0, None).is_err(),
            "goes before the first byte"
        );
        assert!(Signal::new("C", 64, 1, ByteOrder::Big, false, 0, None).is_err());
        assert!(Signal::new("D", 0, 0, ByteOrder::Little, false, 0, None).is_err());
        assert!(Signal::new("E", 0, 64, ByteOrder::Little, false, 0, None).is_ok());
        assert!(Signal::new("F", 56, 64, ByteOrder::Big, false, 0, None).is_ok());
    }

    #[test]
    fn short_data_reads_as_zero() {
        let status = door_status();
        assert_eq!(
            decode(&status, &[0x01]),
            [("DoorOpen", 1), ("DoorLocked", 0), ("DoorAngle", 0), ("DoorTemp", 0)]
        );
    }

    #[test]
    fn sixty_four_bits() {
        let wide = frame("W", 8, vec![signal("U", 0, 64, ByteOrder::Little, false, 0, None)]);
        let data = encode(&wide, &[("U", u64::MAX as i128)]);
        assert_eq!(data, [0xFF; 8]);
        assert_eq!(decode(&wide, &data), [("U", u64::MAX as i128)]);
        let signed = frame("S", 8, vec![signal("S", 56, 64, ByteOrder::Big, true, 0, None)]);
        let data = encode(&signed, &[("S", -2)]);
        assert_eq!(data, [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE]);
        assert_eq!(decode(&signed, &data), [("S", -2)]);
    }
}
