// SPDX-License-Identifier: Apache-2.0
//! `netsim gui --port N` on a port already in use is a usage error
//! (docs/user/cli.md, `netsim gui`): exit status 2, and a note naming the port.

use std::net::TcpListener;
use std::process::Command;
use std::time::Duration;

#[test]
fn a_port_already_in_use_is_a_usage_error() {
    let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_netsim"))
        .args(["gui", "--port", &port.to_string(), "--no-browser"])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // It must refuse at once; were it serving, it would wait for a signal.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("netsim gui is serving on a port already in use");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let o = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.starts_with(&format!("netsim: cannot serve on 127.0.0.1:{port}: ")), "{err}");
    assert!(err.trim_end().ends_with("(choose another with --port)"), "{err}");
    drop(taken);
}
