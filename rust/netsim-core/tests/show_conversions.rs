// SPDX-License-Identifier: Apache-2.0
//! How `netsim show` writes a linear Conversion (docs/design/networks.md,
//! `netsim show`): just the unit when the factor is 1 and the offset 0,
//! otherwise `raw*<factor>[+|-<offset>] <unit>`, the factor left out when 1
//! and the offset when 0.

mod common;

use common::{needs_openeac, network_star, TempDir};
use netsim_core::network;
use netsim_core::show::show_text;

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
