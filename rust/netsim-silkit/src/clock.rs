// SPDX-License-Identifier: Apache-2.0
//! netsim in SIL Kit's virtual time (adr/0007, `docs/design/sil-kit.md`): it
//! starts and stops together with the programs that SIL Kit's system controller
//! names, and they grant each other every step.

use std::collections::BTreeMap;
use std::ffi::{c_void, CStr};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use netsim_core::connection::{ConnectionEvents, NextStep};

use crate::api::{Api, Clock, ClockHandlers, Handle, STATE_ERROR, STATE_SHUTDOWN};
use crate::Context;

/// How often to ask whether to go on waiting. A step that comes ends the wait at once.
const WAIT_SLICE: Duration = Duration::from_millis(20);
/// How long to wait for the start before a note says what it needs, and how long
/// a tool may take to say that it takes part.
const PATIENCE: Duration = Duration::from_secs(1);
/// How long the end of the run may take before netsim leaves all the same.
const SHUT_DOWN: Duration = Duration::from_secs(2);
/// The names of SIL Kit's own programs: the controller's unless it is given another.
const REGISTRY: &str = "SilKitRegistry";
const CONTROLLER: &str = "SystemController";

pub const HANDLERS: ClockHandlers = ClockHandlers {
    step: on_step,
    stopping: on_stopping,
    shut_down: on_shut_down,
    aborted: on_aborted,
};

/// Another program on the registry.
struct Tool {
    joined: Instant,
    /// It starts and stops with others. SIL Kit does not say, of one that does,
    /// whether it follows the virtual time too.
    takes_part: bool,
    /// Why it cannot take part (any more), if so.
    failed: Option<String>,
    /// It was there when the clock started.
    from_start: bool,
    noted: bool,
}

#[derive(Default)]
struct State {
    /// The first step came.
    started: Option<Instant>,
    /// A step was granted, and the Simulation does not know yet.
    granted: bool,
    /// The Simulation runs a step.
    running: bool,
    /// How many steps were granted.
    steps: u64,
    over: Option<NextStep>,
    /// netsim's part has ended in order, and the others know.
    shut_down: bool,
    /// The last program that was lost, or reported an error, and why.
    lost: Option<String>,
    tools: BTreeMap<String, Tool>,
}

/// The common run, as netsim knows it. Its handlers run in a SIL Kit thread.
pub struct Run {
    state: Mutex<State>,
    changed: Condvar,
    events: ConnectionEvents,
    registry: String,
    name: String,
    step_ns: u64,
}

impl Run {
    pub fn new(events: ConnectionEvents, registry: &CStr, name: &CStr, step: Duration) -> Run {
        Run {
            state: Mutex::default(),
            changed: Condvar::new(),
            events,
            registry: registry.to_string_lossy().into_owned(),
            name: name.to_string_lossy().into_owned(),
            step_ns: step.as_nanos() as u64,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state());
        self.changed.notify_all();
    }

    pub fn joined(&self, name: String) {
        if name == REGISTRY {
            return;
        }
        let tool = Tool {
            joined: Instant::now(),
            takes_part: false,
            failed: None,
            from_start: false,
            noted: false,
        };
        // its status may have come first
        self.state().tools.entry(name).or_insert(tool);
    }

    pub fn left(&self, name: &str) {
        self.state().tools.remove(name);
    }

    /// A program that starts and stops with others, netsim too, changed its state.
    pub fn status(&self, name: &str, status: i16, reason: &str) {
        let because = if reason.is_empty() { String::new() } else { format!(" ({reason})") };
        if name == self.name {
            // The end in order comes here after its handler, once the others know.
            self.change(|state| match status {
                STATE_SHUTDOWN => {
                    state.over.get_or_insert(NextStep::Ended);
                    state.shut_down = true;
                }
                STATE_ERROR => {
                    let why = match state.started {
                        // it was there, and the controller started without it
                        None => {
                            format!("SIL Kit does not let {name} take part{because}: is it among the names given to its system controller?")
                        }
                        Some(_) => format!("SIL Kit reports an error of {name}{because}"),
                    };
                    state.over.get_or_insert(NextStep::Broken(why));
                }
                _ => {}
            });
            return;
        }
        if status != STATE_ERROR {
            self.joined(name.to_string());
        }
        let mut state = self.state();
        if status == STATE_ERROR {
            state.lost = Some(format!("{name} was lost or reported an error{because}"));
        }
        if let Some(tool) = state.tools.get_mut(name) {
            tool.takes_part = true;
            tool.failed = (status == STATE_ERROR).then_some(because);
        }
    }

    /// A program that the run needs is lost: SIL Kit then grants nobody a step.
    pub fn failed(&self) {
        self.change(|state| {
            let who = state.lost.as_deref().unwrap_or("a tool was lost or reported an error");
            let why = format!("{who}, and all must start again together");
            state.over.get_or_insert(NextStep::Broken(why));
        });
    }

    /// Tells SIL Kit that the step the Simulation ran, if it did, is finished.
    pub fn finish_step(&self, api: &Api, clock: Clock) -> Result<(), String> {
        let ran = std::mem::take(&mut self.state().running);
        if !ran {
            return Ok(());
        }
        // Without the lock: it may call the next step's handler.
        // SAFETY: the participant is alive: the caller holds it.
        match unsafe { api.complete_step(clock) } {
            Err(error) if self.state().over.is_none() => Err(error),
            _ => Ok(()),
        }
    }

