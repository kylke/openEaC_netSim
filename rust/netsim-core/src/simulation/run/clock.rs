// SPDX-License-Identifier: Apache-2.0
//! The clock of a Simulation in simulation time (adr/0007,
//! `docs/design/simulation-time.md`): one thread that gives every ECU under
//! test its Frames, lets them all run one Step, waits until each stands still
//! again, and only then moves on. With an outside connection, it also waits for
//! the clock the outside tools share, before each of its steps. Nothing in it follows the host's clock but
//! the pace and the notes, so two runs give the same Trace.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{item, lock, EcuState, Event, Failure, FramesSentBy, Inner, Node, Simulation, SimulationError, WriteItem, EXIT_GRACE};
use crate::channel::Frame;
use crate::connection::{ConnectionKind, NextStep, OutsideConnection, SetupConnection};
use crate::ecu::Ecu;
use crate::manifest::EcuManifest;
use crate::network::Network;
use crate::paths::strerror;
use crate::pyfmt::seconds;
use crate::rest_of_bus::{FrameSink, Schedule};
use crate::step::{
    new_token, push_run, push_step_frame, push_step_hello_request, StepEnd, StepPipes, OPEN_RETRY, STEP_VERSION, WAIT_SLICE,
};
use crate::trace::{Dir, Entry};

/// The size of a Step, unless asked otherwise.
pub const DEFAULT_STEP: Duration = Duration::from_millis(1);
/// An ECU ends each Step a few microseconds late: with smaller ones, it would
/// spend its time on that and not on its software.
pub const MIN_STEP: Duration = Duration::from_micros(100);
/// An ECU's `time_us` wraps: a longer Step would leave open when a Frame was sent.
pub const MAX_STEP: Duration = Duration::from_secs(30 * 60);
/// The Rest of Bus starts at the end of the first Step at or after this: an
/// ECU then has started its CAN controllers, or it would miss the Frames sent
/// once at start.
const REST_OF_BUS_START_NS: u64 = 1_000_000;
/// How long an ECU may take for a Step before a note names it.
const SLOW_STEP: Duration = Duration::from_secs(1);
/// At real time, the delay that is made up for; a longer one is not.
const MAKE_UP: Duration = Duration::from_millis(100);
/// How long after a stop a subscriber that is behind is still waited for, in all.
pub(super) const STOP_PATIENCE: Duration = Duration::from_secs(1);
/// How often to look for room in the channel of a subscriber that is behind.
pub(super) const ROOM_RETRY: Duration = Duration::from_micros(500);

/// How fast simulation time passes. It changes no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// As fast as the computer can.
    Fastest,
    /// At most as fast as real time.
    RealTime,
}

/// How a Simulation runs in simulation time.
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
type Arrived = (u64, Arc<str>, Frame);

/// Frames of the Rest of Bus for the next Step, with their bus.
type Sent = Arc<Mutex<Vec<(Arc<str>, WriteItem)>>>;

/// How far the clock may go (`Simulation::run_until`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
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
    step_ns: u64,
    end_ns: Option<u64>,
    pace: Mutex<Pace>,
    now_ns: AtomicU64,
    sent: Sent,
    /// From outside, not given yet.
    arrived: Mutex<Vec<Arrived>>,
    /// The outside connection's clock could not go on.
    broken: AtomicBool,
    held: bool,
    /// What it has waited for longer than `SLOW_STEP`.
    waits_for: Mutex<Option<String>>,
    /// A change is told through `Inner::stop_changed`, whose lock is taken first.
    hold: Mutex<Hold>,
}

impl TimeState {
    fn new(time: SimulationTime) -> Result<TimeState, SimulationError> {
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
    fn send(&self, can_id: u32, data: &[u8]) -> std::io::Result<()> {
        lock(&self.sent).push((self.bus.clone(), item(can_id, data, false)));
        Ok(())
    }
}

/// An ECU under test that stands still.
pub(super) struct Stepped {
    /// Its index in the Simulation.
    ecu: usize,
    pipes: StepPipes,
    process: Option<Ecu>,
    /// Its buses, each with the controller on it.
    channels: Vec<(Arc<str>, u8)>,
    /// Its clock less the Simulation's: not 0 when it ran before, or started again.
    ahead_ns: i64,
    /// Where it stands, on its clock.
    at_ns: u64,
    /// What it gets for the next Step.
    wire: Vec<u8>,
}

impl Stepped {
    pub(super) fn is_on(&self, bus: &str) -> bool {
        self.channels.iter().any(|(b, _)| **b == *bus)
    }

