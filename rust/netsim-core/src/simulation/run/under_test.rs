// SPDX-License-Identifier: Apache-2.0
//! The ECUs under test of a Simulation: starting or joining each one, its
//! state, its console and its end.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::events::Event;
use super::info::{EcuInfo, EcuState, Failure, FramesSentBy};
use super::Inner;
use crate::ecu::Ecu;
use crate::lock;
use crate::manifest::EcuManifest;
use crate::paths::strerror;
use crate::pyfmt::seconds;
use crate::step::{new_token, push_step_hello_request, StepEnd, StepPipes, OPEN_RETRY, STEP_VERSION};

/// Console lines kept per ECU under test.
const CONSOLE_LINES: usize = 200;
/// How long an ECU whose pipes closed has for its command to exit, to report "exited".
const EXIT_GRACE: Duration = Duration::from_millis(500);

/// What changes while an ECU under test runs.
#[derive(Default)]
pub(super) struct EcuRun {
    pub(super) state: Option<EcuState>,
    pub(super) reason: Option<String>,
    pub(super) failure: Option<Failure>,
    pub(super) frames_sent_by: Option<FramesSentBy>,
    pub(super) ended_mid_run: bool,
    pub(super) console: VecDeque<String>,
    pub(super) process: Option<Ecu>,
}

pub(super) struct EcuUnderTest {
    pub(super) manifest: EcuManifest,
    pub(super) attach: bool,
    /// Asked for (not only because the manifest has no command).
    explicit_attach: bool,
    pub(super) application: Arc<str>,
    pub(super) ecu: Arc<str>,
    pub(super) run: Mutex<EcuRun>,
}

impl EcuUnderTest {
    pub(super) fn new(manifest: EcuManifest, attach: bool) -> EcuUnderTest {
        EcuUnderTest {
            attach: attach || manifest.command.is_none(),
            explicit_attach: attach,
            application: Arc::from(manifest.application.as_str()),
            ecu: Arc::from(manifest.ecu.as_str()),
            manifest,
            run: Mutex::default(),
        }
    }

    pub(super) fn info(&self, run: &EcuRun) -> EcuInfo {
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

    pub(super) fn state(&self) -> EcuState {
        lock(&self.run).state.unwrap_or(EcuState::Stopped)
    }
}

/// An ECU under test that stands still.
pub(super) struct Stepped {
    /// Its index in the Simulation.
    pub(super) ecu: usize,
    pub(super) pipes: StepPipes,
    pub(super) process: Option<Ecu>,
    /// Its buses, each with the controller on it.
    pub(super) channels: Vec<(Arc<str>, u8)>,
    /// Its clock less the Simulation's: not 0 when it ran before, or started again.
    pub(super) ahead_ns: i64,
    /// Where it stands, on its clock.
    pub(super) at_ns: u64,
    /// What it gets for the next Step.
    pub(super) wire: Vec<u8>,
}

impl Stepped {
    pub(super) fn is_on(&self, bus: &str) -> bool {
        self.channels.iter().any(|(b, _)| **b == *bus)
    }

    /// The simulation time of a Frame it sent in the Step that began at
    /// `at_ns`: its `time_us` wraps every 2^32 µs, and is near `at_ns`.
    pub(super) fn simulation_time_us(&self, time_us: u32) -> u64 {
        let at_us = self.at_ns / 1000;
        let near = i64::from(time_us.wrapping_sub(at_us as u32) as i32);
        at_us.saturating_add_signed(near).saturating_add_signed(-(self.ahead_ns / 1000))
    }
}

impl Inner {
    /// Starts an ECU under test, or attaches to it: it then stands still.
    /// `None` when it failed.
    pub(super) fn start_ecu(self: &Arc<Self>, i: usize) -> Option<Stepped> {
        self.set_ecu(i, EcuState::Starting, None, None);
        let e = &self.ecus[i];
        if e.attach && !e.explicit_attach {
            self.note(Some(i), "the manifest has no command: attaching to the running ECU");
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
        let failed = |text: String| (format!("cannot reach it through its step pipes: {text}"), Failure::Start);
        let mut process = None;
        if !e.attach {
            let sim = Arc::downgrade(self);
            let builder = m.process().expect("a command: it is not attached to").on_console(move |line| {
                if let Some(sim) = sim.upgrade() {
                    sim.console(i, line);
                }
            });
            let command = m.command.as_deref().unwrap_or_default().join(" ");
            self.note(Some(i), &format!("starting {command}"));
            let started = builder
                .start()
                .map_err(|e| (format!("cannot start: {}", strerror(&e)), Failure::Start))?;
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
            match StepPipes::open(&m.step.input, &m.step.output) {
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
            let id = c.controller;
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

    pub(super) fn set_ecu(&self, i: usize, state: EcuState, reason: Option<String>, failure: Option<Failure>) {
        let info = {
            let mut run = lock(&self.ecus[i].run);
            run.state = Some(state);
            run.reason = reason;
            run.failure = failure;
            self.ecus[i].info(&run)
        };
        self.emit(Event::Ecu(info));
    }

    pub(super) fn emit_ecu(&self, i: usize) {
        let info = self.ecus[i].info(&lock(&self.ecus[i].run));
        self.emit(Event::Ecu(info));
    }

    pub(super) fn console(&self, i: usize, line: &str) {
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
    pub(super) fn release(&self, i: usize) {
        let process = lock(&self.ecus[i].run).process.clone();
        if let Some(process) = process {
            process.stop();
        }
    }

    pub(super) fn fail(&self, i: usize, reason: String, failure: Failure) {
        self.release(i);
        self.note(Some(i), &reason);
        self.set_ecu(i, EcuState::Failed, Some(reason), Some(failure));
    }

    /// An ECU under test that ended mid-run falls silent: the Rest of Bus,
    /// built at start, does not take it over.
    pub(super) fn end(&self, i: usize, state: EcuState, reason: String, failure: Option<Failure>) {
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
}

/// The exit status of a command whose ECU closed its pipes: most likely it is exiting.
pub(super) fn exit_status(process: Option<&Ecu>) -> Option<i32> {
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
