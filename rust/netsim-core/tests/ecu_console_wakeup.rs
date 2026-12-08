// SPDX-License-Identifier: Apache-2.0
//! `Ecu::wait_console` (docs/design/library-api.md) returns once a matching line
//! is printed, not at the end of its timeout.

use std::time::{Duration, Instant};

use netsim_core::ecu::Ecu;

const NO_CHANNELS: [(&str, &str); 0] = [];
const LONG: Duration = Duration::from_secs(20);

#[test]
fn wait_console_returns_when_the_line_is_printed() {
    let ecu = Ecu::new(["sh", "-c", "sleep 0.2; echo ready; sleep 30"], NO_CHANNELS)
        .spawn()
        .unwrap();
    let begin = Instant::now();
    assert_eq!(ecu.wait_console("^ready$", LONG).unwrap(), "ready");
    assert!(begin.elapsed() < LONG / 2, "returned after {:?}", begin.elapsed());
    ecu.stop();
}