    /// The simulation time of a Frame it sent in the Step that began at
    /// `at_ns`: its `time_us` wraps every 2^32 µs, and is near `at_ns`.
    fn simulation_time_us(&self, time_us: u32) -> u64 {
        let at_us = self.at_ns / 1000;
        let near = i64::from(time_us.wrapping_sub(at_us as u32) as i32);
        at_us.saturating_add_signed(near).saturating_add_signed(-(self.ahead_ns / 1000))
    }
}

/// The outside connection, whose clock the Simulation follows.
struct Outside {
    /// Its index in the Simulation.
    i: usize,
    open: Arc<dyn OutsideConnection>,
    /// Those of its buses where sending failed: noted once each.
    failing: Vec<Arc<str>>,
}

/// A Frame that was sent and is not given to the others yet.
struct Waiting {
    time_us: u64,
    from: Node,
    bus: Arc<str>,
    frame: Frame,
}

impl Inner {
    /// Starts an ECU under test, or attaches to it: it then stands still.
    /// `None` when it failed.
    pub(super) fn start_stepped(self: &Arc<Self>, i: usize) -> Option<Stepped> {
        self.set_ecu(i, EcuState::Starting, None, None);
        let e = &self.ecus[i];
        if e.attach && !e.explicit_attach {
            self.note(Some(i), "the manifest has no step command: attaching to the running ECU");
        }
        match self.reach(i) {
            Ok(stepped) => {
                lock(&e.run).frames_sent_by = Some(FramesSentBy::Ecu);
                self.set_ecu(i, EcuState::Running, None, None);
                Some(stepped)
            }
            Err((reason, failure)) => {
                self.fail(i, reason, failure);
                None
            }
        }
    }

    fn reach(self: &Arc<Self>, i: usize) -> Result<Stepped, (String, Failure)> {
        let e = &self.ecus[i];
        let m = &e.manifest;
        let step = m.step.as_ref().expect("checked when the Simulation was made");
        let failed = |text: String| (format!("cannot reach it through its step pipes: {text}"), Failure::Start);
        let mut process = None;
        if !e.attach {
            let sim = Arc::downgrade(self);
            let builder = m
                .step_process()
                .expect("a step command: it is not attached to")
                .on_console(move |line| {
                    if let Some(sim) = sim.upgrade() {
                        sim.console(i, line);
                    }
                });
            let command = step.command.as_deref().unwrap_or_default().join(" ");
            self.note(Some(i), &format!("starting {command}"));
            let started = builder.spawn().map_err(|e| (e.to_string(), Failure::Start))?;
            lock(&e.run).process = Some(started.clone());
            process = Some(started);
        }
        let deadline = Instant::now() + self.connect_timeout;
        let exited = || process.as_ref().and_then(Ecu::poll);
        let go_on = || !self.stopping() && exited().is_none() && Instant::now() < deadline;
        let gave_up = || match exited() {
            Some(code) => failed(format!("its command exited with status {code}")),
            None if self.stopping() => failed("the Simulation stops".into()),
            None => failed(format!("no hello within {} s", seconds(self.connect_timeout))),
        };
        let mut pipes = loop {
            match StepPipes::open(&step.input, &step.output) {
                Ok(Some(pipes)) => break pipes,
                Ok(None) if go_on() => std::thread::sleep(OPEN_RETRY),
                Ok(None) => return Err(gave_up()),
                Err(e) => return Err(failed(strerror(&e))),
            }
        };
        // one netsim started sends its hello by itself
        let token = if e.attach { new_token() } else { 0 };
        if e.attach {
            let mut request = Vec::new();
            push_step_hello_request(token, &mut request);
            if !pipes.write(&request, &mut || go_on()) {
                return Err(gave_up());
            }
        }
        let (controllers, at_ns) = pipes.hello(token, go_on).map_err(|end| match end {
            StepEnd::Protocol(e) => (e.to_string(), Failure::Protocol),
            _ => gave_up(),
        })?;
        let has: Vec<String> = (0..32).filter(|n| controllers & (1 << n) != 0).map(|n| n.to_string()).collect();
        let has = has.join(", ");
        let mut channels = Vec::new();
        for c in &m.channels {
            let id = c.controller.expect("checked with the manifest") as u8;
            if controllers & (1 << id) == 0 {
                let text = format!("bus {}: the ECU has no CAN controller {id} (it has {has})", c.bus);
                return Err((text, Failure::Start));
            }
            channels.push((Arc::from(c.bus.as_str()), id));
        }
        // One that was started is at the time 0 of its clock, but for what
        // its CAN driver did before the hello.
        let (ahead_ns, how) = if e.attach {
            (at_ns as i64, format!("joined at {:.6} s of its clock: ", at_ns as f64 / 1e9))
        } else {
            (0, String::new())
        };
        self.note(
            Some(i),
            &format!("{how}step protocol version {STEP_VERSION}, CAN controllers {has}"),
        );
        Ok(Stepped {
            ecu: i,
            pipes,
            process,
            channels,
            ahead_ns,
            at_ns,
            wire: Vec::new(),
        })
    }

