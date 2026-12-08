// SPDX-License-Identifier: Apache-2.0
//! `netsim show`'s text form (docs/design/networks.md, `netsim show`) where
//! openEaC's networks do not reach it: a PDU named apart from its Frame, and a
//! Signal no ECU receives.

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
