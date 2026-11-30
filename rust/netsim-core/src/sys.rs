// SPDX-License-Identifier: Apache-2.0
//! The one call to the C library that std does not offer: sending a process
//! SIGTERM (std's `Child::kill` sends SIGKILL). std links the C library on
//! Linux already, so this needs no crate.

const SIGTERM: i32 = 15;

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Sends SIGTERM to a process; async-signal-safe.
pub(crate) fn terminate(pid: u32) {
    // SAFETY: kill(2) takes plain integers and touches no memory of ours. The
    // pid is one of our children, not yet reaped (its Child is still held).
    unsafe {
        kill(pid as i32, SIGTERM);
    }
}