    /// Starts the clock, with the ECUs under test that stand still.
    pub(super) fn start_clock(self: &Arc<Self>, ecus: Vec<Stepped>) {
        let time = self.time.as_ref().expect("a Simulation in simulation time");
        time.now_ns.store(0, Ordering::Relaxed);
        lock(&time.sent).clear();
        *lock(&time.hold) = if time.held { Hold::Until(0) } else { Hold::Free };
        let clock = Clock {
            sim: self.clone(),
            schedule: lock(&self.rest).as_ref().map(|rest| rest.schedule()),
            now_ns: 0,
            // Without an ECU under test, the Rest of Bus plays for the outside.
            plays_alone: self.ecus.is_empty() && !self.connections.is_empty(),
            outside: self.connections.iter().enumerate().find_map(|(i, c)| {
                let open = lock(&c.open).clone()?;
                Some(Outside {
                    i,
                    open,
                    failing: Vec::new(),
                })
            }),
            granted_ns: if self.connections.is_empty() { u64::MAX } else { 0 },
            given_us: 0,
            ecus,
            waiting: Vec::new(),
            paced_from: None,
        };
        let thread = std::thread::Builder::new().name("clock".into()).spawn(move || clock.run());
        match thread {
            Ok(thread) => *lock(&self.watcher) = Some(thread),
            Err(e) => {
                self.note(None, &format!("cannot start the clock: {}", strerror(&e)));
                self.set_hold(Hold::NoClock);
                self.set_ended(true);
            }
        }
    }

    fn set_hold(&self, hold: Hold) {
        let stop = lock(&self.stop);
        *lock(&self.time.as_ref().expect("a Simulation in simulation time").hold) = hold;
        drop(stop);
        self.stop_changed.notify_all();
    }
}

struct Clock {
    sim: Arc<Inner>,
    schedule: Option<Schedule>,
    now_ns: u64,
    /// Those that run, in the setup's order.
    ecus: Vec<Stepped>,
    /// It goes on without an ECU under test: there never was one.
    plays_alone: bool,
    outside: Option<Outside>,
    /// How far the outside connection's clock lets it go; without one, for ever.
    granted_ns: u64,
    /// When it last gave the Frames sent.
    given_us: u64,
    waiting: Vec<Waiting>,
    /// At real time: a moment of the host's clock, and the simulation time then.
    paced_from: Option<(Instant, u64)>,
}

impl Clock {
    fn time(&self) -> &TimeState {
        self.sim.time.as_ref().expect("a Simulation in simulation time")
    }

    fn run(mut self) {
        let end_ns = self.time().end_ns.unwrap_or(u64::MAX);
        while !self.sim.stopping() {
            let last = self.ecus.is_empty() && !self.plays_alone;
            if last {
                self.now_ns = end_ns; // no later Step: what they sent last counts too
            }
            let goes_on = last || self.now_ns < self.granted_ns || self.next_shared_step();
            self.deliver_sent(!goes_on);
            if !goes_on || last || self.now_ns >= end_ns {
                break;
            }
            let Some(target) = self.hold() else { break };
            self.deliver_rest_of_bus();
            let until = (self.now_ns + self.time().step_ns).min(end_ns).min(target).min(self.granted_ns);
            self.step(until);
            self.now_ns = until;
            self.time().now_ns.store(until, Ordering::Relaxed);
            self.pace();
        }
        self.read_consoles();
        self.sim.set_hold(Hold::NoClock);
        self.sim.set_ended(true);
    }

