// SPDX-License-Identifier: Apache-2.0
//! The outside connection of a Simulation (`docs/design/simulation.md`, Outside
//! connections): opening it, what it receives, and closing it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::Inner;
use crate::connection::{ConnectionEvents, ConnectionKind, OutsideConnection, OutsideFrame, SetupConnection};
use crate::frame::{Frame, MAX_LENGTH};
use crate::lock;

/// The outside connection of the Simulation.
pub(super) struct Connection {
    pub(super) kind: Arc<dyn ConnectionKind>,
    pub(super) setup: SetupConnection,
    /// While the Simulation runs.
    pub(super) open: Mutex<Option<Arc<dyn OutsideConnection>>>,
    /// What arrived and is not simulated: (bus, what) -> how many.
    refused: Mutex<BTreeMap<(String, &'static str), u64>>,
}

impl Connection {
    pub(super) fn new(kind: Arc<dyn ConnectionKind>, setup: SetupConnection) -> Connection {
        Connection {
            kind,
            setup,
            open: Mutex::default(),
            refused: Mutex::default(),
        }
    }
}

impl Inner {
    /// Opens it, if there is one and nothing asked to stop.
    pub(super) fn open_connection(self: &Arc<Self>) -> Result<(), String> {
        let Some(c) = &self.connection else { return Ok(()) };
        if self.stopping() {
            return Ok(());
        }
        let kind = c.kind.name();
        lock(&c.refused).clear();
        let (on_frame, on_note) = (Arc::downgrade(self), Arc::downgrade(self));
        let label = kind.to_string();
        let events = ConnectionEvents::new(
            move |bus, frame| {
                if let Some(sim) = on_frame.upgrade() {
                    sim.received_outside(bus, frame);
                }
            },
            move |text| {
                if let Some(sim) = on_note.upgrade() {
                    sim.note(None, &format!("{label}: {text}"));
                }
            },
        );
        let open = c
            .kind
            .open(&c.setup, events, self.time.step())
            .map_err(|error| format!("{kind}: {error}"))?;
        *lock(&c.open) = Some(Arc::from(open));
        for shared in &c.setup.buses {
            let name = shared.outside_name();
            let renamed = if name == shared.bus { String::new() } else { format!(" as {name}") };
            self.note(None, &format!("{kind}: sharing bus {}{renamed}", shared.bus));
        }
        if !c.setup.ecus.is_empty() {
            self.note(None, &format!("{kind}: played outside: {}", c.setup.ecus.join(", ")));
        }
        Ok(())
    }

    pub(super) fn close_connection(&self) {
        let Some(c) = &self.connection else { return };
        // the lock is not held while it closes: a Frame may be on its way in
        let Some(open) = lock(&c.open).take() else { return };
        open.close();
        for ((bus, what), n) in lock(&c.refused).iter() {
            self.note(None, &format!("{}: bus {bus}: {n} dropped: {what}", c.kind.name()));
        }
    }

    /// A Frame from outside: for the clock to give. One that is not a classic
    /// CAN data frame is dropped and counted.
    fn received_outside(&self, bus: &str, frame: &OutsideFrame) {
        let (Some(c), Some(bus)) = (&self.connection, self.bus(bus)) else {
            return;
        };
        let highest = if frame.extended { 0x1fff_ffff } else { 0x7ff };
        let refused = if frame.fd || frame.data.len() > MAX_LENGTH {
            Some("a CAN FD frame, which netsim does not simulate")
        } else if frame.remote {
            Some("a remote frame, which netsim does not simulate")
        } else if frame.can_id > highest {
            Some("a Frame whose id is out of range")
        } else {
            None
        };
        if let Some(what) = refused {
            let n = {
                let mut counts = lock(&c.refused);
                let n = counts.entry((bus.to_string(), what)).or_insert(0);
                *n += 1;
                *n
            };
            if n == 1 {
                self.note(
                    None,
                    &format!("{}: bus {bus}: dropped {what} (later ones are only counted)", c.kind.name()),
                );
            }
            return;
        }
        if let Some(kept) = Frame::new(frame.can_id, frame.data, 0, frame.extended) {
            self.time.arrived(frame.time_ns, bus.clone(), kept);
        }
    }
}
