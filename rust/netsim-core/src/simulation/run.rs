// SPDX-License-Identifier: Apache-2.0
//! A running Simulation: its ECUs under test, the Rest of Bus and the events
//! (`docs/design/simulation.md`). The clock ([`clock`]) runs them all, and
//! carries the Frames between them.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod clock;
mod events;
mod info;
mod outside;
mod patience;
mod time;
mod under_test;

pub use events::{Event, Subscription};
pub use info::{EcuInfo, EcuState, Failure, FramesSentBy, SimState, SimulationInfo};
pub use time::{Pace, SimulationTime, MAX_STEP, MIN_STEP};

use self::events::Subscribers;
use self::outside::Connection;
use self::time::TimeState;
use self::under_test::{EcuRun, EcuUnderTest, Stepped};
use super::SimulationError;
use crate::connection::{ConnectionKind, SetupConnection};
use crate::lock;
use crate::manifest::EcuManifest;
use crate::network::Network;
use crate::rest_of_bus::{RestOfBus, UnknownSignal};

/// How long after a stop a subscriber that is behind is still waited for, in all.
const STOP_PATIENCE: Duration = Duration::from_secs(1);

/// Where a Frame came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Node {
    /// An ECU under test, by its index.
    Ecu(usize),
    /// The outside connection.
    Outside,
}

struct Inner {
    network: Arc<Network>,
    rest_of_bus: bool,
    connect_timeout: Duration,
    ecus: Vec<EcuUnderTest>,
    connection: Option<Connection>,
    time: TimeState,
    /// In the network's order.
    buses: Vec<Arc<str>>,
    state: Mutex<SimState>,
    rest: Mutex<Option<RestOfBus>>,
    subscribers: Subscribers,
    /// Held by start() and stop().
    run_lock: Mutex<()>,
    stop: Mutex<bool>,
    /// When it was first asked to stop.
    stopped_at: Mutex<Option<Instant>>,
    stop_changed: Condvar,
    ended: Mutex<bool>,
    ended_changed: Condvar,
    clock: Mutex<Option<JoinHandle<()>>>,
}

impl Inner {
    /// Gives it to every subscriber, waiting for one that is behind; once
    /// stopped, no longer than `STOP_PATIENCE` in all.
    fn emit(&self, event: Event) {
        let may_wait = || lock(&self.stopped_at).is_none_or(|at| at.elapsed() < STOP_PATIENCE);
        self.subscribers.send(event, may_wait);
    }

    fn note(&self, ecu: Option<usize>, text: &str) {
        let (application, text) = match ecu {
            Some(i) => {
                let app = self.ecus[i].application.to_string();
                let text = format!("{app}: {text}");
                (Some(app), text)
            }
            None => (None, text.to_string()),
        };
        self.emit(Event::Note { application, text });
    }

    fn set_state(&self, state: SimState) {
        *lock(&self.state) = state;
        self.emit(Event::Simulation(state));
    }

    fn bus(&self, name: &str) -> Option<&Arc<str>> {
        self.buses.iter().find(|b| ***b == *name)
    }

    fn stopping(&self) -> bool {
        *lock(&self.stop)
    }

    /// Makes the Rest of Bus, for the clock to run: it plays every ECU but those
    /// under test that `started` and those played outside, whether a tool plays
    /// these or not. Notes say what it does not play, and which ECU under test it plays.
    fn play_rest_of_bus(&self, started: &[Stepped]) {
        let outside = self.connection.as_ref().map(|c| &c.setup);
        let shared = |bus: &str| outside.is_some_and(|s| s.buses.iter().any(|b| b.bus == bus));
        let (played, idle): (Vec<&Arc<str>>, Vec<&Arc<str>>) = self
            .buses
            .iter()
            .partition(|bus| started.iter().any(|e| e.is_on(bus)) || shared(bus));
        let mut not_played: Vec<String> = Vec::new();
        for (i, e) in self.ecus.iter().enumerate() {
            if e.state() == EcuState::Running {
                not_played.push(e.ecu.to_string());
            } else if e.manifest.channels.iter().any(|c| played.iter().any(|b| ***b == *c.bus)) {
                // only where something runs (a note below names the other buses)
                lock(&e.run).frames_sent_by = Some(FramesSentBy::RestOfBus);
                self.emit_ecu(i);
                self.note(Some(i), &format!("not running: the Rest of Bus plays ECU {}", e.ecu));
            }
        }
        for bus in idle {
            self.note(None, &format!("bus {bus} has no ECU under test running: its Frames are not played"));
        }
        if let Some(c) = &self.connection {
            let kind = c.kind.name();
            for ecu in &c.setup.ecus {
                for bus in played.iter().filter(|b| !shared(b)) {
                    if self.network.sent_by(ecu).any(|f| *f.bus == ***bus) {
                        let text = format!("{kind}: {ecu} is not played on bus {bus}, which {kind} does not share");
                        self.note(None, &text);
                    }
                }
            }
            not_played.extend(c.setup.ecus.iter().cloned());
        }
        let sinks = played.iter().map(|b| (b.to_string(), self.time.sink(b)));
        *lock(&self.rest) = Some(RestOfBus::new(self.network.clone(), not_played, sinks));
    }