    /// Finishes the step of the outside connection's clock and waits for its
    /// next. False when there is none.
    fn next_shared_step(&mut self) -> bool {
        let sim = self.sim.clone();
        let Some(outside) = &self.outside else { return false }; // it stopped while opening
        let kind = sim.connections[outside.i].kind.name();
        let at = self.now_ns as f64 / 1e9;
        let (since, mut slow) = (Instant::now(), false);
        let next = outside.open.next_step(&mut || {
            if !slow && since.elapsed() >= SLOW_STEP {
                slow = true;
                *lock(&self.time().waits_for) = Some(kind.to_string());
                // the connection says itself what its start waits for
                if self.now_ns > 0 {
                    let text = "the Simulation waits for the outside tools";
                    sim.note(None, &format!("{kind}: {text}, at {at:.6} s: one has not finished its step"));
                }
            }
            !sim.stopping()
        });
        if slow {
            *lock(&self.time().waits_for) = None;
        }
        match next {
            NextStep::Started => {
                if slow && self.now_ns > 0 {
                    let waited = since.elapsed().as_secs_f64();
                    sim.note(None, &format!("{kind}: the Simulation goes on after {waited:.1} s"));
                }
                self.granted_ns = self.now_ns + self.time().step_ns;
                return true;
            }
            NextStep::Ended => sim.note(None, &format!("{kind}: the outside ended the run, at {at:.6} s")),
            NextStep::Broken(why) => {
                self.time().broken.store(true, Ordering::Relaxed);
                sim.note(None, &format!("{kind}: the run cannot go on, at {at:.6} s: {why}"));
            }
            NextStep::GaveUp => {}
        }
        false
    }

    /// Stands still when it has reached the time it may run to, until it may go
    /// on: until when (ns)? `None` when the Simulation stops.
    fn hold(&mut self) -> Option<u64> {
        let sim = self.sim.clone();
        let hold = &self.time().hold;
        let may_go = |hold: Hold, now_ns| match hold {
            Hold::Free => Some(u64::MAX),
            Hold::Until(t) if t > now_ns => Some(t),
            _ => None,
        };
        if let Some(until) = may_go(*lock(hold), self.now_ns) {
            return Some(until);
        }
        self.read_consoles();
        let mut stop = lock(&sim.stop);
        // a run_until() may have come meanwhile: it is not lost
        if may_go(*lock(hold), self.now_ns).is_none() {
            *lock(hold) = Hold::Stands;
            sim.stop_changed.notify_all();
        }
        let until = loop {
            if *stop {
                return None;
            }
            if let Some(until) = may_go(*lock(hold), self.now_ns) {
                break until;
            }
            stop = sim.stop_changed.wait(stop).unwrap_or_else(|e| e.into_inner());
        };
        drop(stop);
        self.paced_from = None; // the time it stood still is not made up for
        Some(until)
    }

    /// Waits until the console lines the ECUs wrote so far are told.
    fn read_consoles(&self) {
        for ecu in &self.ecus {
            self.read_console(ecu);
        }
    }

    fn read_console(&self, ecu: &Stepped) {
        if let Some(process) = &ecu.process {
            process.wait_console_read(|| !self.sim.stopping());
        }
    }

    /// Gives the Frames that the ECUs sent up to now, and the outside before
    /// its step that begins now, to those they are for, for the next Step, and
    /// to the Trace, in the order of their times. `all`: whenever they were
    /// sent, as there is no next Step.
    fn deliver_sent(&mut self, all: bool) {
        let now_us = self.now_ns / 1000;
        // An ECU ends a Step a little late: a Frame it sent after now stays for the next.
        let (mut due, later): (Vec<Waiting>, Vec<Waiting>) = self.waiting.drain(..).partition(|w| w.time_us <= now_us);
        self.waiting = later;
        due.extend(self.take_arrived(all));
        due.sort_by_key(|w| w.time_us); // stable: the setup's order at the same time, then the outside
        self.given_us = now_us;
        for w in due {
            self.give(&w.bus, &item(w.frame.can_id, w.frame.data(), w.frame.extended), Some(w.from));
            match w.from {
                Node::Ecu(i) => {
                    let ecu = self.sim.ecus[i].ecu.clone();
                    self.trace(Dir::Rx, w.bus, w.frame, Some(ecu), w.time_us);
                }
                Node::Outside(i) => {
                    let start = *lock(&self.sim.trace_start);
                    let ecus = &self.sim.connections[i].setup.ecus;
                    let entry = Entry::outside(&self.sim.network, w.bus, w.frame, ecus, start).at(w.time_us);
                    self.sim.emit(Event::Trace(entry));
                }
            }
        }
    }

