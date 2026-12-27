// SPDX-License-Identifier: Apache-2.0
//! A running Simulation: its ECUs under test, a router per bus, the Rest of
//! Bus, the watcher and the events (`docs/design/simulation.md`).
//!
//! Each bus has a router: a Frame an ECU under test sends goes to the other
//! ECUs under test on that bus and to the Trace; a Frame of the Rest of Bus
//! goes to every ECU under test on its bus, and once to the Trace. Each ECU
//! under test on a bus has a writer thread of its own, which writes what
//! waits for it in one go, so that an ECU that stops reading delays only
//! itself. An outside connection (adr/0006) has a writer on each bus it shares
//! too, and what it receives is routed as what an ECU under test sends.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod clock;

pub(super) use clock::check_steps;
pub use clock::{Pace, SimulationTime, MAX_STEP, MIN_STEP};

use super::SimulationError;
use crate::channel::{BusChannel, ConnectOptions, Frame, Start, MAX_LENGTH};
use crate::connection::{ConnectionEvents, ConnectionKind, OutsideConnection, OutsideFrame, SetupConnection};
use crate::ecu::{Ecu, EcuError};
use crate::manifest::EcuManifest;
use crate::network::Network;
use crate::paths::strerror;
use crate::rest_of_bus::{FrameSink, RestOfBus, UnknownSignal};
use crate::trace::{Dir, Entry};

/// How long an attached channel may stay silent at start, then how long its
/// hello request may wait.
pub const START_WAIT: Duration = Duration::from_secs(1);
/// Console lines kept per ECU under test.
pub const CONSOLE_LINES: usize = 200;
/// Frames kept for an ECU under test that does not read; later ones are dropped.
pub const WRITE_QUEUE: usize = 1000;
/// How long a closed channel waits for its command to exit, to report "exited".
pub const EXIT_GRACE: Duration = Duration::from_millis(500);
/// How often the watcher looks for ended ECUs under test.
pub const WATCH_PERIOD: Duration = Duration::from_millis(50);
/// The most Frames a writer puts in one write.
const WRITE_BATCH: usize = 64;
/// How often the Simulation emits the drop counts that changed.
pub const DROP_COUNT_PERIOD: Duration = Duration::from_secs(1);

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
    /// One of its Bus Channels closed.
    Closed,
    /// Its command ended.
    Exited,
    /// It could not start, or broke the protocol.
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

    fn ended(self) -> bool {
        matches!(self, EcuState::Closed | EcuState::Exited | EcuState::Failed)
    }
}

/// Why an ECU under test failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// It could not be started or reached.
    Start,
    /// An unknown version, or no hello first.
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
    /// Its channels' buses, in order.
    pub buses: Vec<String>,
    pub state: EcuState,
    pub reason: Option<String>,
    pub failure: Option<Failure>,
    pub frames_sent_by: Option<FramesSentBy>,
    /// It ran, then ended while the Simulation ran.
    pub ended_mid_run: bool,
    /// The Frames dropped to it since the Simulation started, per bus (its
    /// channels' order): it did not read them (`WRITE_QUEUE`).
    pub dropped: Vec<(String, u64)>,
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
    /// The subscriber fell behind: this many events were lost before the next.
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
    /// An event that does not fit is lost, and counted.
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
    channels: Vec<(String, BusChannel)>,
    process: Option<Ecu>,
    closed_at: Option<Instant>,
}

struct EcuUnderTest {
    manifest: EcuManifest,
    attach: bool,
    /// Asked for (not only because the manifest has no command).
    explicit_attach: bool,
    application: Arc<str>,
    ecu: Arc<str>,
    run: Mutex<EcuRun>,
    /// Frames dropped to it, per channel (the manifest's order).
    dropped: Vec<Arc<AtomicU64>>,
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
            dropped: self
                .manifest
                .channels
                .iter()
                .zip(&self.dropped)
                .map(|(c, n)| (c.bus.clone(), n.load(Ordering::Relaxed)))
                .collect(),
        }
    }

    fn dropped_total(&self) -> u64 {
        self.dropped.iter().map(|n| n.load(Ordering::Relaxed)).sum()
    }

    /// The drop counter of its channel on `bus`.
    fn dropped_on(&self, bus: &str) -> Arc<AtomicU64> {
        let i = self
            .manifest
            .channels
            .iter()
            .position(|c| c.bus == bus)
            .expect("a channel on that bus");
        self.dropped[i].clone()
    }

    fn state(&self) -> EcuState {
        lock(&self.run).state.unwrap_or(EcuState::Stopped)
    }
}