    fn set_ended(&self, ended: bool) {
        *lock(&self.ended) = ended;
        self.ended_changed.notify_all();
    }

    fn abort(&self) {
        lock(&self.stopped_at).get_or_insert_with(Instant::now);
        *lock(&self.stop) = true;
        self.stop_changed.notify_all();
        for e in &self.ecus {
            let run = lock(&e.run);
            if run.state == Some(EcuState::Starting) {
                if let Some(process) = &run.process {
                    process.terminate();
                }
            }
        }
    }
}

/// Runs its ECUs under test and the Rest of Bus, and tells its subscribers
/// what happens. Stopped when dropped.
pub struct Simulation {
    inner: Arc<Inner>,
}

impl Simulation {
    /// A stopped Simulation of these ECU Manifests (each with whether to attach
    /// to it). An ECU whose manifest has no command is always attached to.
    /// Without outside connections: `SimulationSetup::create_with` makes one
    /// that has them. Fails when its times are not possible.
    pub fn in_simulation_time(
        network: Network,
        ecus: Vec<(EcuManifest, bool)>,
        rest_of_bus: bool,
        connect_timeout: Duration,
        time: SimulationTime,
    ) -> Result<Simulation, SimulationError> {
        Simulation::with_connection(network, ecus, rest_of_bus, connect_timeout, time, None)
    }

    /// As `in_simulation_time`, following the clock of the outside connection, if
    /// there is one. That is not checked here.
    pub(super) fn with_connection(
        network: Network,
        ecus: Vec<(EcuManifest, bool)>,
        rest_of_bus: bool,
        connect_timeout: Duration,
        time: SimulationTime,
        connection: Option<(Arc<dyn ConnectionKind>, SetupConnection)>,
    ) -> Result<Simulation, SimulationError> {
        let time = TimeState::new(time)?;
        let inner = Inner {
            buses: network.buses().iter().map(|b| Arc::from(b.name.as_str())).collect(),
            ecus: ecus.into_iter().map(|(m, attach)| EcuUnderTest::new(m, attach)).collect(),
            connection: connection.map(|(kind, setup)| Connection::new(kind, setup)),
            network: Arc::new(network),
            time,
            rest_of_bus,
            connect_timeout,
            state: Mutex::new(SimState::Stopped),
            rest: Mutex::new(None),
            subscribers: Subscribers::default(),
            run_lock: Mutex::new(()),
            stop: Mutex::new(false),
            stopped_at: Mutex::new(None),
            stop_changed: Condvar::new(),
            ended: Mutex::new(false),
            ended_changed: Condvar::new(),
            clock: Mutex::new(None),
        };
        Ok(Simulation { inner: Arc::new(inner) })
    }

    pub fn network(&self) -> &Arc<Network> {
        &self.inner.network
    }

    pub fn state(&self) -> SimState {
        *lock(&self.inner.state)
    }

    pub fn rest_of_bus(&self) -> bool {
        self.inner.rest_of_bus
    }

    /// Each ECU under test, in the setup's order.
    pub fn ecus(&self) -> Vec<EcuInfo> {
        self.inner.ecus.iter().map(|e| e.info(&lock(&e.run))).collect()
    }

