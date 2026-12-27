// SPDX-License-Identifier: Apache-2.0
//! The clock of a Simulation (adr/0007, `docs/design/simulation-time.md`): one
//! thread that gives every ECU under test its Frames, lets them all run one
//! Step, waits until each stands still again, and only then moves on. With an
//! outside connection, it also waits for the clock the outside tools share,
//! before each of its steps. Nothing in it follows the host's clock but the
//! pace and the notes, so two runs give the same Trace.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::info::{EcuState, Failure};
use super::patience::{Patience, SLOW_STEP};
use super::time::{Arrived, Hold, Pace, TimeState};
use super::under_test::{exit_status, Stepped};
use super::{Event, Inner, Node};
use crate::connection::{NextStep, OutsideConnection};
use crate::frame::Frame;
use crate::lock;
use crate::paths::strerror;
use crate::rest_of_bus::Schedule;
use crate::step::{new_token, push_run, push_step_frame, push_step_hello_request, StepEnd};
use crate::trace::{Dir, Entry};

/// The Rest of Bus starts at the end of the first Step at or after this: an
/// ECU then has started its CAN controllers, or it would miss the Frames sent
/// once at start.
const REST_OF_BUS_START_NS: u64 = 1_000_000;
/// At real time, the delay that is made up for; a longer one is not.
const MAKE_UP: Duration = Duration::from_millis(100);

/// The outside connection, whose clock the Simulation follows.
struct Outside {
    kind: String,
    /// The buses it shares.
    buses: Vec<String>,
    /// The ECUs played outside.
    ecus: Vec<String>,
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
    /// Starts the clock, with the ECUs under test that stand still.
    pub(super) fn start_clock(self: &Arc<Self>, ecus: Vec<Stepped>) {
        let time = &self.time;
        time.now_ns.store(0, Ordering::Relaxed);
        lock(&time.sent).clear();
        *lock(&time.hold) = if time.held { Hold::Until(0) } else { Hold::Free };
        let clock = Clock {
            sim: self.clone(),
            schedule: lock(&self.rest).as_ref().map(|rest| rest.schedule()),
            now_ns: 0,
            // Without an ECU under test, the Rest of Bus plays for the outside.
            plays_alone: self.ecus.is_empty() && self.connection.is_some(),
            outside: self.connection.as_ref().and_then(|c| {
                let open = lock(&c.open).clone()?;
                Some(Outside {
                    kind: c.kind.name().to_string(),
                    buses: c.setup.buses.iter().map(|b| b.bus.clone()).collect(),
                    ecus: c.setup.ecus.clone(),
                    open,
                    failing: Vec::new(),
                })
            }),
            granted_ns: if self.connection.is_some() { 0 } else { u64::MAX },
            given_us: 0,
            ecus,
            waiting: Vec::new(),
            paced_from: None,
        };
        let thread = std::thread::Builder::new().name("clock".into()).spawn(move || clock.run());
        match thread {
            Ok(thread) => *lock(&self.clock) = Some(thread),
            Err(e) => {
                self.note(None, &format!("cannot start the clock: {}", strerror(&e)));
                self.set_hold(Hold::NoClock);
                self.set_ended(true);
            }
        }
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
        &self.sim.time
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
        let kind = &outside.kind;
        let at = self.now_ns as f64 / 1e9;
        let (since, mut slow) = (Instant::now(), false);
        let next = outside.open.next_step(&mut || {
            if !slow && since.elapsed() >= SLOW_STEP {
                slow = true;
                *lock(&self.time().waits_for) = Some(kind.clone());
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
            self.give(&w.bus, &w.frame, Some(w.from));
            match w.from {
                Node::Ecu(i) => {
                    let ecu = self.sim.ecus[i].ecu.clone();
                    self.trace(Dir::Rx, w.bus, w.frame, Some(ecu), w.time_us);
                }
                Node::Outside => {
                    let ecus = self.outside.as_ref().map_or(&[][..], |o| &o.ecus);
                    let entry = Entry::outside(&self.sim.network, w.bus, w.frame, ecus, w.time_us);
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
        if self.outside.is_none() {
            return Vec::new();
        }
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
        let place = |bus: &str| self.sim.buses.iter().position(|b| **b == *bus);
        due.sort_by_cached_key(|(time_ns, bus, f)| (*time_ns, place(bus), f.extended, f.can_id));
        let due = due.into_iter().map(|(time_ns, bus, frame)| Waiting {
            // the Trace never goes back
            time_us: (time_ns / 1000).max(self.given_us),
            from: Node::Outside,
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
                schedule.send_due(self.now_ns);
            }
            let sent = std::mem::take(&mut *lock(&self.time().sent));
            for (bus, frame) in sent {
                self.give(&bus, &frame, None);
                self.trace(Dir::Tx, bus, frame, None, now_us);
            }
        }
    }

    /// Queues a Frame for every ECU on the bus, and sends it outside, but not to
    /// where it is from.
    fn give(&mut self, bus: &Arc<str>, frame: &Frame, from: Option<Node>) {
        for ecu in self.ecus.iter_mut().filter(|e| Some(Node::Ecu(e.ecu)) != from) {
            if let Some((_, controller)) = ecu.channels.iter().find(|(b, _)| *b == *bus) {
                push_step_frame(*controller, frame.can_id, frame.data(), frame.extended, &mut ecu.wire);
            }
        }
        let Some(outside) = self.outside.as_mut().filter(|_| from != Some(Node::Outside)) else {
            return;
        };
        if outside.buses.iter().any(|b| *b == **bus) {
            if let Err(error) = outside.open.send(bus, frame.can_id, frame.data(), frame.extended) {
                if !outside.failing.contains(bus) {
                    outside.failing.push(bus.clone());
                    let kind = &outside.kind;
                    self.sim.note(None, &format!("{kind}: bus {bus}: cannot send: {error}"));
                }
            }
        }
    }

    fn trace(&self, dir: Dir, bus: Arc<str>, frame: Frame, ecu: Option<Arc<str>>, time_us: u64) {
        let entry = Entry::new(&self.sim.network, dir, bus, frame, ecu, time_us);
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
