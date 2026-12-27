// SPDX-License-Identifier: Apache-2.0
//! A network as text: its Contributors, buses, ECUs, and Frames by bus and id
//! with their Signals; or as JSON, the whole value (origin, unset, filled).

use crate::network::{Conversion, Network, Number, Pdu, Signal};
use crate::pyfmt::format_g;
use crate::value::Value;

/// A number as the Trace writes it: an integer as it is, a float with 10
/// significant digits and no float noise (0.1 * 3 is 0.3, not 0.30000000000000004).
pub fn number_text(n: Number) -> String {
    match n {
        Number::Int(i) => i.to_string(),
        Number::Float(x) => format_g(x, 10),
    }
}

fn is(n: Number, value: f64) -> bool {
    match n {
        Number::Int(i) => i as f64 == value,
        Number::Float(x) => x == value,
    }
}

fn conversion_text(c: Option<&Conversion>) -> String {
    match c {
        None => String::new(),
        Some(Conversion::Values(values)) => {
            let names: Vec<String> = values.iter().map(|(raw, name)| format!("{raw}={name}")).collect();
            format!("values {}", names.join(" "))
        }
        Some(Conversion::Linear { factor, offset, unit }) => {
            let mut text = String::from("raw");
            if !is(*factor, 1.0) {
                text += &format!("*{}", number_text(*factor));
            }
            if !is(*offset, 0.0) {
                let (sign, magnitude) = match *offset {
                    Number::Int(i) => (if i > 0 { '+' } else { '-' }, Number::Int(i.abs())),
                    Number::Float(x) => (if x > 0.0 { '+' } else { '-' }, Number::Float(x.abs())),
                };
                text += &format!("{sign}{}", number_text(magnitude));
            }
            if text == "raw" {
                unit.clone()
            } else {
                format!("{text} {unit}").trim_end().to_string()
            }
        }
    }
}

fn receivers_text(s: &Signal) -> String {
    let parts: Vec<String> = s
        .receivers
        .iter()
        .map(|r| match r.timeout_ms {
            Some(t) => format!("{} (timeout {t} ms)", r.ecu),
            None => r.ecu.clone(),
        })
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("-> {}", parts.join(", "))
    }
}

fn send_text(pdu: &Pdu) -> String {
    match pdu.period_ms {
        Some(p) => format!("{} {p} ms", pdu.send.name()),
        None => pdu.send.name().to_string(),
    }
}

/// Rows of cells as lines with aligned columns (widths in characters).
fn table(rows: &[Vec<String>], indent: &str, lines: &mut Vec<String>) {
    let columns = rows[0].len();
    let widths: Vec<usize> = (0..columns)
        .map(|i| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0))
        .collect();
    for row in rows {
        let cells: Vec<String> = row.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}")).collect();
        lines.push(format!("{indent}{}", cells.join("  ")).trim_end().to_string());
    }
}

/// `netsim show`'s text.
pub fn show_text(network: &Network) -> String {
    let mut lines = vec![
        format!(
            "network {}  language {}  contributors: {}",
            network.name,
            network.language,
            network.contributors.join(", ")
        ),
        "buses".to_string(),
    ];
    let buses: Vec<Vec<String>> = network
        .buses()
        .iter()
        .map(|b| vec![b.name.clone(), format!("{} bit/s", b.bitrate)])
        .collect();
    if !buses.is_empty() {
        table(&buses, "  ", &mut lines);
    }
    lines.push("ECUs".to_string());
    let ecus: Vec<Vec<String>> = network
        .ecus()
        .iter()
        .map(|e| {
            let claimed = e
                .claimed_by
                .as_ref()
                .filter(|c| !c.is_empty())
                .map(|c| format!("claimed by {c}"))
                .unwrap_or_default();
            vec![e.name.clone(), e.origin.clone(), claimed]
        })
        .collect();
    if !ecus.is_empty() {
        table(&ecus, "  ", &mut lines);
    }
    lines.push("frames".to_string());
    for bus in network.buses() {
        let mut frames: Vec<_> = unique_frames(network).into_iter().filter(|f| f.bus == bus.name).collect();
        frames.sort_by_key(|f| f.id);
        for f in frames {
            lines.push(format!(
                "  {} 0x{:03x} {}  {} bytes  sender {}  {}",
                bus.name,
                f.id,
                f.name,
                f.length,
                f.sender,
                send_text(&f.pdu)
            ));
            if f.pdu.name != f.name {
                lines.push(format!("    pdu {}", f.pdu.name));
            }
            let rows: Vec<Vec<String>> = f
                .pdu
                .signals
                .iter()
                .map(|s| {
                    vec![
                        s.name.clone(),
                        format!("bit {}", s.start_bit),
                        format!("{} bit{}", s.bits, if s.bits != 1 { "s" } else { "" }),
                        match s.byte_order {
                            crate::network::ByteOrder::Little => "little".into(),
                            crate::network::ByteOrder::Big => "big".into(),
                        },
                        if s.signed { "signed".into() } else { "unsigned".into() },
                        format!("init {}", s.init),
                        conversion_text(s.conversion.as_ref()),
                        receivers_text(s),
                    ]
                })
                .collect();
            if !rows.is_empty() {
                table(&rows, "    ", &mut lines);
            }
        }
    }
    lines.join("\n") + "\n"
}

/// The Frames as Python's dict by name holds them: a name given twice keeps
/// its first place and its last Frame.
fn unique_frames(network: &Network) -> Vec<&crate::network::Frame> {
    let mut seen: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for f in network.frames() {
        if !seen.contains(&f.name.as_str()) {
            seen.push(&f.name);
            out.push(network.frame(&f.name).expect("a Frame of the network"));
        }
    }
    out
}

/// `netsim show --format json`: the value's name and the whole value.
pub fn show_json(network: &Network) -> String {
    let wrapper = Value::Dict(vec![
        (Value::Str("name".into()), Value::Str(network.name.clone())),
        (Value::Str("network".into()), network.value().clone()),
    ]);
    wrapper.to_json(2) + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_python_formats_them() {
        assert_eq!(number_text(Number::Float(0.01 * 5000.0)), "50");
        assert_eq!(number_text(Number::Float(0.1)), "0.1");
        assert_eq!(number_text(Number::Float(1e-5)), "1e-05");
        assert_eq!(number_text(Number::Float(12345678901.0)), "1.23456789e+10");
        assert_eq!(number_text(Number::Float(-40.5)), "-40.5");
        assert_eq!(number_text(Number::Int(-40)), "-40");
    }

    #[test]
    fn conversions_as_text() {
        let linear = |factor, offset, unit: &str| Conversion::Linear {
            factor,
            offset,
            unit: unit.into(),
        };
        assert_eq!(conversion_text(Some(&linear(Number::Int(1), Number::Int(0), "degC"))), "degC");
        assert_eq!(conversion_text(Some(&linear(Number::Float(1.0), Number::Float(0.0), ""))), "");
        assert_eq!(
            conversion_text(Some(&linear(Number::Float(0.5), Number::Int(-40), "degC"))),
            "raw*0.5-40 degC"
        );
        assert_eq!(conversion_text(Some(&linear(Number::Int(2), Number::Float(0.5), ""))), "raw*2+0.5");
        assert_eq!(
            conversion_text(Some(&Conversion::Values(vec![(0, "off".into()), (1, "on".into())]))),
            "values 0=off 1=on"
        );
    }
}