    /// The Frames from outside that are due. One sent in the step that begins
    /// now may be here already, or not: it always waits for the next. Tools send
    /// at the same moment, and arrive in any order: they are put in that of the
    /// buses and the ids. Only those of one id on one bus keep the order they
    /// came in, which is their sender's.
    fn take_arrived(&mut self, all: bool) -> Vec<Waiting> {
        let Some(outside) = &self.outside else { return Vec::new() };
        let before_ns = match all {
            // not what the outside sends without the Simulation, once it stopped
            true => self.now_ns + 1,
            // its step began then; none did when no ECU under test started
            false => self.granted_ns.saturating_sub(self.time().step_ns),
        };
        let (mut due, later): (Vec<Arrived>, Vec<Arrived>) = {
            let mut arrived = lock(&self.time().arrived);
            arrived.drain(..).partition(|(time_ns, ..)| *time_ns < before_ns)
        };
        // what came meanwhile stays behind them
        lock(&self.time().arrived).splice(0..0, later);
        let place = |bus: &str| self.sim.routers.iter().position(|r| *r.name == *bus);
        due.sort_by_cached_key(|(time_ns, bus, f)| (*time_ns, place(bus), f.extended, f.can_id));
        let from = Node::Outside(outside.i);
        let due = due.into_iter().map(|(time_ns, bus, frame)| Waiting {
            // the Trace never goes back
            time_us: (time_ns / 1000).max(self.given_us),
            from,
            bus,
            frame,
        });
        due.collect()
    }

    /// Gives the Rest of Bus's Frames that are due to the ECUs and the Trace.
    fn deliver_rest_of_bus(&mut self) {
        let now_us = self.now_ns / 1000;
        // Before the first Step no CAN controller is started: an ECU would
        // miss the Frames sent once at start.
        if self.now_ns >= REST_OF_BUS_START_NS {
            if let Some(schedule) = &mut self.schedule {
                let _ = schedule.send_due(self.now_ns); // its sinks never fail
            }
            let sent = std::mem::take(&mut *lock(&self.time().sent));
            for (bus, item) in sent {
                self.give(&bus, &item, None);
                let (can_id, data, len, extended) = item;
                if let Some(frame) = Frame::new(can_id, &data[..len as usize], 0, extended, Instant::now()) {
                    self.trace(Dir::Tx, bus, frame, None, now_us);
                }
            }
        }
    }

    /// Queues a Frame for every ECU on the bus, and sends it outside, but not to
    /// where it is from.
    fn give(&mut self, bus: &Arc<str>, (can_id, data, len, extended): &WriteItem, from: Option<Node>) {
        let data = &data[..*len as usize];
        for ecu in self.ecus.iter_mut().filter(|e| Some(Node::Ecu(e.ecu)) != from) {
            if let Some((_, controller)) = ecu.channels.iter().find(|(b, _)| *b == *bus) {
                push_step_frame(*controller, *can_id, data, *extended, &mut ecu.wire);
            }
        }
        let Some(outside) = self.outside.as_mut().filter(|o| Some(Node::Outside(o.i)) != from) else {
            return;
        };
        let connection = &self.sim.connections[outside.i];
        if connection.setup.buses.iter().any(|b| *b.bus == **bus) {
            if let Err(error) = outside.open.send(bus, *can_id, data, *extended) {
                if !outside.failing.contains(bus) {
                    outside.failing.push(bus.clone());
                    let kind = connection.kind.name();
                    self.sim.note(None, &format!("{kind}: bus {bus}: cannot send: {error}"));
                }
            }
        }
    }

    fn trace(&self, dir: Dir, bus: Arc<str>, frame: Frame, ecu: Option<Arc<str>>, time_us: u64) {
        let start = *lock(&self.sim.trace_start);
        let entry = Entry::new(&self.sim.network, dir, bus, frame, ecu, start).at(time_us);
        self.sim.emit(Event::Trace(entry));
    }

