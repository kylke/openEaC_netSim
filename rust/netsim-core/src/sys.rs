// SPDX-License-Identifier: Apache-2.0
//! The calls to the C library that std does not offer: sending a process
//! SIGTERM (std's `Child::kill` sends SIGKILL), and waiting until a pipe can
//! be read or written. std links the C library on Linux already, so this
//! needs no crate.

use std::ffi::{c_int, c_short, c_ulong};
use std::time::Duration;

const SIGTERM: c_int = 15;
/// Linux's values, the same on x86_64 and aarch64.
pub(crate) const O_NONBLOCK: i32 = 0o4000;
pub(crate) const ENXIO: i32 = 6;
const POLLIN: c_short = 1;
const POLLOUT: c_short = 4;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

extern "C" {
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
}

/// Sends SIGTERM to a process; async-signal-safe.
pub(crate) fn terminate(pid: u32) {
    // SAFETY: kill(2) takes plain integers and touches no memory of ours. The
    // pid is one of our children, not yet reaped (its Child is still held).
    unsafe {
        kill(pid as i32, SIGTERM);
    }
}

/// Waits until `read` can be read or has ended, or `write` (if any) can be
/// written; at most `timeout`. False when neither came. The caller tries again
/// and sees which.
pub(crate) fn wait_ready(read: c_int, write: Option<c_int>, timeout: Duration) -> bool {
    let entry = |fd, events| PollFd { fd, events, revents: 0 };
    let mut fds = [entry(read, POLLIN), entry(write.unwrap_or(-1), POLLOUT)]; // -1: ignored
    let ms = timeout.as_millis().min(i32::MAX as u128) as c_int;
    // SAFETY: poll(2) reads and writes `fds`, an array of two pollfd that
    // outlives the call, and is told its length.
    unsafe { poll(fds.as_mut_ptr(), fds.len() as c_ulong, ms) > 0 }
}