type WriteItem = (u32, [u8; MAX_LENGTH], u8, bool);

/// An outside connection of the Simulation.
struct Connection {
    kind: Arc<dyn ConnectionKind>,
    setup: SetupConnection,
    /// While the Simulation runs.
    open: Mutex<Option<Arc<dyn OutsideConnection>>>,
    /// What arrived and no Bus Channel can carry: (bus, what) -> how many.
    refused: Mutex<BTreeMap<(String, &'static str), u64>>,
}

/// Who a writer sends to, and where a Frame came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Node {
    /// An ECU under test, by its index.
    Ecu(usize),
    /// An outside connection, by its index.
    Outside(usize),
}

/// What an ECU under test that does not read on a bus lost: counted always,
/// and per episode (from the first Frame dropped until its queue empties).
struct Drops {
    count: Arc<AtomicU64>,
    /// Some(episode) is the truth; this, to look without a lock.
    dropping: AtomicBool,
    /// When the episode started, and `count` then.
    episode: Mutex<Option<(Instant, u64)>>,
}

impl Drops {
    /// Ends the episode, if one runs: "<n> Frames dropped over <d> s".
    fn end_episode(&self) -> Option<String> {
        let (start, before) = lock(&self.episode).take()?;
        self.dropping.store(false, Ordering::Relaxed);
        let n = self.count.load(Ordering::Relaxed) - before;
        Some(format!("{n} Frames dropped over {:.1} s", start.elapsed().as_secs_f64()))
    }
}

/// Sends a batch; an error ends the writer.
type SendBatch = Box<dyn FnMut(&[WriteItem]) -> io::Result<()> + Send>;

/// Sends to one node of a bus, on a thread of its own: up to WRITE_QUEUE
/// Frames wait for it, later ones are dropped and counted, and notes say so.
struct Writer {
    sender: SyncSender<WriteItem>,
    drops: Arc<Drops>,
    closed: Arc<AtomicBool>,
    label: Label,
}

/// How a writer's notes begin.
#[derive(Clone)]
struct Label {
    sim: Weak<Inner>,
    /// The ECU under test they are about, if one.
    ecu: Option<usize>,
    /// Such as "Bus Channel Body".
    what: String,
}

impl Label {
    fn note(&self, text: &str) {
        if let Some(sim) = self.sim.upgrade() {
            sim.note(self.ecu, &format!("{}: {text}", self.what));
        }
    }
}

impl Writer {
    fn new(label: Label, send: SendBatch, dropped: Arc<AtomicU64>) -> Writer {
        let (sender, receiver) = mpsc::sync_channel::<WriteItem>(WRITE_QUEUE);
        let drops = Arc::new(Drops {
            count: dropped,
            dropping: AtomicBool::new(false),
            episode: Mutex::new(None),
        });
        let closed = Arc::new(AtomicBool::new(false));
        let (d, c, l) = (drops.clone(), closed.clone(), label.clone());
        let _ = std::thread::Builder::new()
            .name("writer".into())
            .spawn(move || write_loop(receiver, send, d, c, l));
        Writer {
            sender,
            drops,
            closed,
            label,
        }
    }

    fn put(&self, item: WriteItem) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        if let Err(TrySendError::Full(_)) = self.sender.try_send(item) {
            let before = self.drops.count.fetch_add(1, Ordering::Relaxed);
            let started = {
                let mut episode = lock(&self.drops.episode);
                let starts = episode.is_none();
                if starts {
                    *episode = Some((Instant::now(), before));
                    self.drops.dropping.store(true, Ordering::Relaxed);
                }
                starts
            };
            if started {
                self.label.note("not reading: Frames to it are dropped");
            }
        }
    }

    /// No more Frames to it: it stopped or ended. An episode running ends with a note.
    fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        if let Some(lost) = self.drops.end_episode() {
            self.label.note(&format!("stopped while not reading: {lost}"));
        }
    }
}

