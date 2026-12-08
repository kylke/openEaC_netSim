// SPDX-License-Identifier: Apache-2.0
//! `netsim show` lists Frames bus by bus, in the network's order of buses, and
//! by id within a bus (docs/design/networks.md, `netsim show`), whatever order
//! the network declares them in.

mod common;

use common::{needs_openeac, network_star, TempDir};
use netsim_core::network;
use netsim_core::show::show_text;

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
