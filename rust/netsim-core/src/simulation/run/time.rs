// SPDX-License-Identifier: Apache-2.0
//! Simulation time: the size of a Step, the pace, how far the clock may go, and
//! what a caller asks of it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{Inner, Simulation};
use crate::frame::Frame;
use crate::lock;
use crate::rest_of_bus::FrameSink;
use crate::simulation::SimulationError;

/// The size of a Step, unless asked otherwise.
pub const DEFAULT_STEP: Duration = Duration::from_millis(1);
/// An ECU ends each Step a few microseconds late: with smaller ones, it would
/// spend its time on that and not on its software.
pub const MIN_STEP: Duration = Duration::from_micros(100);
/// An ECU's `time_us` wraps: a longer Step would leave open when a Frame was sent.
pub const MAX_STEP: Duration = Duration::from_secs(30 * 60);

/// How fast simulation time passes. It changes no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// As fast as the computer can.
    Fastest,
    /// At most as fast as real time.
    RealTime,
}

/// How a Simulation's time passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimulationTime {
    /// The size of a Step: whole microseconds, from `MIN_STEP` to `MAX_STEP`.
    pub step: Duration,
    pub pace: Pace,
    /// The Simulation ends once this much time has passed in it. Whole microseconds.
    pub duration: Option<Duration>,
    /// It stands still once started, until `Simulation::run_until` lets it go on.
    pub held: bool,
}

impl Default for SimulationTime {
    fn default() -> Self {
        SimulationTime {
            step: DEFAULT_STEP,
            pace: Pace::Fastest,
            duration: None,
            held: false,
        }
    }
}

/// A Frame from outside, with the time it was sent (ns) and its bus.
pub(super) type Arrived = (u64, Arc<str>, Frame);

/// Frames of the Rest of Bus for the next Step, with their bus.
pub(super) type Sent = Arc<Mutex<Vec<(Arc<str>, Frame)>>>;

/// How far the clock may go (`Simulation::run_until`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hold {
    /// There is no clock: the Simulation has not started, or has ended.
    NoClock,
    /// Until the Simulation ends.
    Free,
    /// Until that time (ns), where it then stands still.
    Until(u64),
    /// It stands still.
    Stands,
}

/// What the Simulation keeps of its clock.
pub(super) struct TimeState {
    pub(super) step_ns: u64,
    pub(super) end_ns: Option<u64>,
    pub(super) pace: Mutex<Pace>,
    pub(super) now_ns: AtomicU64,
    pub(super) sent: Sent,
    /// From outside, not given yet.
    pub(super) arrived: Mutex<Vec<Arrived>>,
    /// The outside connection's clock could not go on.
    pub(super) broken: AtomicBool,
    pub(super) held: bool,
    /// What it has waited for longer than `SLOW_STEP`.
    pub(super) waits_for: Mutex<Option<String>>,
    /// A change is told through `Inner::stop_changed`, whose lock is taken first.
    pub(super) hold: Mutex<Hold>,
}

impl TimeState {
    pub(super) fn new(time: SimulationTime) -> Result<TimeState, SimulationError> {
        let whole = |d: Duration, what: &str| {
            let ns = u64::try_from(d.as_nanos())
                .ok()
                .filter(|ns| *ns > 0 && ns % 1000 == 0 && *ns < 1 << 62);
            ns.ok_or_else(|| SimulationError::Setup(format!("the {what} must be a whole number of microseconds, at least 1")))
        };
        let step_ns = whole(time.step, "size of a Step")?;
        if !(MIN_STEP..=MAX_STEP).contains(&time.step) {
            let text = "the size of a Step must be from 0.1 ms to 30 minutes";
            return Err(SimulationError::Setup(text.into()));
        }
        Ok(TimeState {
            step_ns,
            end_ns: time.duration.map(|d| whole(d, "duration")).transpose()?,
            pace: Mutex::new(time.pace),
            now_ns: AtomicU64::new(0),
            sent: Sent::default(),
            arrived: Mutex::default(),
            broken: AtomicBool::new(false),
            held: time.held,
            waits_for: Mutex::new(None),
            hold: Mutex::new(Hold::NoClock),
        })
    }

    pub(super) fn step(&self) -> Duration {
        Duration::from_nanos(self.step_ns)
    }

    /// Before the connection opens, and may receive.
    pub(super) fn reset(&self) {
        lock(&self.arrived).clear();
        self.broken.store(false, Ordering::Relaxed);
    }

