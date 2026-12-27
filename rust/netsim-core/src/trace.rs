// SPDX-License-Identifier: Apache-2.0
//! The Trace (`docs/design/trace.md`): each Frame seen on a Bus Channel,
//! decoded into its Signals. Frames an ECU under test sends ("rx") carry their
//! ECU time (time_us); Frames sent to it ("tx") carry none, so they show the
//! host time since the Trace started. So do Frames from outside tools ("ext").

use std::sync::Arc;
use std::time::Instant;

use crate::channel::Frame;
use crate::codec::{decode_signal, physical, Physical};
use crate::network::{Conversion, Network, Number};
use crate::pyfmt::{json_str, push_json_float};
use crate::show::number_text;

/// Who sent a Frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// An ECU under test.
    Rx,
    /// The Rest of Bus.
    Tx,
    /// An outside connection: which program sent it is not known.
    Ext,
}

impl Dir {
    pub fn name(self) -> &'static str {
        match self {
            Dir::Rx => "rx",
            Dir::Tx => "tx",
            Dir::Ext => "ext",
        }
    }
}

/// One entry of the Trace. Its Signals are kept raw, with the network to
/// name and convert them.
#[derive(Debug, Clone)]
pub struct Entry {
    pub dir: Dir,
    pub bus: Arc<str>,
    /// For rx, the ECU under test that sent it.
    pub ecu: Option<Arc<str>>,
    pub frame: Frame,
    /// The index of the network's Frame with that id on that bus, if any.
    pub network_frame: Option<usize>,
    /// The host time, in µs since the Trace started (rounded).
    pub host_us: i64,
    /// In a Simulation that runs in simulation time: when it was sent, in µs.
    pub sim_us: Option<u64>,
    /// Each Signal's raw value, in the PDU's order.
    pub raws: Vec<i128>,
    pub problem: Option<String>,
    network: Arc<Network>,
}

/// Microseconds from `start` to `at`, rounded half to even (Python's round()).
fn micros(start: Instant, at: Instant) -> i64 {
    let ns = if at >= start {
        (at - start).as_nanos() as f64
    } else {
        -((start - at).as_nanos() as f64)
    };
    (ns / 1000.0).round_ties_even() as i64
}

impl Entry {
    /// The entry of a Frame. `ecu`: for rx, the ECU under test that sent it;
    /// a network sender other than it is a problem.
    pub fn new(network: &Arc<Network>, dir: Dir, bus: Arc<str>, frame: Frame, ecu: Option<Arc<str>>, start: Instant) -> Entry {
        let ecu = if dir == Dir::Rx { ecu } else { None };
        let sender = ecu.clone();
        Entry::judged(network, dir, bus, frame, ecu, start, |s| sender.as_ref().is_none_or(|e| s == &**e))
    }

    /// The entry of a Frame from an outside connection. `ecus`: those played
    /// outside; any other network sender is a problem.
    pub fn outside(network: &Arc<Network>, bus: Arc<str>, frame: Frame, ecus: &[String], start: Instant) -> Entry {
        Entry::judged(network, Dir::Ext, bus, frame, None, start, |s| ecus.iter().any(|e| e == s))
    }

    /// `may_send`: whether that ECU of the network may have sent it.
    fn judged(
        network: &Arc<Network>,
        dir: Dir,
        bus: Arc<str>,
        frame: Frame,
        ecu: Option<Arc<str>>,
        start: Instant,
        may_send: impl Fn(&str) -> bool,
    ) -> Entry {
        let index = if frame.extended {
            None
        } else {
            network.frame_index_by_id(&bus, frame.can_id)
        };
        let mut problem = None;
        let mut raws = Vec::new();
        match index {
            None => problem = Some("unknown".to_string()),
            Some(i) => {
                let f = &network.frames()[i];
                if frame.data().len() != f.length as usize {
                    problem = Some(format!("length {}, expected {}", frame.data().len(), f.length));
                }
                if !may_send(&f.sender) {
                    let sent = format!("sent by {} in the network", f.sender);
                    problem = Some(match problem {
                        Some(p) => format!("{p}; {sent}"),
                        None => sent,
                    });
                }
                raws = f.pdu.signals.iter().map(|s| decode_signal(s, frame.data())).collect();
            }
        }
        Entry {
            dir,
            bus,
            ecu,
            host_us: micros(start, frame.host_time),
            sim_us: None,
            frame,
            network_frame: index,
            raws,
            problem,
            network: network.clone(),
        }
    }

    /// The same entry, at a simulation time.
    pub fn at(mut self, sim_us: u64) -> Entry {
        self.sim_us = Some(sim_us);
        self
    }

    /// The network's Frame, if known.
    pub fn network_frame(&self) -> Option<&crate::network::Frame> {
        self.network_frame.map(|i| &self.network.frames()[i])
    }

    /// For rx, the ECU time the Frame carries.
    pub fn time_us(&self) -> Option<u32> {
        (self.dir == Dir::Rx).then_some(self.frame.time_us)
    }

