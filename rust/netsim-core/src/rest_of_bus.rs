// SPDX-License-Identifier: Apache-2.0
//! The Rest of Bus (`docs/design/rest-of-bus.md`): the ECUs of a network
//! other than those under test, sending their Frames as the network says. The
//! protocol gives the Bus Side no bus time, so periods run on the host clock,
//! and a host that falls more than a period behind skips the sends it missed.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::channel::BusChannel;
use crate::codec::encode_with;
use crate::network::{Frame, Network, SendMode};

/// Where the Rest of Bus sends a bus's Frames: a Bus Channel, or a router.
pub trait FrameSink: Send + Sync {
    fn send(&self, can_id: u32, data: &[u8]) -> io::Result<()>;
}

impl FrameSink for BusChannel {
    fn send(&self, can_id: u32, data: &[u8]) -> io::Result<()> {
        BusChannel::send(self, can_id, data, false).map(|_| ())
    }
}

/// What `RestOfBus::new` takes as a bus's sink: a `BusChannel` (as
/// `Ecu::channels()` gives them), or any `Arc<dyn FrameSink>`.
pub trait IntoFrameSink {
    fn into_frame_sink(self) -> Arc<dyn FrameSink>;
}

impl IntoFrameSink for BusChannel {
    fn into_frame_sink(self) -> Arc<dyn FrameSink> {
        Arc::new(self)
    }
}

impl IntoFrameSink for Arc<dyn FrameSink> {
    fn into_frame_sink(self) -> Arc<dyn FrameSink> {
        self
    }
}

/// When a periodic Frame sent at `due` goes out next: one period later, with
/// no drift; when the host fell more than a period behind, one period from
/// now (the missed sends are skipped, not sent as a burst).
pub fn next_due(due: Instant, period: Duration, now: Instant) -> Instant {
    let next = due + period;
    if next > now {
        next
    } else {
        now + period
    }
}

/// A Signal the Rest of Bus does not send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownSignal(pub String);

impl fmt::Display for UnknownSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} is not a Signal sent by the Rest of Bus", self.0)
    }
}

impl std::error::Error for UnknownSignal {}