    /// Keeps a Frame from outside for the Step after the one it was sent in.
    pub(super) fn arrived(&self, time_ns: u64, bus: Arc<str>, frame: Frame) {
        lock(&self.arrived).push((time_ns, bus, frame));
    }

    /// Where the Rest of Bus sends the Frames of a bus.
    pub(super) fn sink(&self, bus: &Arc<str>) -> Arc<dyn FrameSink> {
        Arc::new(ForNextStep {
            bus: bus.clone(),
            sent: self.sent.clone(),
        })
    }
}

struct ForNextStep {
    bus: Arc<str>,
    sent: Sent,
}

impl FrameSink for ForNextStep {
    fn send(&self, can_id: u32, data: &[u8]) {
        if let Some(frame) = Frame::new(can_id, data, 0, false) {
            lock(&self.sent).push((self.bus.clone(), frame));
        }
    }
}

impl Inner {
    pub(super) fn set_hold(&self, hold: Hold) {
        let stop = lock(&self.stop);
        *lock(&self.time.hold) = hold;
        drop(stop);
        self.stop_changed.notify_all();
    }
}

impl Simulation {
    /// The simulation time reached, from the last start.
    pub fn simulation_time(&self) -> Duration {
        Duration::from_nanos(self.inner.time.now_ns.load(Ordering::Relaxed))
    }

    /// The ECU Application the Simulation has waited for longer than 1 s,
    /// because it has not finished its Step (at a breakpoint, say); or the kind of
    /// its outside connection, when it waits for the outside tools.
    pub fn waits_for(&self) -> Option<String> {
        lock(&self.inner.time.waits_for).clone()
    }

    /// Whether the last run ended because the clock of its outside connection
    /// could not go on: a note says why.
    pub fn clock_broke(&self) -> bool {
        self.inner.time.broken.load(Ordering::Relaxed)
    }

    /// Runs until that simulation time, counted from the start, and stands
    /// still there: true once it does. What the ECUs sent and wrote on their
    /// consoles up to then has been told; what `set()` and `silence()` then
    /// change counts from there. False when the Simulation ended or was stopped
    /// before, or does not run. Where it stands at a later
    /// time already, it stays; of several callers, the latest time counts.
    ///
    /// It waits for ever for an ECU, and for a subscriber whose channel is full:
    /// one read by this same thread needs room for all that comes meanwhile.
    pub fn run_until(&self, time: Duration) -> bool {
        let sim = &self.inner;
        let state = &sim.time;
        let target = u64::try_from(time.as_nanos())
            .unwrap_or(u64::MAX)
            .div_ceil(1000)
            .saturating_mul(1000);
        let reached = || state.now_ns.load(Ordering::Relaxed) >= target;
        let mut stop = lock(&sim.stop);
        if *lock(&state.hold) == Hold::NoClock {
            return false;
        }
        {
            let mut hold = lock(&state.hold);
            *hold = match *hold {
                Hold::Stands if reached() => Hold::Stands,
                Hold::Until(other) => Hold::Until(other.max(target)), // another caller's
                _ => Hold::Until(target),
            };
        }
        sim.stop_changed.notify_all();
        loop {
            if matches!(*lock(&state.hold), Hold::Stands | Hold::NoClock) {
                return reached() && !*stop;
            }
            stop = sim.stop_changed.wait(stop).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Changes how fast simulation time passes, at any moment.
    pub fn set_pace(&self, pace: Pace) {
        *lock(&self.inner.time.pace) = pace;
        // taken and left: a clock about to wait has seen the pace, or is waiting
        drop(lock(&self.inner.stop));
        self.inner.stop_changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_and_a_duration_are_whole_microseconds() {
        let time = |step, duration| {
            TimeState::new(SimulationTime {
                step,
                duration,
                ..SimulationTime::default()
            })
        };
        assert!(time(DEFAULT_STEP, None).is_ok());
        assert!(time(Duration::ZERO, None).is_err());
        assert!(time(Duration::from_nanos(1500), None).is_err());
        assert!(time(DEFAULT_STEP, Some(Duration::ZERO)).is_err());
        assert!(time(Duration::MAX, None).is_err());
        assert!(time(Duration::from_micros(99), None).is_err());
        assert!(time(MAX_STEP, None).is_ok());
        assert!(time(MAX_STEP + MIN_STEP, None).is_err());
    }
}
