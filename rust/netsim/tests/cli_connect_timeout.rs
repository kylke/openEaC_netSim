// SPDX-License-Identifier: Apache-2.0
//! `--connect-timeout S` that is not a number of seconds is a usage error
//! (docs/user/cli.md: exit status 2), for a Simulation and for the GUI,
//! before anything is started or served.

use std::process::{Command, Output};

fn netsim(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_netsim")).args(args).output().unwrap()
}

fn refused(o: &Output) {
    assert_eq!(
        (o.status.code(), String::from_utf8_lossy(&o.stderr).as_ref()),
        (Some(2), "netsim: --connect-timeout must be a number of seconds\n")
    );
    assert!(o.stdout.is_empty());
}

#[test]
fn a_negative_or_endless_connect_timeout_is_refused() {
    for timeout in ["-1", "inf", "nan"] {
        let option = format!("--connect-timeout={timeout}");
        for command in ["trace", "rest-of-bus"] {
            refused(&netsim(&[command, "--manifest", "/nowhere/door.ecu.json", &option]));
        }
        refused(&netsim(&["gui", "--no-browser", "--port", "0", &option]));
    }
}

#[test]
fn a_connect_timeout_that_is_not_a_number_is_a_usage_error() {
    let o = netsim(&["trace", "--manifest", "/nowhere/door.ecu.json", "--connect-timeout", "soon"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--connect-timeout"));
}
