// SPDX-License-Identifier: Apache-2.0
//! A running Simulation: its ECUs under test, the Rest of Bus and the events
//! (`docs/design/simulation.md`). The clock ([`clock`]) runs them all, and
//! carries the Frames between them.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod clock;

pub use clock::{Pace, SimulationTime, MAX_STEP, MIN_STEP};

use super::SimulationError;
use crate::connection::{ConnectionEvents, ConnectionKind, OutsideConnection, OutsideFrame, SetupConnection};
use crate::ecu::Ecu;
use crate::frame::{Frame, MAX_LENGTH};
use crate::manifest::EcuManifest;
use crate::network::Network;
use crate::rest_of_bus::{RestOfBus, UnknownSignal};
use crate::trace::Entry;

/// Console lines kept per ECU under test.
pub const CONSOLE_LINES: usize = 200;
/// How long an ECU whose pipes closed has for its command to exit, to report "exited".
pub const EXIT_GRACE: Duration = Duration::from_millis(500);

/// The state of a Simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimState {
    Stopped,
    Starting,
    Running,
    Stopping,
}

impl SimState {
    pub fn name(self) -> &'static str {
        match self {
            SimState::Stopped => "stopped",
            SimState::Starting => "starting",
            SimState::Running => "running",
            SimState::Stopping => "stopping",
        }
    }
}

/// The state of an ECU under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EcuState {
    Stopped,
    Starting,
    Running,
    /// Its step pipes closed.
    Closed,
    /// Its command ended.
    Exited,
    /// It could not start, or speaks an unknown version of the step protocol.
    Failed,
}

impl EcuState {
    pub fn name(self) -> &'static str {
        match self {
            EcuState::Stopped => "stopped",
            EcuState::Starting => "starting",
            EcuState::Running => "running",
            EcuState::Closed => "closed",
            EcuState::Exited => "exited",
            EcuState::Failed => "failed",
        }
    }
}

/// Why an ECU under test failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// It could not be started or reached.
    Start,
    /// It speaks a version of the step protocol netsim does not know.
    Protocol,
}

impl Failure {
    pub fn name(self) -> &'static str {
        match self {
            Failure::Start => "start",
            Failure::Protocol => "protocol",
        }
    }
}

/// Who sends an ECU under test's Frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramesSentBy {
    Ecu,
    RestOfBus,
}

impl FramesSentBy {
    pub fn name(self) -> &'static str {
        match self {
            FramesSentBy::Ecu => "ecu",
            FramesSentBy::RestOfBus => "rest_of_bus",
        }
    }
}

/// An ECU under test, as events and `info()` show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcuInfo {
    pub application: String,
    pub ecu: String,
    /// Absolute.
    pub manifest: PathBuf,
    pub attach: bool,
    /// Its buses, in the manifest's order.
    pub buses: Vec<String>,
    pub state: EcuState,
    pub reason: Option<String>,
    pub failure: Option<Failure>,
    pub frames_sent_by: Option<FramesSentBy>,
    /// It ran, then ended while the Simulation ran.
    pub ended_mid_run: bool,
}

/// A Simulation, as `info()` shows it.
#[derive(Debug, Clone)]
pub struct SimulationInfo {
    pub state: SimState,
    pub network_name: String,
    pub contributors: Vec<String>,
    pub buses: Vec<String>,
    pub rest_of_bus: bool,
    pub ecus: Vec<EcuInfo>,
}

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

/// What changes while an ECU under test runs.
#[derive(Default)]
struct EcuRun {
    state: Option<EcuState>,
    reason: Option<String>,
    failure: Option<Failure>,
    frames_sent_by: Option<FramesSentBy>,
    ended_mid_run: bool,
    console: VecDeque<String>,
    process: Option<Ecu>,
}