    /// The console lines kept for an ECU under test (the last 200).
    pub fn console(&self, application: &str) -> Vec<String> {
        self.inner
            .ecus
            .iter()
            .find(|e| &*e.application == application)
            .map(|e| lock(&e.run).console.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// The names of the Frames the Rest of Bus sends, while it runs; `None`
    /// when it does not run.
    pub fn played_frames(&self) -> Option<Vec<String>> {
        lock(&self.inner.rest)
            .as_ref()
            .map(|r| r.frames().iter().map(|f| f.name.clone()).collect())
    }

    /// Sets raw Signal values of the Rest of Bus ([`RestOfBus::set`]). While it
    /// does not run, it sends no Signal: each is unknown.
    pub fn set(&self, values: &[(&str, i128)]) -> Result<(), UnknownSignal> {
        match (&*lock(&self.inner.rest), values.first()) {
            (Some(rest), _) => rest.set(values),
            (None, Some((name, _))) => Err(UnknownSignal(name.to_string())),
            (None, None) => Ok(()),
        }
    }

    /// The Rest of Bus stops sending that ECU's Frames until `resume`.
    pub fn silence(&self, ecu: &str) {
        if let Some(rest) = &*lock(&self.inner.rest) {
            rest.silence(ecu);
        }
    }

    pub fn resume(&self, ecu: &str) {
        if let Some(rest) = &*lock(&self.inner.rest) {
            rest.resume(ecu);
        }
    }

    pub fn info(&self) -> SimulationInfo {
        let n = &self.inner.network;
        SimulationInfo {
            state: self.state(),
            network_name: n.name.clone(),
            contributors: n.contributors.clone(),
            buses: n.buses().iter().map(|b| b.name.clone()).collect(),
            rest_of_bus: self.inner.rest_of_bus,
            ecus: self.ecus(),
        }
    }

    /// Every later event, through a channel of `capacity` events. The
    /// Simulation, `start()` included, waits until the channel has room, so none
    /// is lost; only one that stops waits no longer than a second for it: what
    /// does not fit then is lost, and counted by an `Event::Lagged`.
    pub fn subscribe(&self, capacity: usize) -> Subscription {
        self.inner.subscribers.add(capacity)
    }

    /// Stops sending to a subscriber: its channel then ends.
    pub fn unsubscribe(&self, id: u64) {
        self.inner.subscribers.remove(id);
    }

    /// Opens the outside connection, starts (or attaches to) each ECU under
    /// test in turn, then the clock, which plays the Rest of Bus. Returns once
    /// all are started; an ECU that cannot start is failed, and the others run
    /// on. Fails when not stopped, and when the outside connection cannot be
    /// opened: a note then says why, and the Simulation is stopped again.
    pub fn start(&self) -> Result<(), SimulationError> {
        let sim = &self.inner;
        let _running = lock(&sim.run_lock);
        let state = self.state();
        if state != SimState::Stopped {
            return Err(SimulationError::Setup(format!("the Simulation is {}", state.name())));
        }
        *lock(&sim.stop) = false;
        *lock(&sim.stopped_at) = None;
        sim.set_ended(false);
        sim.set_state(SimState::Starting);
        for i in 0..sim.ecus.len() {
            *lock(&sim.ecus[i].run) = EcuRun::default();
            sim.set_ecu(i, EcuState::Stopped, None, None);
        }
        sim.time.reset();
        if let Err(error) = sim.open_connection() {
            sim.note(None, &error);
            sim.set_ended(true);
            sim.set_state(SimState::Stopped);
            return Err(SimulationError::Setup(error));
        }
        let mut started = Vec::new();
        for i in 0..sim.ecus.len() {
            if sim.stopping() {
                break;
            }
            started.extend(sim.start_ecu(i));
        }
        if sim.rest_of_bus && !sim.stopping() {
            sim.play_rest_of_bus(&started);
        }
        // before the first Step, so that its events come after it
        if !sim.stopping() {
            sim.set_state(SimState::Running);
        }
        sim.start_clock(started);
        Ok(())
    }

    /// Waits until no ECU under test runs any more (each one closed, exited
    /// or failed), the simulation time given for it has passed, or the clock
    /// outside ended; true when so. One without an ECU under test runs until
    /// then, or until stopped.
    pub fn wait(&self, timeout: Duration) -> bool {
        let ended = lock(&self.inner.ended);
        let (ended, _) = self
            .inner
            .ended_changed
            .wait_timeout_while(ended, timeout, |e| !*e)
            .unwrap_or_else(|e| e.into_inner());
        *ended
    }

    /// Makes a start() in progress give up (an attach stops connecting, a
    /// starting command is sent SIGTERM), without waiting for it. Emits
    /// nothing; `stop()` must follow. It takes locks: call it from a thread,
    /// never in a signal handler.
    pub fn abort(&self) {
        self.inner.abort();
    }

    /// Stops the Rest of Bus and every ECU under test, and closes the outside
    /// connection; also aborts a start() running on another thread.
    pub fn stop(&self) {
        let sim = &self.inner;
        sim.abort();
        let _running = lock(&sim.run_lock);
        if self.state() == SimState::Stopped {
            return;
        }
        sim.set_state(SimState::Stopping);
        *lock(&sim.rest) = None;
        let clock = lock(&sim.clock).take();
        if let Some(clock) = clock {
            let _ = clock.join();
        }
        for (i, e) in sim.ecus.iter().enumerate() {
            let (state, played) = {
                let mut run = lock(&e.run);
                let played = run.frames_sent_by.is_some();
                run.frames_sent_by = None; // nothing sends Frames any more
                (run.state.unwrap_or(EcuState::Stopped), played)
            };
            if matches!(state, EcuState::Starting | EcuState::Running) {
                sim.release(i);
                sim.set_ecu(i, EcuState::Stopped, Some("stopped".into()), None);
            } else if played {
                sim.emit_ecu(i);
            }
        }
        sim.close_connection();
        sim.set_ended(true);
        sim.set_state(SimState::Stopped);
    }
}

impl Drop for Simulation {
    fn drop(&mut self) {
        self.stop();
    }
}