fn write_loop(receiver: Receiver<WriteItem>, mut send: SendBatch, drops: Arc<Drops>, closed: Arc<AtomicBool>, label: Label) {
    let mut batch: Vec<WriteItem> = Vec::with_capacity(WRITE_BATCH);
    loop {
        let first = match receiver.try_recv() {
            Ok(item) => item,
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {
                // All was sent: it keeps up again.
                if drops.dropping.load(Ordering::Relaxed) && !closed.load(Ordering::Relaxed) {
                    if let Some(lost) = drops.end_episode() {
                        label.note(&format!("reading again: {lost}"));
                    }
                }
                match receiver.recv() {
                    Ok(item) => item,
                    Err(_) => return,
                }
            }
        };
        if closed.load(Ordering::Relaxed) {
            return;
        }
        batch.clear();
        batch.push(first);
        while batch.len() < WRITE_BATCH {
            let Ok(item) = receiver.try_recv() else { break };
            batch.push(item);
        }
        if send(&batch).is_err() {
            return; // that ECU ended: the Simulation reports it
        }
    }
}

/// The router of one bus: a writer for each ECU under test on it, and for the
/// outside connection that shares it.
struct Router {
    name: Arc<str>,
    sim: Weak<Inner>,
    writers: Mutex<Vec<(Node, Writer)>>,
}

impl Router {
    fn connected(&self) -> bool {
        !lock(&self.writers).is_empty()
    }

    fn attach(&self, ecu: usize, channel: BusChannel, dropped: Arc<AtomicU64>) {
        let label = Label {
            sim: self.sim.clone(),
            ecu: Some(ecu),
            what: format!("Bus Channel {}", self.name),
        };
        let writer = Writer::new(label, Box::new(move |batch| channel.send_batch(batch).map(|_| ())), dropped);
        lock(&self.writers).push((Node::Ecu(ecu), writer));
    }

    /// A Frame the connection cannot send is lost, with a note for the first.
    fn attach_outside(&self, i: usize, kind: &str, connection: Arc<dyn OutsideConnection>) {
        let label = Label {
            sim: self.sim.clone(),
            ecu: None,
            what: format!("{kind}: bus {}", self.name),
        };
        let (bus, failing, mut noted) = (self.name.clone(), label.clone(), false);
        let send = move |batch: &[WriteItem]| {
            for (can_id, data, len, extended) in batch {
                if let Err(error) = connection.send(&bus, *can_id, &data[..*len as usize], *extended) {
                    if !noted {
                        failing.note(&format!("cannot send: {error}"));
                        noted = true;
                    }
                }
            }
            Ok(())
        };
        let writer = Writer::new(label, Box::new(send), Arc::new(AtomicU64::new(0)));
        lock(&self.writers).push((Node::Outside(i), writer));
    }

    fn detach(&self, node: Node) {
        let mut writers = lock(&self.writers);
        if let Some(i) = writers.iter().position(|(n, _)| *n == node) {
            let (_, writer) = writers.remove(i);
            writer.close();
        }
    }

    /// A Frame an ECU under test sent, or that came from outside: to the
    /// others on the bus.
    fn forward(&self, source: Node, frame: &Frame) {
        let item = item(frame.can_id, frame.data(), frame.extended);
        for (node, writer) in lock(&self.writers).iter() {
            if *node != source {
                writer.put(item);
            }
        }
    }
}

fn item(can_id: u32, data: &[u8], extended: bool) -> WriteItem {
    let mut bytes = [0u8; MAX_LENGTH];
    let n = data.len().min(MAX_LENGTH);
    bytes[..n].copy_from_slice(&data[..n]);
    (can_id, bytes, n as u8, extended)
}

/// A Frame of the Rest of Bus: to every ECU under test on the bus and outside,
/// and once to the Trace. Never blocks on a slow ECU, never fails.
impl FrameSink for Router {
    fn send(&self, can_id: u32, data: &[u8]) -> io::Result<()> {
        {
            let writers = lock(&self.writers);
            if writers.is_empty() {
                return Ok(());
            }
            let item = item(can_id, data, false);
            for (_, writer) in writers.iter() {
                writer.put(item);
            }
        }
        if let (Some(sim), Some(frame)) = (self.sim.upgrade(), Frame::new(can_id, data, 0, false, Instant::now())) {
            sim.traced(Dir::Tx, &self.name, frame, None);
        }
        Ok(())
    }
}