struct EcuUnderTest {
    manifest: EcuManifest,
    attach: bool,
    /// Asked for (not only because the manifest has no command).
    explicit_attach: bool,
    application: Arc<str>,
    ecu: Arc<str>,
    run: Mutex<EcuRun>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl EcuUnderTest {
    fn info(&self, run: &EcuRun) -> EcuInfo {
        EcuInfo {
            application: self.application.to_string(),
            ecu: self.ecu.to_string(),
            manifest: self.manifest.path.clone(),
            attach: self.attach,
            buses: self.manifest.channels.iter().map(|c| c.bus.clone()).collect(),
            state: run.state.unwrap_or(EcuState::Stopped),
            reason: run.reason.clone(),
            failure: run.failure,
            frames_sent_by: run.frames_sent_by,
            ended_mid_run: run.ended_mid_run,
        }
    }

    fn state(&self) -> EcuState {
        lock(&self.run).state.unwrap_or(EcuState::Stopped)
    }
}

/// An outside connection of the Simulation.
struct Connection {
    kind: Arc<dyn ConnectionKind>,
    setup: SetupConnection,
    /// While the Simulation runs.
    open: Mutex<Option<Arc<dyn OutsideConnection>>>,
    /// What arrived and is not simulated: (bus, what) -> how many.
    refused: Mutex<BTreeMap<(String, &'static str), u64>>,
}

/// Where a Frame came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Node {
    /// An ECU under test, by its index.
    Ecu(usize),
    /// An outside connection, by its index.
    Outside(usize),
}

struct Inner {
    network: Arc<Network>,
    rest_of_bus: bool,
    connect_timeout: Duration,
    ecus: Vec<EcuUnderTest>,
    connections: Vec<Connection>,
    time: clock::TimeState,
    /// In the network's order.
    buses: Vec<Arc<str>>,
    state: Mutex<SimState>,
    rest: Mutex<Option<RestOfBus>>,
    /// Replaced, not changed, when one comes or goes: an event only clones the Arc.
    subscribers: Mutex<Arc<Vec<Subscriber>>>,
    next_id: AtomicU64,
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
    // Events

    fn emit(&self, event: Event) {
        let event = Arc::new(event);
        let subscribers = lock(&self.subscribers).clone();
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
            while matches!(sent, Err(TrySendError::Full(_))) && !left.load(Ordering::Relaxed) && self.may_wait() {
                std::thread::sleep(clock::ROOM_RETRY);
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
            self.unsubscribe(|s| gone.contains(&s.id));
        }
    }