    /// Lets every ECU run until then, at the same time, and waits for them all.
    fn step(&mut self, until_ns: u64) {
        let sim = self.sim.clone();
        for ecu in &mut self.ecus {
            push_run(until_ns.saturating_add_signed(ecu.ahead_ns), &mut ecu.wire);
            // One that ended is seen below, where it is waited for.
            let mut patience = Patience::new(&sim, ecu.ecu, ecu.process.clone(), self.now_ns);
            ecu.pipes.write(&ecu.wire, &mut || patience.wait());
            ecu.wire.clear();
        }
        let mut ended = Vec::new();
        for (k, ecu) in self.ecus.iter_mut().enumerate() {
            let mut patience = Patience::new(&sim, ecu.ecu, ecu.process.clone(), self.now_ns);
            let mut sent = Vec::new();
            let end = ecu
                .pipes
                .finish(|| patience.wait(), |controller, frame| sent.push((controller, frame)));
            for (controller, frame) in sent {
                // a controller that is on no bus of the manifest: not simulated
                if let Some((bus, _)) = ecu.channels.iter().find(|(_, c)| *c == controller) {
                    self.waiting.push(Waiting {
                        time_us: ecu.simulation_time_us(frame.time_us),
                        from: Node::Ecu(ecu.ecu),
                        bus: bus.clone(),
                        frame,
                    });
                }
            }
            match end {
                StepEnd::Done { time_ns } => {
                    ecu.at_ns = time_ns;
                    patience.done();
                }
                StepEnd::Restarted { .. } => {
                    // It misses the rest of this Step, and goes on with the next.
                    // Records for its earlier life may still be in the pipe, an old
                    // `run` among them: the answer to a request comes after them all.
                    let token = new_token();
                    let mut request = Vec::new();
                    push_step_hello_request(token, &mut request);
                    ecu.pipes.write(&request, &mut || patience.wait());
                    let time_ns = match ecu.pipes.hello(token, || patience.wait()) {
                        Ok((_, time_ns)) => time_ns,
                        Err(_) if sim.stopping() => return,
                        Err(end) => {
                            ended.push((k, end));
                            continue;
                        }
                    };
                    ecu.at_ns = time_ns;
                    ecu.ahead_ns = time_ns as i64 - until_ns as i64;
                    let at = until_ns as f64 / 1e9;
                    let note = format!("started again: its clock goes on from {at:.6} s, the end of this Step");
                    sim.note(Some(ecu.ecu), &note);
                }
                StepEnd::Abandoned if sim.stopping() => return,
                end => ended.push((k, end)),
            }
        }
        for (k, end) in ended.into_iter().rev() {
            let ecu = self.ecus.remove(k);
            let (state, reason, failure) = match end {
                StepEnd::Protocol(e) => (EcuState::Failed, e.to_string(), Some(Failure::Protocol)),
                _ => match exit_status(ecu.process.as_ref()) {
                    Some(code) => (EcuState::Exited, format!("exited with status {code}"), None),
                    None => (EcuState::Closed, "its step pipes closed".to_string(), None),
                },
            };
            self.read_console(&ecu); // no later read_consoles() knows it
            sim.end(ecu.ecu, state, reason, failure);
        }
    }