    /// Waits for the next step.
    pub fn wait(&self, go_on: &mut dyn FnMut() -> bool) -> NextStep {
        let (since, mut told) = (Instant::now(), false);
        loop {
            let (next, notes) = {
                let mut state = self.state();
                if state.over.is_none() && !state.granted {
                    state = self.changed.wait_timeout(state, WAIT_SLICE).unwrap_or_else(|e| e.into_inner()).0;
                }
                let next = match &state.over {
                    Some(over) => Some(over.clone()),
                    None => state.granted.then_some(NextStep::Started),
                };
                if next == Some(NextStep::Started) {
                    state.granted = false;
                    state.running = true;
                }
                let mut notes = free_tools(&mut state, false);
                if next.is_none() && state.started.is_none() && !told && since.elapsed() >= PATIENCE {
                    told = true;
                    notes.push(self.what_the_start_waits_for(&state));
                }
                (next, notes)
            };
            notes.iter().for_each(|note| self.events.note(note)); // without the lock
            if let Some(next) = next {
                return next;
            }
            if !go_on() {
                return NextStep::GaveUp;
            }
        }
    }

    /// Whether another stopped the run.
    fn stopped(&self) -> bool {
        self.state().over == Some(NextStep::Ended)
    }

    fn what_the_start_waits_for(&self, state: &State) -> String {
        if state.tools.contains_key(CONTROLLER) {
            return "waiting for the programs that SIL Kit's system controller names: all start together".into();
        }
        let tools: String = state.tools.keys().map(|name| format!(" {name}")).collect();
        format!(
            "waiting for SIL Kit's system controller, which starts all together: give it {} and the name of every tool that \
             follows the shared clock, as in: sil-kit-system-controller --connect-uri {} {}{}",
            self.name,
            self.registry,
            self.name,
            if tools.is_empty() { " <tool>" } else { &tools }
        )
    }

    /// Stops the run, for all that take part, if it still runs.
    pub fn leave(&self, api: &Api, clock: Clock) {
        let (notes, started, ended) = {
            let mut state = self.state();
            state.running |= std::mem::take(&mut state.granted); // it will not run it
            let ended = state.over == Some(NextStep::Ended);
            (free_tools(&mut state, true), state.started.is_some(), ended)
        };
        notes.iter().for_each(|note| self.events.note(note));
        if !started {
            return; // nothing runs yet
        }
        let _ = self.finish_step(api, clock);
        // SAFETY: the participant is alive: the caller is about to destroy it.
        if !ended && unsafe { api.stop(clock, c"the Simulation ended") }.is_err() && !self.stopped() {
            return; // it cannot stop any more
        }
        let state = self.state();
        let _ = self.changed.wait_timeout_while(state, SHUT_DOWN, |s| !s.shut_down);
    }
}

/// Notes about the tools that turn out not to follow the clock. `last`: the run
/// ends, so none has more time to say that it does.
fn free_tools(state: &mut State, last: bool) -> Vec<String> {
    let Some(started) = state.started else { return Vec::new() };
    if matches!(state.over, Some(NextStep::Broken(_))) {
        return Vec::new(); // that says it
    }
    let mut notes = Vec::new();
    for (name, tool) in &mut state.tools {
        let had_time = tool.joined.max(started).elapsed() >= PATIENCE || (last && tool.from_start);
        if tool.noted || !had_time {
            continue;
        }
        if let Some(because) = &tool.failed {
            tool.noted = true;
            notes.push(format!("{name} does not take part in the run{because}"));
        } else if !tool.takes_part {
            tool.noted = true;
            notes.push(format!(
                "{name} does not follow SIL Kit's shared clock: its Frames count when they arrive, so runs with it are not \
                 repeatable, and it needs the Simulation to run at real time"
            ));
        }
    }
    notes
}

/// # Safety
/// `context` is a `Context` that lives as long as its participant.
unsafe fn change(context: *mut c_void, change: impl FnOnce(&mut State)) {
    if let Some(run) = &(*context.cast::<Context>()).run {
        run.change(change);
    }
}

unsafe extern "C" fn on_step(context: *mut c_void, _time_sync: Handle, now_ns: u64, duration_ns: u64) {
    let Some(run) = &(*context.cast::<Context>()).run else { return };
    run.change(|state| {
        // The Simulation counts the steps: its time is SIL Kit's as long as they are all of one size.
        if (now_ns, duration_ns) != (state.steps * run.step_ns, run.step_ns) {
            let (now, size) = (now_ns as f64 / 1e9, duration_ns as f64 / 1e6);
            let why = format!(
                "SIL Kit granted a step of {size} ms at {now:.6} s, not the next of {} ms",
                run.step_ns as f64 / 1e6
            );
            state.over.get_or_insert(NextStep::Broken(why));
            return;
        }
        state.steps += 1;
        state.granted = true;
        if state.started.is_none() {
            state.started = Some(Instant::now());
            state.tools.values_mut().for_each(|tool| tool.from_start = true);
        }
    });
}

unsafe extern "C" fn on_stopping(context: *mut c_void, _lifecycle: Handle) {
    change(context, |state| {
        state.over.get_or_insert(NextStep::Ended);
    });
}

unsafe extern "C" fn on_shut_down(context: *mut c_void, _lifecycle: Handle) {
    change(context, |state| {
        state.over.get_or_insert(NextStep::Ended); // `status` says when the others know
    });
}

unsafe extern "C" fn on_aborted(context: *mut c_void, _lifecycle: Handle, _last_state: i16) {
    change(context, |state| {
        state.over = Some(NextStep::Broken("SIL Kit aborted it".into()));
    });
}
