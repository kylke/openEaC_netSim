// SPDX-License-Identifier: Apache-2.0
//! `BusChannel::send` at the length limit of a classic CAN frame
//! (spec/bus-channel.md section 4: `length` 0 to 8): 8 data bytes go out as
//! one frame record, 9 are refused before anything is written.

mod common;

use std::time::{Duration, Instant};

use common::{EcuSide, TempDir};
use netsim_core::channel::{BusChannel, ConnectOptions};

#[test]
fn eight_data_bytes_are_sent_and_nine_refused() {
    let dir = TempDir::new();
    let side = EcuSide::new(dir.join("can0.sock"));
    let channel = BusChannel::connect(&side.path, ConnectOptions::default()).unwrap();
    let error = channel.send(0x120, &[9; 9], false).expect_err("9 data bytes");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
    let sent = channel.send(0x120, &[1, 2, 3, 4, 5, 6, 7, 8], false).expect("8 data bytes");
    assert_eq!(sent.data(), [1, 2, 3, 4, 5, 6, 7, 8]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while side.frames().is_empty() {
        assert!(Instant::now() < deadline, "{:?}", side.received());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(side.frames(), [(0x120, vec![1, 2, 3, 4, 5, 6, 7, 8])], "only the frame of 8 bytes");
    channel.close();
}
