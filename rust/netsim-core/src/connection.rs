// SPDX-License-Identifier: Apache-2.0
//! Outside connections (adr/0006, `docs/design/simulation.md`): how a
//! Simulation shares some of its buses with programs or hardware outside it.
//! This module knows no kind of connection: each kind is a crate of its own,
//! which implements [`ConnectionKind`] and [`OutsideConnection`].

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value as Json};

/// A bus of the network that a connection shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedBus {
    pub bus: String,
    /// Its name outside; `None`: the same.
    pub name: Option<String>,
}

impl SharedBus {
    /// The bus's name outside.
    pub fn outside_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.bus)
    }
}

/// An outside connection of a setup, as a Simulation file saves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupConnection {
    /// The name of its [`ConnectionKind`].
    pub kind: String,
    pub buses: Vec<SharedBus>,
    /// The ECUs of the network played outside: the Rest of Bus leaves them out.
    pub ecus: Vec<String>,
    /// The fields that only its kind knows, checked by it.
    pub settings: Map<String, Json>,
}

/// A Frame that arrives from outside, as its kind of connection got it. The
/// Simulation decides whether a Bus Channel can carry it.
#[derive(Debug, Clone, Copy)]
pub struct OutsideFrame<'a> {
    pub can_id: u32,
    /// A 29-bit identifier.
    pub extended: bool,
    pub remote: bool,
    /// A CAN FD or CAN XL frame.
    pub fd: bool,
    pub data: &'a [u8],
    /// When it was sent, on the connection's clock: only for a Simulation that follows it.
    pub time_ns: u64,
}

type OnFrame = dyn Fn(&str, &OutsideFrame) + Send + Sync;
type OnNote = dyn Fn(&str) + Send + Sync;

/// What an open connection tells its Simulation, from any thread.
#[derive(Clone)]
pub struct ConnectionEvents {
    on_frame: Arc<OnFrame>,
    on_note: Arc<OnNote>,
}

impl ConnectionEvents {
    pub fn new(
        on_frame: impl Fn(&str, &OutsideFrame) + Send + Sync + 'static,
        on_note: impl Fn(&str) + Send + Sync + 'static,
    ) -> ConnectionEvents {
        ConnectionEvents {
            on_frame: Arc::new(on_frame),
            on_note: Arc::new(on_note),
        }
    }

    /// A Frame arrived on a bus (the network's name of it). Frames the
    /// connection itself sent must not come back here.
    pub fn received(&self, bus: &str, frame: &OutsideFrame) {
        (self.on_frame)(bus, frame);
    }

    /// Something the person running the Simulation should know.
    pub fn note(&self, text: &str) {
        (self.on_note)(text);
    }
}

/// A kind of outside connection. A front end gives the Simulation the kinds it has.
pub trait ConnectionKind: Send + Sync {
    /// The `kind` of a Simulation file.
    fn name(&self) -> &str;

    /// Refuses settings that are wrong, without connecting to anything.
    fn check(&self, setup: &SetupConnection) -> Result<(), String>;

    /// Joins the buses. An error stops the Simulation from starting.
    fn open(&self, setup: &SetupConnection, events: ConnectionEvents) -> Result<Box<dyn OutsideConnection>, String>;

    /// Whether a Simulation in simulation time can follow its clock
    /// (adr/0007): `open_with_clock` works.
    fn has_clock(&self) -> bool {
        false
    }

    /// As `open`, for a Simulation in simulation time: it follows the clock the
    /// outside tools share, in steps of `step` from 0 (`OutsideConnection::next_step`).
    fn open_with_clock(
        &self,
        _setup: &SetupConnection,
        _events: ConnectionEvents,
        _step: Duration,
    ) -> Result<Box<dyn OutsideConnection>, String> {
        Err("it has no clock to follow".into())
    }
}

/// How waiting for the next step of a shared clock ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextStep {
    /// The Simulation may run that step. All that was sent outside before it
    /// began has been `received`.
    Started,
    /// The outside ended the run for all.
    Ended,
    /// The run cannot go on: why.
    Broken(String),
    /// `go_on` said no.
    GaveUp,
}

/// An open connection.
pub trait OutsideConnection: Send + Sync {
    /// Sends a Frame on a bus (the network's name of it), on a thread of that
    /// bus's own: it may wait.
    fn send(&self, bus: &str, can_id: u32, data: &[u8], extended: bool) -> Result<(), String>;

    /// Opened with a clock: says that the Simulation has finished its step, if it
    /// runs one, and waits until it may run the next, asking `go_on` now and
    /// then. What the first step waits for is for the connection to note.
    fn next_step(&self, _go_on: &mut dyn FnMut() -> bool) -> NextStep {
        NextStep::Broken("it has no clock to follow".into())
    }

    /// Leaves the buses. Nothing is received once it returns, and `send` does
    /// nothing.
    fn close(&self);
}
