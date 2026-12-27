// SPDX-License-Identifier: Apache-2.0
//! Waiting for an ECU under test to finish its Step.

use std::time::{Duration, Instant};

use super::Inner;
use crate::ecu::Ecu;
use crate::lock;
use crate::step::WAIT_SLICE;

/// How long an ECU may take for a Step before a note names it.
pub(super) const SLOW_STEP: Duration = Duration::from_secs(1);

/// Waits for an ECU for as long as it takes, and says so when it is long.
pub(super) struct Patience<'a> {
    sim: &'a Inner,
    ecu: usize,
    process: Option<Ecu>,
    since: Instant,
    at_ns: u64,
    noted: bool,
}

impl Patience<'_> {
    pub(super) fn new(sim: &Inner, ecu: usize, process: Option<Ecu>, at_ns: u64) -> Patience<'_> {
        Patience {
            sim,
            ecu,
            process,
            since: Instant::now(),
            at_ns,
            noted: false,
        }
    }

    /// False when there is nothing to wait for any more.
    pub(super) fn wait(&mut self) -> bool {
        if self.sim.stopping() {
            return false;
        }
        let waited = self.since.elapsed();
        if waited >= WAIT_SLICE && self.process.as_ref().is_some_and(|p| p.poll().is_some()) {
            return false;
        }
        if waited >= SLOW_STEP && !self.noted {
            self.noted = true;
            self.waits_for(Some(self.sim.ecus[self.ecu].application.to_string()));
            let at = self.at_ns as f64 / 1e9;
            self.sim.note(
                Some(self.ecu),
                &format!("the Simulation waits for it, at {at:.6} s: it has not finished its Step"),
            );
        }
        true
    }

    fn waits_for(&self, what: Option<String>) {
        *lock(&self.sim.time.waits_for) = what;
    }

    pub(super) fn done(&self) {
        if self.noted {
            let waited = self.since.elapsed().as_secs_f64();
            self.sim.note(
                Some(self.ecu),
                &format!("finished its Step after {waited:.1} s: the Simulation goes on"),
            );
        }
    }
}

impl Drop for Patience<'_> {
    fn drop(&mut self) {
        if self.noted {
            self.waits_for(None);
        }
    }
}