struct Inner {
    network: Arc<Network>,
    /// Indexes of the Frames it sends, in the network's order.
    frames: Vec<usize>,
    /// Where each of those Frames goes, in the same order.
    sinks: Vec<Arc<dyn FrameSink>>,
    /// Each Signal's current raw value, by slot (one per Signal name)...
    values: Mutex<Vec<i128>>,
    /// ...the slot of each name...
    slot_of: HashMap<String, usize>,
    /// ...and the slots of each Frame's Signals, in the PDU's order: sending
    /// looks no name up.
    slots: Vec<Vec<usize>>,
    silent: Mutex<HashSet<String>>,
    stop: Mutex<bool>,
    stopped: Condvar,
    error: Mutex<Option<String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Inner {
    fn frame(&self, i: usize) -> &Frame {
        &self.network.frames()[i]
    }

    /// Sends its `k`th Frame.
    fn send(&self, k: usize) -> io::Result<()> {
        let f = self.frame(self.frames[k]);
        {
            let silent = lock(&self.silent);
            if !silent.is_empty() && silent.contains(&f.sender) {
                return Ok(());
            }
        }
        let data = {
            let values = lock(&self.values);
            let mut slots = self.slots[k].iter();
            encode_with(f, |_| slots.next().map(|&j| values[j]))
        };
        self.sinks[k].send(f.id, &data)
    }

    fn run(&self) -> io::Result<()> {
        for (k, &i) in self.frames.iter().enumerate() {
            if self.frame(i).pdu.send == SendMode::OnChange {
                self.send(k)?;
            }
        }
        let start = Instant::now();
        let mut periodic: Vec<(usize, Duration, Instant)> = self
            .frames
            .iter()
            .enumerate()
            .filter_map(|(k, &i)| {
                let pdu = &self.frame(i).pdu;
                let period = pdu.period_ms.filter(|_| pdu.send != SendMode::OnChange)?;
                Some((k, Duration::from_millis(period as u64), start))
            })
            .collect();
        loop {
            if *lock(&self.stop) {
                return Ok(());
            }
            for (k, period, due) in periodic.iter_mut() {
                let now = Instant::now();
                if now >= *due {
                    self.send(*k)?;
                    *due = next_due(*due, *period, now);
                }
            }
            let next = periodic
                .iter()
                .map(|p| p.2)
                .min()
                .unwrap_or_else(|| Instant::now() + Duration::from_millis(100));
            let stop = lock(&self.stop);
            let wait = next.saturating_duration_since(Instant::now());
            if !*stop && !wait.is_zero() {
                drop(self.stopped.wait_timeout(stop, wait).unwrap_or_else(|e| e.into_inner()));
            }
        }
    }
}

/// When a Rest of Bus that runs in simulation time sends: the one who holds
/// the clock calls `send_due` as it moves on, on its own thread.
pub struct Schedule {
    inner: Arc<Inner>,
    /// Each periodic Frame: its place, its period and when it is due (ns).
    /// `None` before the first call.
    periodic: Option<Vec<(usize, u64, u64)>>,
}

impl Schedule {
    /// Sends the Frames due at `now_ns`: at the first call, as a Rest of Bus
    /// that starts; then each periodic one whose time has come, once.
    pub fn send_due(&mut self, now_ns: u64) -> io::Result<()> {
        let inner = &self.inner;
        if self.periodic.is_none() {
            let mut periodic = Vec::new();
            for (k, &i) in inner.frames.iter().enumerate() {
                let pdu = &inner.frame(i).pdu;
                match pdu.period_ms.filter(|_| pdu.send != SendMode::OnChange) {
                    Some(period) => periodic.push((k, period as u64 * 1_000_000, now_ns)),
                    None if pdu.send == SendMode::OnChange => inner.send(k)?,
                    None => {}
                }
            }
            self.periodic = Some(periodic);
        }
        for (k, period, due) in self.periodic.iter_mut().flatten() {
            if *due <= now_ns {
                inner.send(*k)?;
                // a period shorter than a Step is sent once per Step
                *due += *period * ((now_ns - *due) / *period + 1);
            }
        }
        Ok(())
    }
}

/// Plays every Frame that an ECU not under test sends on the buses it was
/// given: periodic and mixed Frames every `period_ms` from the start, on-change
/// Frames once at start with their Signals' initial values, and on-change and
/// mixed Frames again when `set()` changes a Signal. Stopped when dropped.
pub struct RestOfBus {
    inner: Arc<Inner>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl RestOfBus {
    /// `ecus_under_test`: the ECUs it does not play; `channels`: bus -> where
    /// to send (`door.channels()` will do). Not started.
    pub fn new<E: Into<String>, B: Into<String>, S: IntoFrameSink>(
        network: Arc<Network>,
        ecus_under_test: impl IntoIterator<Item = E>,
        channels: impl IntoIterator<Item = (B, S)>,
    ) -> RestOfBus {
        let under_test: HashSet<String> = ecus_under_test.into_iter().map(Into::into).collect();
        let channels: HashMap<String, Arc<dyn FrameSink>> = channels.into_iter().map(|(b, c)| (b.into(), c.into_frame_sink())).collect();
        let frames: Vec<usize> = network
            .frames()
            .iter()
            .enumerate()
            .filter(|(_, f)| !under_test.contains(&f.sender) && channels.contains_key(&f.bus))
            .map(|(i, _)| i)
            .collect();
        let (mut values, mut slot_of) = (Vec::new(), HashMap::new());
        let slots = frames
            .iter()
            .map(|&i| {
                let signals = &network.frames()[i].pdu.signals;
                signals
                    .iter()
                    .map(|s| match slot_of.get(&s.name) {
                        Some(&j) => {
                            values[j] = s.init; // the last one's, as a dict keeps it
                            j
                        }
                        None => {
                            slot_of.insert(s.name.clone(), values.len());
                            values.push(s.init);
                            values.len() - 1
                        }
                    })
                    .collect()
            })
            .collect();
        let sinks = frames.iter().map(|&i| channels[&network.frames()[i].bus].clone()).collect();
        RestOfBus {
            inner: Arc::new(Inner {
                network,
                frames,
                sinks,
                values: Mutex::new(values),
                slot_of,
                slots,
                silent: Mutex::new(HashSet::new()),
                stop: Mutex::new(false),
                stopped: Condvar::new(),
                error: Mutex::new(None),
            }),
            thread: Mutex::new(None),
        }
    }

    /// Starts sending, on a thread of its own.
    pub fn start(self) -> io::Result<RestOfBus> {
        let inner = self.inner.clone();
        let thread = std::thread::Builder::new().name("rest-of-bus".into()).spawn(move || {
            if let Err(e) = inner.run() {
                *lock(&inner.error) = Some(e.to_string()); // the ECU side went away
            }
        })?;
        *lock(&self.thread) = Some(thread);
        Ok(self)
    }

    /// When it sends in simulation time, instead of `start()`.
    pub fn schedule(&self) -> Schedule {
        Schedule {
            inner: self.inner.clone(),
            periodic: None,
        }
    }

    /// The Frames it sends.
    pub fn frames(&self) -> Vec<&Frame> {
        self.inner.frames.iter().map(|&i| self.inner.frame(i)).collect()
    }

    /// Each Signal's current raw value.
    pub fn values(&self) -> HashMap<String, i128> {
        let values = lock(&self.inner.values);
        self.inner.slot_of.iter().map(|(name, &j)| (name.clone(), values[j])).collect()
    }

    /// What stopped the sending (a write error), if anything.
    pub fn error(&self) -> Option<String> {
        lock(&self.inner.error).clone()
    }

    /// Writes raw Signal values; on-change and mixed Frames go out (on this
    /// thread) when one of their Signals changes. A Signal it does not send
    /// refuses the whole call: no value changes.
    pub fn set(&self, values: &[(&str, i128)]) -> Result<(), UnknownSignal> {
        // All or nothing: a refused call must not keep values it never sent.
        if let Some((name, _)) = values.iter().find(|(name, _)| !self.inner.slot_of.contains_key(*name)) {
            return Err(UnknownSignal(name.to_string()));
        }
        let mut changed: HashSet<&str> = HashSet::new();
        {
            let mut current = lock(&self.inner.values);
            for (name, value) in values {
                let j = self.inner.slot_of[*name];
                let old = &mut current[j];
                if *old != *value {
                    if let Some(f) = self.inner.network.frame_of(name) {
                        changed.insert(&f.name);
                    }
                }
                *old = *value;
            }
        }
        for (k, &i) in self.inner.frames.iter().enumerate() {
            let f = self.inner.frame(i);
            if changed.contains(f.name.as_str()) && f.pdu.send != SendMode::Periodic {
                let _ = self.inner.send(k);
            }
        }
        Ok(())
    }

    /// Stops sending that ECU's Frames until `resume`.
    pub fn silence(&self, ecu: &str) {
        lock(&self.inner.silent).insert(ecu.to_string());
    }

    pub fn resume(&self, ecu: &str) {
        lock(&self.inner.silent).remove(ecu);
    }

    /// Stops the thread and waits for it.
    pub fn stop(&self) {
        *lock(&self.inner.stop) = true;
        self.inner.stopped.notify_all();
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
    }
}

impl Drop for RestOfBus {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_due_has_no_drift() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(next_due(t0 + ms(1000), ms(50), t0 + ms(1001)), t0 + ms(1050));
    }

    #[test]
    fn next_due_skips_missed_periods_instead_of_a_burst() {
        // The host stalled from 1.0 s to 1.3 s: next send one period after now, not at 1.05, 1.10...
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(next_due(t0 + ms(1000), ms(50), t0 + ms(1300)), t0 + ms(1350));
    }
}
