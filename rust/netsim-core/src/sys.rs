// SPDX-License-Identifier: Apache-2.0
//! The calls to the C library that std does not offer: sending a process
//! SIGTERM (std's `Child::kill` sends SIGKILL), keeping our files from a
//! command, and waiting until a pipe can be read or written. std links the C library on Linux already, so this
//! needs no crate.

use std::ffi::{c_int, c_long, c_short, c_uint, c_ulong};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::Duration;

const SIGTERM: c_int = 15;
/// Linux's values, the same on x86_64 and aarch64.
pub(crate) const O_NONBLOCK: i32 = 0o4000;
pub(crate) const ENXIO: i32 = 6;
const POLLIN: c_short = 1;
const POLLOUT: c_short = 4;
/// close_range(2): called by its number, as musl does not offer it.
const SYS_CLOSE_RANGE: c_long = 436;
const CLOSE_RANGE_CLOEXEC: c_uint = 4;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

extern "C" {
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn syscall(number: c_long, ...) -> c_long;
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

/// The command gets only its stdin, stdout and stderr of us. std's own files
/// are closed anyway, but not those of a library, such as SIL Kit's
/// connections: they would stay open when we are killed and the command is not.
/// Before Linux 5.11 it does nothing.
pub(crate) fn keep_our_files(command: &mut Command) {
    // SAFETY: between fork and exec only a system call is made, which takes
    // plain integers and only marks the files to be closed by exec.
    unsafe {
        command.pre_exec(|| {
            syscall(SYS_CLOSE_RANGE, 3 as c_uint, c_uint::MAX, CLOSE_RANGE_CLOEXEC);
            Ok(())
        });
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
