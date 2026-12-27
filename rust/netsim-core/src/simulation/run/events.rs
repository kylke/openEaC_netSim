// SPDX-License-Identifier: Apache-2.0
//! What a Simulation tells, and those it tells it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::info::{EcuInfo, SimState};
use crate::lock;
use crate::trace::Entry;

/// How often to look for room in the channel of a subscriber that is behind.
const ROOM_RETRY: Duration = Duration::from_micros(500);

/// What a Simulation tells its subscribers.
#[derive(Debug, Clone)]
pub enum Event {
    /// The Simulation changed state.
    Simulation(SimState),
    /// An ECU under test changed state, or who sends its Frames changed.
    Ecu(EcuInfo),
    /// A Frame, decoded.
    Trace(Entry),
    /// A line of a started ECU under test's console.
    Console { application: String, line: String },
    /// What a person running it should know. The text starts with
    /// `<application>: ` when it is about one ECU under test.
    Note { application: Option<String>, text: String },
    /// The subscriber was too far behind once the Simulation was stopped: this
    /// many events were lost before the next.
    Lagged(u64),
}

/// A subscriber's end: its events, until it unsubscribes or the Simulation is dropped.
pub struct Subscription {
    pub id: u64,
    pub events: Receiver<Arc<Event>>,
}

/// The Simulation's end of a [`Subscription`].
#[derive(Clone)]
struct Subscriber {
    id: u64,
    /// When it is full, the Simulation waits. Once stopped, it soon gives up:
    /// an event that does not fit is then lost, and counted in `missed`.
    sender: SyncSender<Arc<Event>>,
    missed: Arc<AtomicU64>,
    /// It unsubscribed: a Simulation that waits for it goes on.
    gone: Arc<AtomicBool>,
}

/// Those who follow a Simulation.
#[derive(Default)]
pub(super) struct Subscribers {
    /// Replaced, not changed, when one comes or goes: an event only clones the Arc.
    list: Mutex<Arc<Vec<Subscriber>>>,
    last_id: AtomicU64,
}

impl Subscribers {
    pub(super) fn add(&self, capacity: usize) -> Subscription {
        let (sender, events) = mpsc::sync_channel(capacity.max(1));
        let id = self.last_id.fetch_add(1, Ordering::Relaxed) + 1;
        let mut subscribers = lock(&self.list);
        let mut list = subscribers.to_vec();
        list.push(Subscriber {
            id,
            sender,
            missed: Arc::default(),
            gone: Arc::default(),
        });
        *subscribers = Arc::new(list);
        Subscription { id, events }
    }

    pub(super) fn remove(&self, id: u64) {
        self.remove_all(|s| s.id == id);
    }

    /// Gives them an event, in the order they came.
    pub(super) fn send(&self, event: Event, may_wait: impl Fn() -> bool) {
        let event = Arc::new(event);
        let subscribers = lock(&self.list).clone();
        let mut gone = Vec::new();
        for Subscriber {
            id,
            sender,
            missed,
            gone: left,
        } in subscribers.iter()
        {
            let id = *id;
            // taken, not read: two threads emitting at once report a loss once
            let lost = missed.swap(0, Ordering::Relaxed);
            if lost > 0 {
                match sender.try_send(Arc::new(Event::Lagged(lost))) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        missed.fetch_add(lost + 1, Ordering::Relaxed);
                        continue;
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        gone.push(id);
                        continue;
                    }
                }
            }
            let mut sent = sender.try_send(event.clone());
            // Simulation time can wait for a slow subscriber: every run then
            // gives each of them the same events, and the last Step is told whole.
            while matches!(sent, Err(TrySendError::Full(_))) && !left.load(Ordering::Relaxed) && may_wait() {
                std::thread::sleep(ROOM_RETRY);
                sent = sender.try_send(event.clone());
            }
            match sent {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    missed.fetch_add(1, Ordering::Relaxed);
                }
                Err(TrySendError::Disconnected(_)) => gone.push(id),
            }
        }
        if !gone.is_empty() {
            self.remove_all(|s| gone.contains(&s.id));
        }
    }

    fn remove_all(&self, gone: impl Fn(&Subscriber) -> bool) {
        let mut subscribers = lock(&self.list);
        for s in subscribers.iter().filter(|s| gone(s)) {
            s.gone.store(true, Ordering::Relaxed);
        }
        let kept: Vec<Subscriber> = subscribers.iter().filter(|s| !gone(s)).cloned().collect();
        *subscribers = Arc::new(kept);
    }
}