    /// At real time, waits until as much time has passed on the host's clock.
    fn pace(&mut self) {
        let sim = self.sim.clone();
        let time = self.time();
        let mut stop = lock(&sim.stop);
        loop {
            if *stop {
                return;
            }
            if *lock(&time.pace) == Pace::Fastest {
                self.paced_from = None;
                return;
            }
            let now = Instant::now();
            let (host, from_ns) = self.paced_from.unwrap_or((now, self.now_ns));
            let due = host + Duration::from_nanos(self.now_ns - from_ns);
            if now >= due {
                let late = now - due > MAKE_UP;
                self.paced_from = Some(if late { (now, self.now_ns) } else { (host, from_ns) });
                return;
            }
            // set_pace() and stop() wake it
            stop = sim.stop_changed.wait_timeout(stop, due - now).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// Waits for an ECU for as long as it takes, and says so when it is long.
struct Patience<'a> {
    sim: &'a Inner,
    ecu: usize,
    process: Option<Ecu>,
    since: Instant,
    at_ns: u64,
    noted: bool,
}

impl Patience<'_> {
    fn new(sim: &Inner, ecu: usize, process: Option<Ecu>, at_ns: u64) -> Patience<'_> {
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
    fn wait(&mut self) -> bool {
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
        if let Some(time) = &self.sim.time {
            *lock(&time.waits_for) = what;
        }
    }

    fn done(&self) {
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

/// The exit status of a command whose ECU closed its pipes: most likely it is exiting.
fn exit_status(process: Option<&Ecu>) -> Option<i32> {
    let process = process?;
    let deadline = Instant::now() + EXIT_GRACE;
    loop {
        let code = process.poll();
        if code.is_some() || Instant::now() >= deadline {
            return code;
        }
        std::thread::sleep(OPEN_RETRY);
    }
}

/// Every ECU under test can run in simulation time.
pub(in crate::simulation) fn check_steps(ecus: &[(EcuManifest, bool)]) -> Result<(), SimulationError> {
    match ecus.iter().find(|(m, _)| m.step.is_none()) {
        None => Ok(()),
        Some((m, _)) => Err(SimulationError::Setup(format!(
            "{}: {} cannot run in simulation time: its ECU Manifest has no `step`. Add one, which says how to run \
             it one Step at a time (spec/ecu-manifest.md, Simulation time), or run in host time",
            m.path.display(),
            m.application
        ))),
    }
}

impl Simulation {
    /// As `new`, to run in simulation time (adr/0007). Fails when an ECU under
    /// test cannot be stepped, and names it.
    pub fn in_simulation_time(
        network: Network,
        ecus: Vec<(EcuManifest, bool)>,
        rest_of_bus: bool,
        connect_timeout: Duration,
        time: SimulationTime,
    ) -> Result<Simulation, SimulationError> {
        Simulation::on_shared_clock(network, ecus, rest_of_bus, connect_timeout, time, None)
    }

    /// As `in_simulation_time`, following the clock of the outside connection, if
    /// there is one. That is not checked here, as in `with_connections`.
    pub(in crate::simulation) fn on_shared_clock(
        network: Network,
        ecus: Vec<(EcuManifest, bool)>,
        rest_of_bus: bool,
        connect_timeout: Duration,
        time: SimulationTime,
        connection: Option<(Arc<dyn ConnectionKind>, SetupConnection)>,
    ) -> Result<Simulation, SimulationError> {
        check_steps(&ecus)?;
        let time = TimeState::new(time)?;
        Ok(Simulation::make(
            network,
            ecus,
            rest_of_bus,
            connect_timeout,
            connection.into_iter().collect(),
            Some(time),
        ))
    }

    /// The simulation time reached, from the last start; `None` in host time.
    pub fn simulation_time(&self) -> Option<Duration> {
        let time = self.inner.time.as_ref()?;
        Some(Duration::from_nanos(time.now_ns.load(Ordering::Relaxed)))
    }

    /// The ECU Application the Simulation has waited for longer than 1 s,
    /// because it has not finished its Step (at a breakpoint, say); or the kind of
    /// its outside connection, when it waits for the outside tools.
    pub fn waits_for(&self) -> Option<String> {
        lock(&self.inner.time.as_ref()?.waits_for).clone()
    }

    /// Whether the last run ended because the clock of its outside connection
    /// could not go on: a note says why.
    pub fn clock_broke(&self) -> bool {
        self.inner.time.as_ref().is_some_and(|t| t.broken.load(Ordering::Relaxed))
    }

    /// Runs until that simulation time, counted from the start, and stands
    /// still there: true once it does. What the ECUs sent and wrote on their
    /// consoles up to then has been told; what `set()` and `silence()` then
    /// change counts from there. False when the Simulation ended or was stopped
    /// before, does not run, or is in host time. Where it stands at a later
    /// time already, it stays; of several callers, the latest time counts.
    ///
    /// It waits for ever for an ECU, and for a subscriber whose channel is full:
    /// one read by this same thread needs room for all that comes meanwhile.
    pub fn run_until(&self, time: Duration) -> bool {
        let sim = &self.inner;
        let Some(state) = &sim.time else { return false };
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

    /// Changes how fast simulation time passes, at any moment. It does nothing
    /// in host time.
    pub fn set_pace(&self, pace: Pace) {
        if let Some(time) = &self.inner.time {
            *lock(&time.pace) = pace;
            // taken and left: a clock about to wait has seen the pace, or is waiting
            drop(lock(&self.inner.stop));
            self.inner.stop_changed.notify_all();
        }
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