    /// The entry's text line.
    pub fn text(&self) -> String {
        let mut line = match self.dir {
            _ if self.sim_us.is_some() => format!("sim {:>10} us", self.sim_us.unwrap_or(0)),
            Dir::Rx => format!("ecu {:>10} us", self.frame.time_us),
            Dir::Tx | Dir::Ext => format!("host {:>9} us", self.host_us),
        };
        let id = if self.frame.extended {
            format!("0x{:08x}", self.frame.can_id)
        } else {
            format!("0x{:03x}", self.frame.can_id)
        };
        line += &format!("  {} {} {}", self.dir.name(), self.bus, id);
        match self.network_frame() {
            None => {
                let data = hex(self.frame.data());
                line += &format!("  {}", if data.is_empty() { "-" } else { &data });
            }
            Some(f) => {
                let signals: Vec<String> = f
                    .pdu
                    .signals
                    .iter()
                    .zip(&self.raws)
                    .map(|(s, raw)| {
                        let value = match physical(s, *raw) {
                            Physical::Number(n) => number_text(n),
                            Physical::Named(name) => name.to_string(),
                        };
                        match &s.conversion {
                            Some(Conversion::Linear { unit, .. }) if !unit.is_empty() => format!("{}={value} {unit}", s.name),
                            _ => format!("{}={value}", s.name),
                        }
                    })
                    .collect();
                line += &format!(" {}  {}", f.name, signals.join(" "));
            }
        }
        if let Some(problem) = &self.problem {
            line += &format!("  [{problem}]");
        }
        line.trim_end().to_string()
    }

    /// The entry as one JSON line, as Python's `json.dumps(entry)` writes it.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(256);
        self.write_json(&mut out);
        out
    }

    pub fn write_json(&self, out: &mut String) {
        use std::fmt::Write;
        let opt_str = |out: &mut String, s: Option<&str>| match s {
            Some(s) => json_str(s, out),
            None => out.push_str("null"),
        };
        out.push_str("{\"dir\": ");
        json_str(self.dir.name(), out);
        out.push_str(", \"bus\": ");
        json_str(&self.bus, out);
        out.push_str(", \"ecu\": ");
        opt_str(out, self.ecu.as_deref());
        let _ = write!(out, ", \"id\": {}, \"extended\": {}", self.frame.can_id, self.frame.extended);
        out.push_str(", \"name\": ");
        opt_str(out, self.network_frame().map(|f| f.name.as_str()));
        match self.time_us() {
            Some(t) => {
                let _ = write!(out, ", \"time_us\": {t}");
            }
            None => out.push_str(", \"time_us\": null"),
        }
        // Not both: the host time would make two equal runs differ.
        let _ = match self.sim_us {
            Some(t) => write!(out, ", \"sim_us\": {t}, \"data\": \""),
            None => write!(out, ", \"host_us\": {}, \"data\": \"", self.host_us),
        };
        push_hex(out, self.frame.data());
        out.push('"');
        out.push_str(", \"signals\": {");
        let signals = self.network_frame().map(|f| &f.pdu.signals[..]).unwrap_or(&[]);
        for (i, (s, raw)) in signals.iter().zip(&self.raws).enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            json_str(&s.name, out);
            out.push_str(": ");
            push_int(out, *raw);
        }
        out.push_str("}, \"physical\": {");
        for (i, (s, raw)) in signals.iter().zip(&self.raws).enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            json_str(&s.name, out);
            out.push_str(": ");
            match physical(s, *raw) {
                Physical::Number(Number::Int(n)) => push_int(out, n),
                Physical::Number(Number::Float(x)) => push_json_float(out, x),
                Physical::Named(name) => json_str(name, out),
            }
        }
        out.push_str("}, \"problem\": ");
        opt_str(out, self.problem.as_deref());
        out.push('}');
    }
}

/// An integer in decimal, as `Display` writes it. Values that fit in an i64
/// (every Signal of up to 63 bits, and most of 64) are written digit by digit:
/// `i128`'s `Display` is several times slower, and the Trace writes one per
/// Signal of every Frame.
fn push_int(out: &mut String, n: i128) {
    let Ok(n) = i64::try_from(n) else {
        use std::fmt::Write;
        let _ = write!(out, "{n}");
        return;
    };
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    let mut rest = n.unsigned_abs();
    loop {
        at -= 1;
        digits[at] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if n < 0 {
        out.push('-');
    }
    for &d in &digits[at..] {
        out.push(d as char);
    }
}

fn hex(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 2);
    push_hex(&mut out, data);
    out
}

fn push_hex(out: &mut String, data: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for b in data {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
}

#[cfg(test)]
mod tests {
    use super::push_int;

    #[test]
    fn integers_are_written_as_display_writes_them() {
        let values: [i128; 12] = [
            0,
            1,
            -1,
            9,
            10,
            -10,
            1234567890,
            i64::MAX as i128,
            i64::MIN as i128,
            i64::MAX as i128 + 1,
            i64::MIN as i128 - 1,
            i128::MIN,
        ];
        for n in values {
            let mut out = String::from("x");
            push_int(&mut out, n);
            assert_eq!(out, format!("x{n}"));
        }
    }
}
