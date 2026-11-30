// SPDX-License-Identifier: Apache-2.0
//! Ctrl-C and SIGTERM stop a running Simulation. The handler only sets a flag
//! (all a signal handler may safely do); a thread turns it into `abort()`.
//! std links the C library on Linux already, so this needs no crate.

use std::sync::atomic::{AtomicBool, Ordering};

const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" {
    fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
}

extern "C" fn on_signal(_: i32) {
    STOP.store(true, Ordering::SeqCst);
}

/// From now on, Ctrl-C and SIGTERM set the flag `stop_requested` reads.
pub fn catch() {
    // SAFETY: signal(2) installs a handler that only stores to an atomic,
    // which is async-signal-safe.
    unsafe {
        signal(SIGINT, on_signal);
        signal(SIGTERM, on_signal);
    }
}

pub fn stop_requested() -> bool {
    STOP.load(Ordering::SeqCst)
}
