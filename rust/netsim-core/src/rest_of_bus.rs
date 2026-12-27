// SPDX-License-Identifier: Apache-2.0
//! The Rest of Bus (`docs/design/rest-of-bus.md`): the ECUs of a network
//! other than those under test, sending their Frames as the network says, in
//! simulation time.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::codec::encode_with;
use crate::network::{Frame, Network, SendMode};

/// Where the Rest of Bus sends a bus's Frames.
pub trait FrameSink: Send + Sync {
    fn send(&self, can_id: u32, data: &[u8]);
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
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Inner {
    fn frame(&self, i: usize) -> &Frame {
        &self.network.frames()[i]
    }

    /// Sends its `k`th Frame.
    fn send(&self, k: usize) {
        let f = self.frame(self.frames[k]);
        {
            let silent = lock(&self.silent);
            if !silent.is_empty() && silent.contains(&f.sender) {
                return;
            }
        }
        let data = {
            let values = lock(&self.values);
            let mut slots = self.slots[k].iter();
            encode_with(f, |_| slots.next().map(|&j| values[j]))
        };
        self.sinks[k].send(f.id, &data);
    }
}

/// When a Rest of Bus sends: the one who holds the clock calls `send_due` as
/// it moves on, on its own thread.
pub struct Schedule {
    inner: Arc<Inner>,
    /// Each periodic or mixed Frame: its place, its period and when it is due (ns).
    /// `None` before the first call.
    periodic: Option<Vec<(usize, u64, u64)>>,
}

impl Schedule {
    /// Sends the Frames due at `now_ns`. The first call is the start: every
    /// on-change Frame, then every periodic and mixed one. A later call sends
    /// each periodic or mixed one whose time has come, once.
    pub fn send_due(&mut self, now_ns: u64) {
        let inner = &self.inner;
        if self.periodic.is_none() {
            let mut periodic = Vec::new();
            for (k, &i) in inner.frames.iter().enumerate() {
                let pdu = &inner.frame(i).pdu;
                match pdu.period_ms.filter(|_| pdu.send != SendMode::OnChange) {
                    Some(period) => periodic.push((k, period as u64 * 1_000_000, now_ns)),
                    None if pdu.send == SendMode::OnChange => inner.send(k),
                    None => {}
                }
            }
            self.periodic = Some(periodic);
        }
        for (k, period, due) in self.periodic.iter_mut().flatten() {
            if *due <= now_ns {
                inner.send(*k);
                // a period shorter than a Step is sent once per Step
                *due += *period * ((now_ns - *due) / *period + 1);
            }
        }
    }
}

/// Plays every Frame that an ECU not under test sends on the buses it was
/// given: periodic and mixed Frames every `period_ms` from the start, on-change
/// Frames once at start, and on-change and mixed Frames again when `set()`
/// changes a Signal. A Frame carries its Signals' current values: the initial
/// ones until `set()` changes them.
pub struct RestOfBus {
    inner: Arc<Inner>,
}

impl RestOfBus {
    /// `ecus_under_test`: the ECUs it does not play; `sinks`: bus -> where
    /// to send; the other buses are not played.
    pub fn new<E: Into<String>, B: Into<String>>(
        network: Arc<Network>,
        ecus_under_test: impl IntoIterator<Item = E>,
        sinks: impl IntoIterator<Item = (B, Arc<dyn FrameSink>)>,
    ) -> RestOfBus {
        let under_test: HashSet<String> = ecus_under_test.into_iter().map(Into::into).collect();
        let by_bus: HashMap<String, Arc<dyn FrameSink>> = sinks.into_iter().map(|(b, s)| (b.into(), s)).collect();
        let frames: Vec<usize> = network
            .frames()
            .iter()
            .enumerate()
            .filter(|(_, f)| !under_test.contains(&f.sender) && by_bus.contains_key(&f.bus))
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
                            values[j] = s.init; // of a name given twice, the last one's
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
        let sinks = frames.iter().map(|&i| by_bus[&network.frames()[i].bus].clone()).collect();
        RestOfBus {
            inner: Arc::new(Inner {
                network,
                frames,
                sinks,
                values: Mutex::new(values),
                slot_of,
                slots,
                silent: Mutex::new(HashSet::new()),
            }),
        }
    }

    /// When it sends.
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
                self.inner.send(k);
            }
        }
        Ok(())
    }

    /// Stops sending that ECU's Frames until `resume`.
    pub fn silence(&self, ecu: &str) {
        lock(&self.inner.silent).insert(ecu.to_string());
    }

    /// Sends that ECU's Frames again, after `silence`.
    pub fn resume(&self, ecu: &str) {
        lock(&self.inner.silent).remove(ecu);
    }
}
