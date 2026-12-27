// SPDX-License-Identifier: Apache-2.0
//! `netsim show`'s text form (docs/design/networks.md, `netsim show`) where
//! openEaC's networks do not reach it: a PDU named apart from its Frame, a
//! Signal no ECU receives, how a linear Conversion is written, and the order of
//! the Frames.

mod common;

use common::{needs_openeac, network_star, TempDir};
use netsim_core::network;
use netsim_core::show::show_text;

#[test]
fn a_pdu_named_apart_and_a_signal_without_receivers() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let file = tmp.write(
        "net.star",
        &format!(
            r#"load("{}", "bus", "frame", "network", "pdu", "signal")
NET = network(language = 1, contributor = "oem", buses = [bus(name = "Body")], ecus = ["Door", "Bcm"], frames = [
    frame(name = "Status", bus = "Body", id = 0x120, sender = "Door", length = 1, pdu = pdu(name = "StatusPdu", period_ms = 100, signals = [
        signal(name = "Open", start_bit = 0, bits = 1, receivers = ["Bcm"]),
        signal(name = "Spare", start_bit = 1, bits = 3),
    ])),
])
"#,
            network_star(&openeac).display()
        ),
    );
    let text = show_text(&network::load(&file, None).unwrap());
    let lines: Vec<&str> = text.lines().skip_while(|l| *l != "frames").skip(1).collect();
    assert_eq!(
        lines,
        [
            "  Body 0x120 Status  1 bytes  sender Door  periodic 100 ms",
            "    pdu StatusPdu",
            "    Open   bit 0  1 bit   little  unsigned  init 0    -> Bcm",
            "    Spare  bit 1  3 bits  little  unsigned  init 0",
        ],
        "{text}"
    );
}

// A linear Conversion: just the unit when the factor is 1 and the offset 0,
// otherwise `raw*<factor>[+|-<offset>] <unit>`, the factor left out when 1
// and the offset when 0

#[test]
fn a_linear_conversion_shows_its_factor_and_signed_offset() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let file = tmp.write(
        "net.star",
        &format!(
            r#"load("{}", "bus", "frame", "linear", "network", "signal")
NET = network(language = 1, contributor = "oem", buses = [bus(name = "Body")], ecus = ["Door", "Bcm"], frames = [
    frame(name = "Status", bus = "Body", id = 0x120, sender = "Door", period_ms = 100, signals = [
        signal(name = "Plus1", start_bit = 0, bits = 8, conversion = linear(offset = 1, unit = "V")),
        signal(name = "Temp", start_bit = 8, bits = 8, conversion = linear(factor = 2, offset = -40, unit = "degC")),
        signal(name = "Half", start_bit = 16, bits = 8, conversion = linear(factor = 0.5, offset = 0.25)),
        signal(name = "Speed", start_bit = 24, bits = 8, conversion = linear(unit = "km/h")),
    ]),
])
"#,
            network_star(&openeac).display()
        ),
    );
    let text = show_text(&network::load(&file, None).unwrap());
    let line = |name: &str| {
        text.lines()
            .find(|l| l.trim_start().starts_with(&format!("{name} ")))
            .unwrap_or_else(|| panic!("{text}"))
            .to_string()
    };
    for (signal, conversion) in [
        ("Plus1", "  raw+1 V"),
        ("Temp", "  raw*2-40 degC"),
        ("Half", "  raw*0.5+0.25"),
        ("Speed", "  km/h"),
    ] {
        assert!(
            line(signal).trim_end().ends_with(conversion),
            "{signal}: {:?}\n{text}",
            line(signal)
        );
    }
}

// Frames: bus by bus, in the network's order of buses, and by id within a bus,
// whatever order the network declares them in

#[test]
fn frames_are_listed_bus_by_bus_then_by_id() {
    let Some(openeac) = needs_openeac() else { return };
    let tmp = TempDir::new();
    let file = tmp.write(
        "net.star",
        &format!(
            r#"load("{}", "bus", "frame", "network", "signal")
def _f(name, bus, id):
    return frame(name = name, bus = bus, id = id, sender = "Door", send = "on_change", signals = [signal(name = name + "S", start_bit = 0, bits = 1)])
NET = network(language = 1, contributor = "oem", buses = [bus(name = "Chassis"), bus(name = "Body")], ecus = ["Door", "Bcm"], frames = [
    _f("BodyLate", "Body", 0x300),
    _f("ChassisLate", "Chassis", 0x250),
    _f("BodyEarly", "Body", 0x120),
    _f("ChassisEarly", "Chassis", 0x010),
])
"#,
            network_star(&openeac).display()
        ),
    );
    let text = show_text(&network::load(&file, None).unwrap());
    let frames: Vec<&str> = text
        .lines()
        .skip_while(|l| *l != "frames")
        .skip(1)
        .filter(|l| l.starts_with("  ") && !l.starts_with("    "))
        .map(|l| l.split_whitespace().nth(2).unwrap())
        .collect();
    assert_eq!(frames, ["ChassisEarly", "ChassisLate", "BodyEarly", "BodyLate"], "{text}");
}