struct Inner {
    network: Arc<Network>,
    rest_of_bus: bool,
    connect_timeout: Duration,
    ecus: Vec<EcuUnderTest>,
    connections: Vec<Connection>,
    /// It runs in simulation time.
    time: Option<clock::TimeState>,
    /// In the network's order.
    routers: Vec<Arc<Router>>,
    state: Mutex<SimState>,
    rest: Mutex<Option<RestOfBus>>,
    trace_start: Mutex<Instant>,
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
    watcher: Mutex<Option<JoinHandle<()>>>,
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
            while self.time.is_some() && matches!(sent, Err(TrySendError::Full(_))) && !left.load(Ordering::Relaxed) && self.may_wait() {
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

    fn traced(&self, dir: Dir, bus: &Arc<str>, frame: Frame, ecu: Option<Arc<str>>) {
        let start = *lock(&self.trace_start);
        self.emit(Event::Trace(Entry::new(&self.network, dir, bus.clone(), frame, ecu, start)));
    }

    fn router(&self, bus: &str) -> Option<&Arc<Router>> {
        self.routers.iter().find(|r| &*r.name == bus)
    }

    /// Whether a subscriber may still be waited for: not for ever once stopped.
    fn may_wait(&self) -> bool {
        lock(&self.stopped_at).is_none_or(|at| at.elapsed() < clock::STOP_PATIENCE)
    }

    fn stopping(&self) -> bool {
        *lock(&self.stop)
    }

    // Starting

    fn received(&self, i: usize, bus: &Arc<str>, frame: &Frame) {
        if let Some(router) = self.router(bus) {
            router.forward(Node::Ecu(i), frame);
        }
        self.traced(Dir::Rx, bus, *frame, Some(self.ecus[i].ecu.clone()));
    }

    // Outside connections

    /// Opens each one, and attaches it to the routers of its buses. On an
    /// error, those already open are closed. A stop() keeps the next from opening.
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
            let opened = match &self.time {
                Some(time) => c.kind.open_with_clock(&c.setup, events, time.step()),
                None => c.kind.open(&c.setup, events),
            };
            let open: Arc<dyn OutsideConnection> = match opened {
                Ok(open) => Arc::from(open),
                Err(error) => {
                    self.close_connections();
                    return Err(format!("{kind}: {error}"));
                }
            };
            *lock(&c.open) = Some(open.clone());
            for shared in &c.setup.buses {
                // in simulation time, the clock sends
                if let Some(router) = self.router(&shared.bus).filter(|_| self.time.is_none()) {
                    router.attach_outside(i, kind, open.clone());
                }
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
        for (i, c) in self.connections.iter().enumerate() {
            // the lock is not held while it closes: a Frame may be on its way in
            let Some(open) = lock(&c.open).take() else { continue };
            for router in &self.routers {
                router.detach(Node::Outside(i));
            }
            open.close();
            for ((bus, what), n) in lock(&c.refused).iter() {
                self.note(None, &format!("{}: bus {bus}: {n} dropped: {what}", c.kind.name()));
            }
        }
    }

    /// A Frame from outside: to every ECU under test on the bus, and to the
    /// Trace. One that a Bus Channel cannot carry is dropped and counted.
    fn received_outside(&self, i: usize, bus: &str, frame: &OutsideFrame) {
        let c = &self.connections[i];
        let Some(router) = self.router(bus) else { return };
        let highest = if frame.extended { 0x1fff_ffff } else { 0x7ff };
        let refused = if frame.fd || frame.data.len() > MAX_LENGTH {
            Some("a CAN FD frame, which a Bus Channel cannot carry")
        } else if frame.remote {
            Some("a remote frame, which a Bus Channel cannot carry")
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
        let time_ns = frame.time_ns;
        if let Some(frame) = Frame::new(frame.can_id, frame.data, 0, frame.extended, Instant::now()) {
            if let Some(time) = &self.time {
                time.arrived(time_ns, router.name.clone(), frame); // for the clock to give
                return;
            }
            router.forward(Node::Outside(i), &frame);
            let start = *lock(&self.trace_start);
            let entry = Entry::outside(&self.network, router.name.clone(), frame, &c.setup.ecus, start);
            self.emit(Event::Trace(entry));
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

    fn note_hello(&self, i: usize, bus: &str, channel: &BusChannel, how: Start) {
        if how == Start::Hello {
            if let Some(h) = channel.hello() {
                self.note(
                    Some(i),
                    &format!("Bus Channel {bus}: controller {}, protocol version {}", h.controller, h.version),
                );
            }
            return;
        }
        // A silent channel may be an ECU slower to start than the wait: its
        // hello then answers the request as well, so say only what is known.
        let joined = if how == Start::Running {
            "joined a running ECU".to_string()
        } else {
            format!("nothing within {} s, asked for a hello", START_WAIT.as_secs())
        };
        if channel.wait_hello(START_WAIT) {
            let h = channel.hello().expect("a hello");
            self.note(
                Some(i),
                &format!(
                    "Bus Channel {bus}: {joined}: controller {}, protocol version {}",
                    h.controller, h.version
                ),
            );
        } else if channel.error().is_none() {
            self.note(
                Some(i),
                &format!("Bus Channel {bus}: {joined}, no hello: assuming protocol version 1"),
            );
        }
    }

    fn start_ecu(self: &Arc<Self>, i: usize) {
        self.set_ecu(i, EcuState::Starting, None, None);
        let e = &self.ecus[i];
        let result = if e.attach {
            if !e.explicit_attach {
                self.note(Some(i), "the manifest has no command: attaching to the running ECU");
            }
            self.attach(i)
        } else {
            self.launch(i)
        };
        if let Err((reason, failure)) = result {
            self.fail(i, reason, failure);
            return;
        }
        let channels = lock(&e.run).channels.clone();
        for (bus, channel) in channels {
            if let Some(router) = self.router(&bus) {
                router.attach(i, channel, e.dropped_on(&bus));
            }
        }
        lock(&e.run).frames_sent_by = Some(FramesSentBy::Ecu);
        self.set_ecu(i, EcuState::Running, None, None);
    }

    fn launch(self: &Arc<Self>, i: usize) -> Result<(), (String, Failure)> {
        let m = &self.ecus[i].manifest;
        let command = m.command.clone().expect("a command: it is not attached to");
        let (on_received, on_console) = (Arc::downgrade(self), Arc::downgrade(self));
        let buses: HashMap<String, Arc<str>> = m.channels.iter().map(|c| (c.bus.clone(), Arc::from(c.bus.as_str()))).collect();
        let builder = m
            .ecu_process()
            .map_err(|e| (e.to_string(), Failure::Start))?
            .connect_timeout(self.connect_timeout)
            .exits_with_ecu(true)
            .queue_received(false)
            .on_received(move |bus, frame| {
                if let Some(sim) = on_received.upgrade() {
                    sim.received(i, &buses[bus], frame);
                }
            })
            .on_console(move |line| {
                if let Some(sim) = on_console.upgrade() {
                    sim.console(i, line);
                }
            });
        self.note(Some(i), &format!("starting {}", command.join(" ")));
        let process = builder.spawn().map_err(|e| (e.to_string(), Failure::Start))?;
        lock(&self.ecus[i].run).process = Some(process.clone());
        if self.stopping() {
            process.terminate();
        }
        match process.connect() {
            Ok(()) => {}
            Err(EcuError::Protocol(e)) => {
                lock(&self.ecus[i].run).channels = process.channels();
                return Err((e.to_string(), Failure::Protocol));
            }
            Err(e) => {
                lock(&self.ecus[i].run).channels = process.channels();
                return Err((e.to_string(), Failure::Start));
            }
        }
        let channels = process.channels();
        lock(&self.ecus[i].run).channels = channels.clone();
        for (bus, channel) in &channels {
            self.note_hello(i, bus, channel, Start::Hello);
        }
        Ok(())
    }

    fn attach(self: &Arc<Self>, i: usize) -> Result<(), (String, Failure)> {
        let m = &self.ecus[i].manifest;
        for c in &m.channels {
            let (sim, alive) = (Arc::downgrade(self), Arc::downgrade(self));
            let bus: Arc<str> = Arc::from(c.bus.as_str());
            let options = ConnectOptions {
                connect_timeout: self.connect_timeout,
                queue_received: false,
                on_received: Some(Arc::new(move |frame: &Frame| {
                    if let Some(sim) = sim.upgrade() {
                        sim.received(i, &bus, frame);
                    }
                })),
                alive: Some(Arc::new(move || alive.upgrade().is_some_and(|s| !s.stopping()))),
                ..ConnectOptions::default()
            };
            match BusChannel::connect(&c.socket, options) {
                Ok(channel) => lock(&self.ecus[i].run).channels.push((c.bus.clone(), channel)),
                Err(error) => {
                    return Err((
                        format!(
                            "Bus Channel {}: cannot connect to {}: {}",
                            c.bus,
                            c.socket.display(),
                            strerror(&error)
                        ),
                        Failure::Start,
                    ))
                }
            }
        }
        let channels = lock(&self.ecus[i].run).channels.clone();
        for (bus, channel) in &channels {
            let how = channel.start(START_WAIT).map_err(|e| (e.to_string(), Failure::Protocol))?;
            if how != Start::Closed {
                // a closed channel is reported as any channel that closes
                self.note_hello(i, bus, channel, how);
            }
        }
        Ok(())
    }

    /// Detaches it from its routers, stops its command, closes its channels.
    fn release(&self, i: usize) {
        let (channels, process) = {
            let run = lock(&self.ecus[i].run);
            (run.channels.clone(), run.process.clone())
        };
        for (bus, _) in &channels {
            if let Some(router) = self.router(bus) {
                router.detach(Node::Ecu(i));
            }
        }
        if let Some(process) = process {
            process.stop();
        }
        for (_, channel) in &channels {
            channel.close();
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

    // Watching

    fn watch(&self) {
        let mut reported: Vec<u64> = vec![0; self.ecus.len()];
        let mut next_report = Instant::now() + DROP_COUNT_PERIOD;
        loop {
            for i in 0..self.ecus.len() {
                if self.ecus[i].state() == EcuState::Running {
                    self.check(i);
                }
            }
            let now = Instant::now();
            if now >= next_report {
                next_report = now + DROP_COUNT_PERIOD;
                for (i, last) in reported.iter_mut().enumerate() {
                    let dropped = self.ecus[i].dropped_total();
                    if dropped != *last {
                        *last = dropped;
                        self.emit_ecu(i);
                    }
                }
            }
            // Without an ECU under test, it runs until stopped.
            let had_ecus = !self.ecus.is_empty();
            if had_ecus
                && self
                    .ecus
                    .iter()
                    .all(|e| matches!(e.state(), s if s.ended() || s == EcuState::Stopped))
            {
                self.set_ended(true);
            }
            let stop = lock(&self.stop);
            let stop = if *stop {
                stop
            } else {
                self.stop_changed
                    .wait_timeout(stop, WATCH_PERIOD)
                    .unwrap_or_else(|e| e.into_inner())
                    .0
            };
            if *stop {
                return;
            }
        }
    }

    fn check(&self, i: usize) {
        let (channels, process) = {
            let run = lock(&self.ecus[i].run);
            (run.channels.clone(), run.process.clone())
        };
        for (bus, channel) in &channels {
            if !channel.is_closed() {
                continue;
            }
            if let Some(error) = channel.error() {
                self.end(i, EcuState::Failed, error.to_string(), Some(Failure::Protocol));
                return;
            }
            if let Some(process) = &process {
                // It closed its channel: most likely its command is exiting.
                if let Some(code) = process.poll() {
                    self.end(i, EcuState::Exited, format!("exited with status {code}"), None);
                    return;
                }
                let closed_at = *lock(&self.ecus[i].run).closed_at.get_or_insert_with(Instant::now);
                if closed_at.elapsed() < EXIT_GRACE {
                    return; // looked at again on the watcher's next pass
                }
            }
            self.end(i, EcuState::Closed, format!("Bus Channel {bus} closed"), None);
            return;
        }
        if let Some(code) = process.as_ref().and_then(Ecu::poll) {
            self.end(i, EcuState::Exited, format!("exited with status {code}"), None);
        }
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
    pub fn new(network: Network, ecus: Vec<(EcuManifest, bool)>, rest_of_bus: bool, connect_timeout: Duration) -> Simulation {
        Simulation::with_connections(network, ecus, rest_of_bus, connect_timeout, Vec::new())
    }

    /// As `new`, with outside connections, each with its kind. They are not
    /// checked here: `SimulationSetup::create_with` does it.
    pub fn with_connections(
        network: Network,
        ecus: Vec<(EcuManifest, bool)>,
        rest_of_bus: bool,
        connect_timeout: Duration,
        connections: Vec<(Arc<dyn ConnectionKind>, SetupConnection)>,
    ) -> Simulation {
        Simulation::make(network, ecus, rest_of_bus, connect_timeout, connections, None)
    }

    fn make(
        network: Network,
        ecus: Vec<(EcuManifest, bool)>,
        rest_of_bus: bool,
        connect_timeout: Duration,
        connections: Vec<(Arc<dyn ConnectionKind>, SetupConnection)>,
        time: Option<clock::TimeState>,
    ) -> Simulation {
        let stepped = time.is_some();
        let can_start = |m: &EcuManifest| match &m.step {
            Some(step) if stepped => step.command.is_some(),
            _ => m.command.is_some(),
        };
        let network = Arc::new(network);
        let inner = Arc::new_cyclic(|weak: &Weak<Inner>| Inner {
            routers: network
                .buses()
                .iter()
                .map(|b| {
                    Arc::new(Router {
                        name: Arc::from(b.name.as_str()),
                        sim: weak.clone(),
                        writers: Mutex::new(Vec::new()),
                    })
                })
                .collect(),
            ecus: ecus
                .into_iter()
                .map(|(m, attach)| EcuUnderTest {
                    attach: attach || !can_start(&m),
                    explicit_attach: attach,
                    application: Arc::from(m.application.as_str()),
                    ecu: Arc::from(m.ecu.as_str()),
                    dropped: m.channels.iter().map(|_| Arc::new(AtomicU64::new(0))).collect(),
                    manifest: m,
                    run: Mutex::new(EcuRun::default()),
                })
                .collect(),
            connections: connections
                .into_iter()
                .map(|(kind, setup)| Connection {
                    kind,
                    setup,
                    open: Mutex::new(None),
                    refused: Mutex::new(BTreeMap::new()),
                })
                .collect(),
            network,
            time,
            rest_of_bus,
            connect_timeout,
            state: Mutex::new(SimState::Stopped),
            rest: Mutex::new(None),
            trace_start: Mutex::new(Instant::now()),
            subscribers: Mutex::new(Arc::new(Vec::new())),
            next_id: AtomicU64::new(1),
            run_lock: Mutex::new(()),
            stop: Mutex::new(false),
            stopped_at: Mutex::new(None),
            stop_changed: Condvar::new(),
            ended: Mutex::new(false),
            ended_changed: Condvar::new(),
            watcher: Mutex::new(None),
        });
        Simulation { inner }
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

    /// Every later event, through a channel of `capacity` events. A subscriber
    /// that falls behind loses events and then gets one `Event::Lagged`; it
    /// never slows the bus. In simulation time it loses none: the Simulation,
    /// `start()` included, waits until its channel has room.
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
    /// test in turn, then the Rest of Bus. Returns once all are started; an ECU
    /// that cannot start is failed, and the others run on. Fails when not
    /// stopped, and when an outside connection cannot be opened: a note then
    /// says why, and the Simulation is stopped again.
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
        *lock(&sim.trace_start) = Instant::now(); // host time of the Trace: from the Simulation's start
        for i in 0..sim.ecus.len() {
            for n in &sim.ecus[i].dropped {
                n.store(0, Ordering::Relaxed);
            }
            *lock(&sim.ecus[i].run) = EcuRun::default();
            sim.set_ecu(i, EcuState::Stopped, None, None);
        }
        if let Some(time) = &sim.time {
            time.reset();
        }
        if let Err(error) = sim.open_connections() {
            sim.note(None, &error);
            sim.set_ended(true);
            sim.set_state(SimState::Stopped);
            return Err(SimulationError::Setup(error));
        }
        let mut stepped = Vec::new();
        for i in 0..sim.ecus.len() {
            if sim.stopping() {
                break;
            }
            if sim.time.is_some() {
                stepped.extend(sim.start_stepped(i));
            } else {
                sim.start_ecu(i);
            }
        }
        let connected = |r: &Router| match &sim.time {
            Some(_) => {
                let shares = |c: &Connection| c.setup.buses.iter().any(|b| *b.bus == *r.name);
                stepped.iter().any(|e| e.is_on(&r.name)) || sim.connections.iter().any(shares)
            }
            None => r.connected(),
        };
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
            let played: Vec<&Arc<Router>> = sim.routers.iter().filter(|r| connected(r)).collect();
            for (i, e) in sim.ecus.iter().enumerate() {
                // played only where an ECU under test runs (a note below names the other buses)
                if e.state() != EcuState::Running && e.manifest.channels.iter().any(|c| played.iter().any(|r| *r.name == c.bus)) {
                    lock(&e.run).frames_sent_by = Some(FramesSentBy::RestOfBus);
                    sim.emit_ecu(i);
                    sim.note(Some(i), &format!("not running: the Rest of Bus plays ECU {}", e.ecu));
                }
            }
            for router in &sim.routers {
                if !connected(router) {
                    sim.note(
                        None,
                        &format!("bus {} has no ECU under test running: its Frames are not played", router.name),
                    );
                }
            }
            for c in &sim.connections {
                let kind = c.kind.name();
                for ecu in &c.setup.ecus {
                    for router in &played {
                        let sends = sim.network.sent_by(ecu).any(|f| *f.bus == *router.name);
                        if sends && !c.setup.buses.iter().any(|b| *b.bus == *router.name) {
                            sim.note(
                                None,
                                &format!("{kind}: {ecu} is not played on bus {}, which {kind} does not share", router.name),
                            );
                        }
                    }
                }
            }
            let sinks = played.iter().map(|r| {
                let sink: Arc<dyn FrameSink> = match &sim.time {
                    Some(time) => time.sink(&r.name),
                    None => (*r).clone(),
                };
                (r.name.to_string(), sink)
            });
            let rest = RestOfBus::new(sim.network.clone(), not_played, sinks);
            // in simulation time, the clock makes it send
            match if sim.time.is_some() { Ok(rest) } else { rest.start() } {
                Ok(rest) => *lock(&sim.rest) = Some(rest),
                Err(e) => sim.note(None, &format!("cannot start the Rest of Bus: {}", strerror(&e))),
            }
        }
        if sim.time.is_some() {
            // before the first Step, so that its events come after it
            if !sim.stopping() {
                sim.set_state(SimState::Running);
            }
            sim.start_clock(stepped);
            return Ok(());
        }
        let watcher = sim.clone();
        *lock(&sim.watcher) = std::thread::Builder::new()
            .name("watcher".into())
            .spawn(move || watcher.watch())
            .ok();
        if !sim.stopping() {
            sim.set_state(SimState::Running);
        }
        Ok(())
    }

    /// Waits until no ECU under test runs any more (each one closed, exited
    /// or failed), or the duration given in simulation time has passed; true when so. A Simulation that has none runs until stopped.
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
    /// nothing; `stop()` must follow.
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
        if let Some(rest) = lock(&sim.rest).take() {
            rest.stop();
        }
        if let Some(watcher) = lock(&sim.watcher).take() {
            let _ = watcher.join();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The queue may empty with a batch that is full: the episode of drops
    /// ends then too, without waiting for a later Frame.
    #[test]
    fn drops_end_when_the_last_batch_is_full() {
        let (calls, called) = mpsc::channel();
        let (go, gone) = mpsc::channel::<()>();
        let send: SendBatch = Box::new(move |batch| {
            let _ = calls.send(batch.len());
            let _ = gone.recv();
            Ok(())
        });
        let label = Label {
            sim: Weak::new(),
            ecu: None,
            what: "test".into(),
        };
        let writer = Writer::new(label, send, Arc::new(AtomicU64::new(0)));
        let item: WriteItem = (0x100, [0; MAX_LENGTH], 0, false);
        writer.put(item);
        assert_eq!(called.recv().unwrap(), 1);
        for _ in 0..WRITE_QUEUE + 1 {
            writer.put(item); // the last is dropped
        }
        assert!(writer.drops.dropping.load(Ordering::Relaxed));
        let mut left = WRITE_QUEUE;
        while left > 0 {
            go.send(()).unwrap();
            let batch = called.recv().unwrap(); // it is sending this one
            left -= batch;
            if left > 0 && left < WRITE_BATCH {
                for _ in left..WRITE_BATCH {
                    writer.put(item); // so that the last batch is a full one
                }
                left = WRITE_BATCH;
            }
        }
        go.send(()).unwrap();
        let limit = Instant::now() + Duration::from_secs(5);
        while writer.drops.dropping.load(Ordering::Relaxed) {
            assert!(Instant::now() < limit, "the episode has not ended");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