    fn unsubscribe(&self, gone: impl Fn(&Subscriber) -> bool) {
        let mut subscribers = lock(&self.subscribers);
        for s in subscribers.iter().filter(|s| gone(s)) {
            s.gone.store(true, Ordering::Relaxed);
        }
        let kept: Vec<Subscriber> = subscribers.iter().filter(|s| !gone(s)).cloned().collect();
        *subscribers = Arc::new(kept);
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

    fn set_ecu(&self, i: usize, state: EcuState, reason: Option<String>, failure: Option<Failure>) {
        let info = {
            let mut run = lock(&self.ecus[i].run);
            run.state = Some(state);
            run.reason = reason;
            run.failure = failure;
            self.ecus[i].info(&run)
        };
        self.emit(Event::Ecu(info));
    }

    fn emit_ecu(&self, i: usize) {
        let info = self.ecus[i].info(&lock(&self.ecus[i].run));
        self.emit(Event::Ecu(info));
    }

    fn bus(&self, name: &str) -> Option<&Arc<str>> {
        self.buses.iter().find(|b| ***b == *name)
    }

    /// Whether a subscriber may still be waited for: not for ever once stopped.
    fn may_wait(&self) -> bool {
        lock(&self.stopped_at).is_none_or(|at| at.elapsed() < clock::STOP_PATIENCE)
    }

    fn stopping(&self) -> bool {
        *lock(&self.stop)
    }

    // Outside connections

    /// Opens them. A stop() keeps the next from opening.
    fn open_connections(self: &Arc<Self>) -> Result<(), String> {
        for (i, c) in self.connections.iter().enumerate() {
            if self.stopping() {
                break;
            }
            let kind = c.kind.name();
            lock(&c.refused).clear();
            let (on_frame, on_note) = (Arc::downgrade(self), Arc::downgrade(self));
            let label = kind.to_string();
            let events = ConnectionEvents::new(
                move |bus, frame| {
                    if let Some(sim) = on_frame.upgrade() {
                        sim.received_outside(i, bus, frame);
                    }
                },
                move |text| {
                    if let Some(sim) = on_note.upgrade() {
                        sim.note(None, &format!("{label}: {text}"));
                    }
                },
            );
            let open: Arc<dyn OutsideConnection> = match c.kind.open(&c.setup, events, self.time.step()) {
                Ok(open) => Arc::from(open),
                Err(error) => {
                    self.close_connections();
                    return Err(format!("{kind}: {error}"));
                }
            };
            *lock(&c.open) = Some(open);
            for shared in &c.setup.buses {
                let name = shared.outside_name();
                let renamed = if name == shared.bus { String::new() } else { format!(" as {name}") };
                self.note(None, &format!("{kind}: sharing bus {}{renamed}", shared.bus));
            }
            if !c.setup.ecus.is_empty() {
                self.note(None, &format!("{kind}: played outside: {}", c.setup.ecus.join(", ")));
            }
        }
        Ok(())
    }

    fn close_connections(&self) {
        for c in &self.connections {
            // the lock is not held while it closes: a Frame may be on its way in
            let Some(open) = lock(&c.open).take() else { continue };
            open.close();
            for ((bus, what), n) in lock(&c.refused).iter() {
                self.note(None, &format!("{}: bus {bus}: {n} dropped: {what}", c.kind.name()));
            }
        }
    }

    /// A Frame from outside: for the clock to give. One that is not a classic
    /// CAN data frame is dropped and counted.
    fn received_outside(&self, i: usize, bus: &str, frame: &OutsideFrame) {
        let c = &self.connections[i];
        let Some(bus) = self.bus(bus) else { return };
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

    fn console(&self, i: usize, line: &str) {
        {
            let mut run = lock(&self.ecus[i].run);
            if run.console.len() == CONSOLE_LINES {
                run.console.pop_front();
            }
            run.console.push_back(line.to_string());
        }
        self.emit(Event::Console {
            application: self.ecus[i].application.to_string(),
            line: line.to_string(),
        });
    }

    /// Stops its command, if it was started.
    fn release(&self, i: usize) {
        let process = lock(&self.ecus[i].run).process.clone();
        if let Some(process) = process {
            process.stop();
        }
    }

    fn fail(&self, i: usize, reason: String, failure: Failure) {
        self.release(i);
        self.note(Some(i), &reason);
        self.set_ecu(i, EcuState::Failed, Some(reason), Some(failure));
    }

    /// An ECU under test that ended mid-run falls silent: the Rest of Bus,
    /// built at start, does not take it over.
    fn end(&self, i: usize, state: EcuState, reason: String, failure: Option<Failure>) {
        self.release(i);
        {
            let mut run = lock(&self.ecus[i].run);
            run.frames_sent_by = None;
            run.ended_mid_run = true;
        }
        let others = self.ecus.iter().enumerate().any(|(j, e)| j != i && e.state() == EcuState::Running);
        let note = if others {
            let mut note = format!("{reason}: its Frames are no longer sent");
            if self.rest_of_bus {
                note += " (the Rest of Bus does not take over an ECU under test that ends)";
            }
            note
        } else {
            reason.clone() // the Simulation ends with it
        };
        self.note(Some(i), &note);
        self.set_ecu(i, state, Some(reason), failure);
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
        let time = clock::TimeState::new(time)?;
        let inner = Inner {
            buses: network.buses().iter().map(|b| Arc::from(b.name.as_str())).collect(),
            ecus: ecus
                .into_iter()
                .map(|(m, attach)| EcuUnderTest {
                    attach: attach || m.command.is_none(),
                    explicit_attach: attach,
                    application: Arc::from(m.application.as_str()),
                    ecu: Arc::from(m.ecu.as_str()),
                    manifest: m,
                    run: Mutex::new(EcuRun::default()),
                })
                .collect(),
            connections: connection
                .into_iter()
                .map(|(kind, setup)| Connection {
                    kind,
                    setup,
                    open: Mutex::new(None),
                    refused: Mutex::new(BTreeMap::new()),
                })
                .collect(),
            network: Arc::new(network),
            time,
            rest_of_bus,
            connect_timeout,
            state: Mutex::new(SimState::Stopped),
            rest: Mutex::new(None),
            subscribers: Mutex::new(Arc::new(Vec::new())),
            next_id: AtomicU64::new(1),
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
        let (sender, events) = mpsc::sync_channel(capacity.max(1));
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut subscribers = lock(&self.inner.subscribers);
        let mut list: Vec<Subscriber> = subscribers.iter().cloned().collect();
        list.push(Subscriber {
            id,
            sender,
            missed: Arc::new(AtomicU64::new(0)),
            gone: Arc::default(),
        });
        *subscribers = Arc::new(list);
        Subscription { id, events }
    }

    /// Stops sending to a subscriber: its channel then ends.
    pub fn unsubscribe(&self, id: u64) {
        self.inner.unsubscribe(|s| s.id == id);
    }

    /// Opens each outside connection, starts (or attaches to) each ECU under
    /// test in turn, then the clock, which plays the Rest of Bus. Returns once
    /// all are started; an ECU that cannot start is failed, and the others run
    /// on. Fails when not stopped, and when an outside connection cannot be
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
        if let Err(error) = sim.open_connections() {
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
        let shared = |bus: &str| sim.connections.iter().any(|c| c.setup.buses.iter().any(|b| b.bus == bus));
        let connected = |bus: &str| started.iter().any(|e| e.is_on(bus)) || shared(bus);
        if sim.rest_of_bus && !sim.stopping() {
            // An ECU under test that could not start is played by the Rest of Bus, as any other.
            // One played outside is not, whether a tool plays it or not.
            let not_played: Vec<String> = sim
                .ecus
                .iter()
                .filter(|e| e.state() == EcuState::Running)
                .map(|e| e.ecu.to_string())
                .chain(sim.connections.iter().flat_map(|c| c.setup.ecus.iter().cloned()))
                .collect();
            let played: Vec<&Arc<str>> = sim.buses.iter().filter(|b| connected(b)).collect();
            for (i, e) in sim.ecus.iter().enumerate() {
                // played only where an ECU under test runs (a note below names the other buses)
                if e.state() != EcuState::Running && e.manifest.channels.iter().any(|c| played.iter().any(|b| ***b == *c.bus)) {
                    lock(&e.run).frames_sent_by = Some(FramesSentBy::RestOfBus);
                    sim.emit_ecu(i);
                    sim.note(Some(i), &format!("not running: the Rest of Bus plays ECU {}", e.ecu));
                }
            }
            for bus in &sim.buses {
                if !connected(bus) {
                    sim.note(None, &format!("bus {bus} has no ECU under test running: its Frames are not played"));
                }
            }
            for c in &sim.connections {
                let kind = c.kind.name();
                for ecu in &c.setup.ecus {
                    for bus in &played {
                        let sends = sim.network.sent_by(ecu).any(|f| *f.bus == ***bus);
                        if sends && !c.setup.buses.iter().any(|b| *b.bus == ***bus) {
                            sim.note(
                                None,
                                &format!("{kind}: {ecu} is not played on bus {bus}, which {kind} does not share"),
                            );
                        }
                    }
                }
            }
            let sinks = played.iter().map(|b| (b.to_string(), sim.time.sink(b)));
            *lock(&sim.rest) = Some(RestOfBus::new(sim.network.clone(), not_played, sinks));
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
    /// connections; also aborts a start() running on another thread.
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
        sim.close_connections();
        sim.set_ended(true);
        sim.set_state(SimState::Stopped);
    }
}

impl Drop for Simulation {
    fn drop(&mut self) {
        self.stop();
    }
}
