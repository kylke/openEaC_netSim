// SPDX-License-Identifier: Apache-2.0
//! What the GUI edits and runs (`docs/design/gui-server.md`, The Workspace): a
//! Simulation setup, the Simulation made from it, and the history of what
//! happened. No HTTP here: the server is an adapter on top.
//!
//! Every event gets a sequence number `seq` and is kept as JSON, ready to
//! send. Numbering, keeping and delivering happen under one lock, so each
//! listener gets events in `seq` order, whichever thread emits them.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use netsim_core::connection::{ConnectionKind, SetupConnection};
use netsim_core::manifest;
use netsim_core::network::{Conversion, Network};
use netsim_core::paths::{abspath, strerror};
use netsim_core::simulation::{Event, Pace, SetupEcu, Simulation, SimulationSetup, SimulationTime};
use serde_json::{json, Value};

/// Trace entries kept for browsers that open or reload.
pub const HISTORY: usize = 100_000;
pub const NOTES: usize = 500;
/// Console lines kept per ECU Application, as the browser keeps them (gui/src/events.ts).
pub const CONSOLE_LINES: usize = 500;
/// Events the Simulation may hold for the Workspace before it loses some.
const SIMULATION_BUFFER: usize = 1 << 18;
/// In simulation time the Simulation waits when they are as many: none is lost.
const STEPPED_BUFFER: usize = 1 << 12;
/// In simulation time, events waiting for a browser before the Simulation waits for it.
pub const BROWSER_ROOM: usize = 2_000;
/// A browser that took nothing for this long is no longer waited for.
const BROWSER_PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// How often browsers are told where the clock is.
const CLOCK_PERIOD: Duration = Duration::from_millis(200);
/// What the speed shown is measured over.
const SPEED_OVER: Duration = Duration::from_secs(1);

/// The Workspace refused an edit; answered as 400.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceError(pub String);

impl std::fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn err<T>(text: impl Into<String>) -> Result<T, WorkspaceError> {
    Err(WorkspaceError(text.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Trace,
    Note,
    Console,
    Reset,
    Other,
}

/// An event as the browser gets it: a JSON object with its `seq` first.
#[derive(Debug)]
pub struct WsEvent {
    pub seq: u64,
    pub kind: Kind,
    /// For a console line, its ECU Application.
    pub application: Option<String>,
    pub json: String,
}

impl WsEvent {
    /// `{"seq": n, ...}` from an event's JSON object `{...}`.
    fn new(seq: u64, kind: Kind, application: Option<String>, object: &str) -> WsEvent {
        let rest = object.strip_prefix('{').unwrap_or(object);
        let json = if rest == "}" {
            format!("{{\"seq\": {seq}}}")
        } else {
            format!("{{\"seq\": {seq}, {rest}")
        };
        WsEvent {
            seq,
            kind,
            application,
            json,
        }
    }
}

/// A browser's queue: the Workspace pushes, the browser's stream takes.
#[derive(Default)]
pub struct Listener {
    queue: Mutex<VecDeque<Arc<WsEvent>>>,
    changed: Condvar,
    /// When its browser last took something.
    progress: Mutex<Option<Instant>>,
    left_behind: AtomicBool,
}

impl Listener {
    /// Its browser took something.
    pub fn progressed(&self) {
        *lock(&self.progress) = Some(Instant::now());
    }

    /// The Workspace gives it no more events: its browser must connect again.
    pub fn left_behind(&self) -> bool {
        self.left_behind.load(Ordering::SeqCst)
    }

    /// Waits for the first event, at most `timeout`; `None` when none came.
    pub fn wait(&self, timeout: Duration) -> Option<()> {
        let queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let (queue, _) = self
            .changed
            .wait_timeout_while(queue, timeout, |q| q.is_empty())
            .unwrap_or_else(|e| e.into_inner());
        (!queue.is_empty()).then_some(())
    }

    pub fn len(&self) -> usize {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Everything waiting.
    pub fn take(&self) -> Vec<Arc<WsEvent>> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect()
    }
}

/// The numbered events, and what is kept of them.
#[derive(Default)]
struct Log {
    seq: u64,
    history: VecDeque<Arc<WsEvent>>,
    notes: VecDeque<Arc<WsEvent>>,
    consoles: HashMap<String, VecDeque<Arc<WsEvent>>>,
    /// application -> the seq of the last console line no longer kept
    console_dropped: HashMap<String, u64>,
    /// The seq of the last reset: a browser that saw less starts its Trace anew.
    reset_seq: u64,
    listeners: Vec<Arc<Listener>>,
}

/// What can change; never locked while holding the log.
struct State {
    setup: SimulationSetup,
    /// The Simulation file it was opened from or saved to.
    file: Option<PathBuf>,
    /// Whether the next Simulation runs in simulation time, and how fast. Not
    /// in the Simulation file (adr/0007).
    simulation_time: bool,
    pace: Pace,
    /// The network the setup makes (not started).
    preview: Option<Arc<Network>>,
    /// Why the setup makes no Simulation.
    problem: Option<String>,
    /// Where the clock of the Simulation in simulation time is, as JSON.
    clock: Option<Value>,
    simulation: Option<Arc<Simulation>>,
    /// From start() until its Simulation has stopped.
    active: bool,
    runner: Option<JoinHandle<()>>,
}

pub struct Workspace {
    state: Mutex<State>,
    log: Mutex<Log>,
    connect_timeout: Duration,
    /// The kinds of outside connections its Simulations may use.
    kinds: Vec<Arc<dyn ConnectionKind>>,
    stop_requested: Arc<AtomicBool>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    /// After a change of the setup or of the kind of time: what it makes now.
    fn changed(&mut self, kinds: &[Arc<dyn ConnectionKind>]) {
        let checked = self.setup.check();
        self.problem = match &checked {
            Err(e) => Some(e.to_string()),
            Ok(c) if self.simulation_time => c.check_simulation_time(kinds).err().map(|e| e.to_string()),
            Ok(_) => None,
        };
        self.preview = checked.ok().map(|c| Arc::new(c.network));
        self.simulation = None;
        self.clock = None;
    }
}

/// How fast simulation time passes, from where the clock was lately.
#[derive(Default)]
struct Speed(VecDeque<(Instant, Duration)>);

impl Speed {
    /// The clock is at `time` now: how many times real time it went lately.
    fn at(&mut self, now: Instant, time: Duration) -> Option<f64> {
        self.0.push_back((now, time));
        while self.0.len() > 2 && now - self.0[1].0 >= SPEED_OVER {
            self.0.pop_front();
        }
        let (since, from) = self.0[0];
        let host = (now - since).as_secs_f64();
        (host > 0.0).then(|| (time - from).as_secs_f64() / host)
    }
}

fn pace_name(pace: Pace) -> &'static str {
    match pace {
        Pace::RealTime => "real_time",
        Pace::Fastest => "fastest",
    }
}

impl Workspace {
    pub fn new(
        setup: SimulationSetup,
        file: Option<&Path>,
        connect_timeout: Duration,
        kinds: Vec<Arc<dyn ConnectionKind>>,
    ) -> Arc<Workspace> {
        let mut state = State {
            setup,
            file: file.map(abspath),
            simulation_time: true,
            pace: Pace::RealTime,
            preview: None,
            problem: None,
            clock: None,
            simulation: None,
            active: false,
            runner: None,
        };
        state.changed(&kinds);
        Arc::new(Workspace {
            state: Mutex::new(state),
            log: Mutex::new(Log::default()),
            connect_timeout,
            kinds,
            stop_requested: Arc::new(AtomicBool::new(false)),
        })
    }

    // Events

    pub fn subscribe(&self) -> Arc<Listener> {
        let listener = Arc::new(Listener::default());
        lock(&self.log).listeners.push(listener.clone());
        listener
    }

    pub fn unsubscribe(&self, listener: &Arc<Listener>) {
        lock(&self.log).listeners.retain(|l| !Arc::ptr_eq(l, listener));
    }

    /// Numbers an event (`object`: its JSON without `seq`), keeps it, and
    /// gives it to every listener. True when one has `BROWSER_ROOM` waiting.
    pub(super) fn emit(&self, kind: Kind, application: Option<String>, object: &str) -> bool {
        let mut log = lock(&self.log);
        log.seq += 1;
        let event = Arc::new(WsEvent::new(log.seq, kind, application, object));
        match kind {
            Kind::Trace => {
                if log.history.len() == HISTORY {
                    log.history.pop_front();
                }
                log.history.push_back(event.clone());
            }
            Kind::Note => {
                if log.notes.len() == NOTES {
                    log.notes.pop_front();
                }
                log.notes.push_back(event.clone());
            }
            Kind::Console => {
                let application = event.application.clone().unwrap_or_default();
                let lines = log.consoles.entry(application.clone()).or_default();
                let dropped = if lines.len() == CONSOLE_LINES {
                    lines.pop_front().map(|e| e.seq)
                } else {
                    None
                };
                lines.push_back(event.clone());
                if let Some(seq) = dropped {
                    log.console_dropped.insert(application, seq);
                }
            }
            Kind::Reset => log.reset_seq = log.seq,
            Kind::Other => {}
        }
        let mut full = false;
        for listener in &log.listeners {
            let mut queue = lock(&listener.queue);
            queue.push_back(event.clone());
            full |= queue.len() >= BROWSER_ROOM;
            listener.changed.notify_one();
        }
        full
    }

    /// Waits until no browser is behind: in simulation time, the Simulation
    /// then goes no faster than they can show it. One that takes nothing any
    /// more is left behind; it catches up when it connects again.
    fn wait_for_browsers(&self) {
        let since = Instant::now();
        while !self.stop_requested.load(Ordering::SeqCst) {
            let behind: Vec<Arc<Listener>> = lock(&self.log)
                .listeners
                .iter()
                .filter(|l| l.len() >= BROWSER_ROOM)
                .cloned()
                .collect();
            if behind.is_empty() {
                return;
            }
            for listener in behind {
                let took = lock(&listener.progress).unwrap_or(since).max(since);
                if took.elapsed() >= BROWSER_PATIENCE {
                    listener.left_behind.store(true, Ordering::SeqCst);
                    self.unsubscribe(&listener);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn emit_reset(&self) {
        self.emit(Kind::Reset, None, "{\"type\": \"reset\"}");
    }

    fn emit_state(&self) -> bool {
        // Numbered under the lock: of two threads, the later state is the later event.
        let state = lock(&self.state);
        let json = self.state_json(&state);
        self.emit(Kind::Other, None, &format!("{{\"type\": \"state\", \"state\": {json}}}"))
    }

    /// A Simulation's event, numbered; a `state` follows each change of state.
    /// True when a browser is behind.
    pub(super) fn forward(&self, event: &Event) -> bool {
        match event {
            Event::Trace(_) => self.emit(Kind::Trace, None, &event.to_json()),
            Event::Note { .. } => self.emit(Kind::Note, None, &event.to_json()),
            Event::Console { application, .. } => self.emit(Kind::Console, Some(application.clone()), &event.to_json()),
            Event::Lagged(count) => {
                let text = format!("the GUI could not keep up: {count} events of the Simulation were lost");
                self.emit(Kind::Note, None, &Event::Note { application: None, text }.to_json())
            }
            Event::Simulation(_) | Event::Ecu(_) => {
                self.emit(Kind::Other, None, &event.to_json());
                self.emit_state()
            }
        }
    }

    pub fn seq(&self) -> u64 {
        lock(&self.log).seq
    }

    pub fn reset_seq(&self) -> u64 {
        lock(&self.log).reset_seq
    }

    /// The trace, note and console events after `seq`, in order: what a
    /// browser that opens (seq 0) or reconnects missed. A console whose lines
    /// after `seq` are no longer all kept starts with a "…" line, in the place
    /// of its oldest kept line (so that a browser's bound keeps the gap too).
    pub fn history_since(&self, seq: u64) -> Vec<Arc<WsEvent>> {
        let log = lock(&self.log);
        // (seq, a gap first) for the sort
        let mut events: Vec<(u64, bool, Arc<WsEvent>)> = log
            .history
            .iter()
            .chain(log.notes.iter())
            .filter(|e| e.seq > seq)
            .map(|e| (e.seq, true, e.clone()))
            .collect();
        for (application, lines) in &log.consoles {
            let mut kept: Vec<Arc<WsEvent>> = lines.iter().filter(|e| e.seq > seq).cloned().collect();
            if !kept.is_empty() && log.console_dropped.get(application).copied().unwrap_or(0) > seq {
                let first = kept.remove(0);
                let mut gap = String::from("{\"type\": \"console\", \"application\": ");
                gap.push_str(&serde_json::to_string(application).unwrap());
                gap.push_str(", \"line\": \"\\u2026\", \"gap\": true}");
                events.push((
                    first.seq,
                    false,
                    Arc::new(WsEvent::new(first.seq, Kind::Console, Some(application.clone()), &gap)),
                ));
            }
            events.extend(kept.into_iter().map(|e| (e.seq, true, e)));
        }
        events.sort_by_key(|(seq, not_gap, _)| (*seq, *not_gap));
        events.into_iter().map(|(_, _, e)| e).collect()
    }

    // What the GUI shows

    /// True from start() until its Simulation has stopped.
    pub fn running(&self) -> bool {
        lock(&self.state).active
    }

    /// The state the browser shows, as JSON.
    pub fn state(&self) -> String {
        self.state_json(&lock(&self.state))
    }

    fn state_json(&self, state: &State) -> String {
        let ecus: Vec<Value> = state
            .setup
            .ecus
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let mut item = json!({"index": i, "manifest": e.manifest.to_string_lossy(), "attach": e.attach});
                match manifest::load(&e.manifest) {
                    Ok(m) => {
                        item["application"] = m.application.into();
                        item["ecu"] = m.ecu.into();
                        item["buses"] = m.channels.iter().map(|c| c.bus.clone()).collect::<Vec<_>>().into();
                        // the one that would start it: without, it is attached to
                        let command = match m.step {
                            Some(step) if state.simulation_time => step.command,
                            _ => m.command,
                        };
                        item["command"] = command.map_or(Value::Null, Into::into);
                        item["problem"] = Value::Null;
                    }
                    Err(error) => item["problem"] = error.to_string().into(),
                }
                item
            })
            .collect();
        let network = match (&state.simulation, &state.preview) {
            (Some(s), _) => Some(network_json(s.network())),
            (None, Some(n)) => Some(network_json(n)),
            (None, None) => None,
        };
        let setup = &state.setup;
        let path = |p: &Option<PathBuf>| p.as_ref().map(|p| p.to_string_lossy().into_owned());
        let value = json!({
            "file": path(&state.file),
            "setup": {
                "network": {"file": path(&setup.network_file), "value": setup.network_value},
                "rest_of_bus": setup.rest_of_bus,
                "ecus": ecus,
                "connections": setup.connections.iter().map(connection_json).collect::<Vec<_>>(),
            },
            "simulation_time": state.simulation_time,
            "pace": pace_name(state.pace),
            "clock": state.clock,
            "problem": state.problem,
            "network": network,
            // the Simulation's info, as the core writes it
            "simulation": state.simulation.as_ref().map(|s| serde_json::from_str::<Value>(&s.info().to_json()).expect("JSON")),
            "running": state.active,
            "seq": self.seq(),
        });
        value.to_string()
    }

    // Editing (only while stopped)

    fn edit(&self, change: impl FnOnce(&SimulationSetup) -> Result<SimulationSetup, WorkspaceError>) -> Result<(), WorkspaceError> {
        {
            let mut state = lock(&self.state);
            if state.active {
                return err("stop the Simulation first");
            }
            let setup = change(&state.setup)?;
            state.setup = setup;
            state.changed(&self.kinds);
        }
        self.emit_state();
        Ok(())
    }

    fn index(setup: &SimulationSetup, index: usize) -> Result<usize, WorkspaceError> {
        if index >= setup.ecus.len() {
            return err(format!("no ECU under test {index}"));
        }
        Ok(index)
    }

    pub fn add_ecu(&self, manifest: &str, attach: bool) -> Result<(), WorkspaceError> {
        if self.running() {
            return err("stop the Simulation first");
        }
        let path = abspath(Path::new(manifest));
        manifest::load(&path).map_err(|e| WorkspaceError(e.to_string()))?; // refused at once when it does not load
        self.edit(|setup| {
            if setup.ecus.iter().any(|e| e.manifest == path) {
                return err(format!("{} is already under test", path.display()));
            }
            let mut setup = setup.clone();
            setup.ecus.push(SetupEcu::new(&path, attach));
            Ok(setup)
        })
    }

    pub fn remove_ecu(&self, index: usize) -> Result<(), WorkspaceError> {
        self.edit(|setup| {
            let i = Self::index(setup, index)?;
            let mut setup = setup.clone();
            setup.ecus.remove(i);
            Ok(setup)
        })
    }

    pub fn set_attach(&self, index: usize, attach: bool) -> Result<(), WorkspaceError> {
        self.edit(|setup| {
            let i = Self::index(setup, index)?;
            let mut setup = setup.clone();
            setup.ecus[i].attach = attach;
            Ok(setup)
        })
    }

    pub fn set_network(&self, file: Option<&str>, value: Option<&str>) -> Result<(), WorkspaceError> {
        self.edit(|setup| {
            Ok(match file {
                Some(file) => setup.clone().with_network(file, value),
                None => SimulationSetup {
                    network_file: None,
                    network_value: None,
                    ..setup.clone()
                },
            })
        })
    }

    pub fn set_rest_of_bus(&self, enabled: bool) -> Result<(), WorkspaceError> {
        self.edit(|setup| {
            Ok(SimulationSetup {
                rest_of_bus: enabled,
                ..setup.clone()
            })
        })
    }

    /// Whether the next Simulation runs in simulation time.
    pub fn set_simulation_time(&self, enabled: bool) -> Result<(), WorkspaceError> {
        {
            let mut state = lock(&self.state);
            if state.active {
                return err("stop the Simulation first");
            }
            state.simulation_time = enabled;
            state.changed(&self.kinds);
        }
        self.emit_state();
        Ok(())
    }

    /// How fast simulation time passes, at any moment: "real_time" or "fastest".
    pub fn set_pace(&self, pace: &str) -> Result<(), WorkspaceError> {
        let pace = [Pace::RealTime, Pace::Fastest]
            .into_iter()
            .find(|p| pace_name(*p) == pace)
            .ok_or_else(|| WorkspaceError("pace must be real_time or fastest".into()))?;
        {
            let mut state = lock(&self.state);
            state.pace = pace;
            if let Some(simulation) = &state.simulation {
                simulation.set_pace(pace);
            }
        }
        self.emit_state();
        Ok(())
    }

    pub fn open(&self, path: &str) -> Result<(), WorkspaceError> {
        let setup = SimulationSetup::load(Path::new(path)).map_err(|e| WorkspaceError(e.to_string()))?;
        self.edit(|_| Ok(setup))?;
        lock(&self.state).file = Some(abspath(Path::new(path)));
        self.emit_state();
        Ok(())
    }

    /// Saves to `path`, or to the file it was opened from or saved to.
    pub fn save(&self, path: Option<&str>) -> Result<PathBuf, WorkspaceError> {
        let (setup, file) = {
            let state = lock(&self.state);
            (state.setup.clone(), state.file.clone())
        };
        let Some(path) = path.map(|p| abspath(Path::new(p))).or(file) else {
            return err("give the Simulation file to save to");
        };
        setup
            .save(&path)
            .map_err(|e| WorkspaceError(format!("{}: {}", path.display(), strerror(&e))))?;
        lock(&self.state).file = Some(path.clone());
        self.emit_state();
        Ok(path)
    }

    // Running

    /// Starts a Simulation of the setup on a thread of its own and returns at
    /// once. That thread stops it on stop(), or once no ECU under test runs
    /// any more (as the command line does).
    pub fn start(self: &Arc<Self>) -> Result<(), WorkspaceError> {
        let mut state = lock(&self.state);
        if state.active {
            return err("the Simulation is already running");
        }
        if let Some(problem) = &state.problem {
            return err(problem.clone());
        }
        let stepped = state.simulation_time;
        let time = SimulationTime {
            pace: state.pace,
            ..SimulationTime::default()
        };
        let made = match stepped {
            true => state.setup.create_with(self.connect_timeout, time, &self.kinds),
            false => state.setup.create_in_host_time(self.connect_timeout, &self.kinds),
        };
        let simulation = Arc::new(made.map_err(|e| WorkspaceError(e.to_string()))?);
        // The previous run's thread is past its Simulation (active is false),
        // maybe still saying so: not joined here, where it would wait for this lock.
        drop(state.runner.take());
        state.active = true;
        self.stop_requested.store(false, Ordering::SeqCst);
        state.simulation = Some(simulation.clone());
        state.clock = None;
        {
            let mut log = lock(&self.log);
            log.history.clear();
            log.notes.clear();
            log.consoles.clear();
            log.console_dropped.clear();
        }
        let subscription = simulation.subscribe(if stepped { STEPPED_BUFFER } else { SIMULATION_BUFFER });
        self.emit_reset(); // browsers drop the Trace they hold
        let forwarder = {
            let ws = self.clone();
            std::thread::Builder::new()
                .name("gui-events".into())
                .spawn(move || {
                    for event in subscription.events {
                        if ws.forward(&event) && stepped {
                            ws.wait_for_browsers();
                        }
                    }
                })
                .expect("a thread")
        };
        let ws = self.clone();
        let id = subscription.id;
        state.runner = Some(
            std::thread::Builder::new()
                .name("gui-run".into())
                .spawn(move || {
                    if !ws.stop_requested.load(Ordering::SeqCst) {
                        let _ = simulation.start();
                    }
                    let (mut speed, mut told) = (Speed::default(), None::<Instant>);
                    while !ws.stop_requested.load(Ordering::SeqCst) && !simulation.wait(Duration::from_millis(50)) {
                        if told.is_none_or(|t| t.elapsed() >= CLOCK_PERIOD) {
                            told = Some(Instant::now());
                            ws.tell_clock(&simulation, Some(&mut speed));
                        }
                    }
                    simulation.stop();
                    // Its last events reach the browsers before the state that says it stopped.
                    simulation.unsubscribe(id);
                    let _ = forwarder.join();
                    ws.tell_clock(&simulation, None);
                    lock(&ws.state).active = false;
                    ws.emit_state();
                })
                .expect("a thread"),
        );
        Ok(())
    }

    /// Tells the browsers where the clock of a Simulation in simulation time is,
    /// when that changed; its speed only while it runs.
    fn tell_clock(&self, simulation: &Simulation, speed: Option<&mut Speed>) {
        let Some(time) = simulation.simulation_time() else { return };
        let speed = speed.and_then(|s| s.at(Instant::now(), time));
        let clock = json!({
            "time_us": time.as_micros() as u64,
            "speed": speed.map(|s| (s * 100.0).round() / 100.0),
            "waits_for": simulation.waits_for(),
        });
        let mut state = lock(&self.state); // until it is numbered, as in emit_state
        if state.clock.as_ref() == Some(&clock) {
            return;
        }
        state.clock = Some(clock.clone());
        self.emit(Kind::Other, None, &json!({"type": "clock", "clock": clock}).to_string());
    }

    /// Stops the Simulation, also one still starting; returns at once.
    pub fn stop(&self) {
        let state = lock(&self.state);
        if !state.active {
            return;
        }
        self.stop_requested.store(true, Ordering::SeqCst);
        if let Some(simulation) = &state.simulation {
            simulation.abort(); // a start() in progress gives up
        }
    }

    /// Stops the Simulation and waits for it.
    pub fn close(&self) {
        self.stop();
        let runner = lock(&self.state).runner.take();
        if let Some(runner) = runner {
            let _ = runner.join();
        }
    }
}

/// An outside connection, as the browser shows it (it cannot edit one).
fn connection_json(c: &SetupConnection) -> Value {
    json!({
        "kind": c.kind,
        "buses": c.buses.iter().map(|b| json!({"bus": b.bus, "name": b.outside_name()})).collect::<Vec<_>>(),
        "ecus": c.ecus,
    })
}

/// A network, as the browser shows it.
fn network_json(network: &Network) -> Value {
    let mut units = serde_json::Map::new();
    for frame in network.frames() {
        for s in &frame.pdu.signals {
            if let Some(Conversion::Linear { unit, .. }) = &s.conversion {
                if !unit.is_empty() {
                    units.insert(s.name.clone(), unit.clone().into());
                }
            }
        }
    }
    let mut frames: Vec<_> = network.frames().iter().collect();
    frames.sort_by(|a, b| (&a.bus, a.id).cmp(&(&b.bus, b.id)));
    json!({
        "units": units,
        "name": network.name,
        "contributors": network.contributors,
        "buses": network.buses().iter().map(|b| &b.name).collect::<Vec<_>>(),
        "ecus": network.ecus().iter().map(|e| &e.name).collect::<Vec<_>>(),
        "frames": frames.iter().map(|f| json!({"bus": f.bus, "id": f.id, "name": f.name, "sender": f.sender, "length": f.length})).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod speed_tests {
    use super::*;

    #[test]
    fn the_speed_is_that_of_the_last_second() {
        let (start, ms) = (Instant::now(), Duration::from_millis);
        let mut speed = Speed::default();
        assert_eq!(speed.at(start, ms(0)), None);
        for i in 1..=10 {
            assert_eq!(speed.at(start + ms(200 * i), ms(400 * i)), Some(2.0)); // twice real time
        }
        for i in 11..=15 {
            speed.at(start + ms(200 * i), ms(4000)); // at a breakpoint
        }
        assert_eq!(speed.at(start + ms(3200), ms(4000)), Some(0.0));
    }
}

/// docs/design/gui-server.md, What it holds: the history keeps the last
/// 100,000 `trace` events and the last 500 `note` events.
#[cfg(test)]
mod history_tests {
    use super::*;

    fn workspace() -> Arc<Workspace> {
        Workspace::new(SimulationSetup::new(Vec::new()), None, Duration::from_secs(1), Vec::new())
    }

    fn kept(ws: &Workspace, kind: Kind) -> Vec<u64> {
        ws.history_since(0).iter().filter(|e| e.kind == kind).map(|e| e.seq).collect()
    }

    /// The bounds are the documented ones (gui-server.md, Constants): the
    /// tests around use the constants, so they would pass with any value.
    #[test]
    fn the_bounds_are_those_the_docs_give() {
        assert_eq!((HISTORY, NOTES, CONSOLE_LINES), (100_000, 500, 500));
    }

    #[test]
    fn the_last_500_notes_are_kept() {
        let ws = workspace();
        for _ in 0..NOTES + 2 {
            ws.emit(Kind::Note, None, "{\"type\": \"note\", \"application\": null, \"text\": \"n\"}");
        }
        let notes = kept(&ws, Kind::Note);
        assert_eq!(notes.len(), NOTES);
        assert_eq!((notes[0], notes[NOTES - 1]), (3, NOTES as u64 + 2), "the oldest go first");
    }

    /// A browser that reconnects after event `seq` gets the events after it,
    /// not that one again (docs/design/gui-server.md, The event stream).
    #[test]
    fn the_history_since_an_event_leaves_it_out() {
        let ws = workspace();
        for _ in 0..3 {
            ws.emit(Kind::Note, None, "{\"type\": \"note\", \"application\": null, \"text\": \"n\"}");
        }
        let seqs = |after: u64| ws.history_since(after).iter().map(|e| e.seq).collect::<Vec<_>>();
        assert_eq!(seqs(0), [1, 2, 3]);
        assert_eq!(seqs(2), [3]);
        assert!(seqs(3).is_empty());
    }

    #[test]
    fn the_last_100000_trace_events_are_kept() {
        let ws = workspace();
        for _ in 0..HISTORY + 1 {
            ws.emit(Kind::Trace, None, "{\"type\": \"trace\"}");
        }
        let trace = kept(&ws, Kind::Trace);
        assert_eq!(trace.len(), HISTORY);
        assert_eq!(trace[0], 2);
    }

    /// Starting a Simulation clears the history (gui-server.md, start): a
    /// browser that opens afterwards gets nothing from before the start.
    #[test]
    fn starting_a_simulation_clears_the_history() {
        let openeac = std::env::var_os("OPENEAC_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../openEaC"));
        let door = openeac.join("testbed/networks/door-supplier/door.star");
        if !door.exists() {
            return; // without openEaC, no network to start with
        }
        let dir = std::env::temp_dir().join(format!("netsim-ws-start-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = dir.join("door.ecu.json");
        let channel = r#"{"bus": "Body", "kind": "can", "socket": "none.sock"}"#;
        let text = format!(r#"{{"format": "netsim-ecu/1", "application": "door", "ecu": "Door", "channels": [{channel}]}}"#);
        std::fs::write(&manifest, text).unwrap();
        let setup = SimulationSetup::new(vec![netsim_core::simulation::SetupEcu::new(&manifest, true)]).with_network(door, None);
        let ws = Workspace::new(setup, None, Duration::from_millis(100), Vec::new());
        ws.set_simulation_time(false).unwrap();
        ws.emit(Kind::Trace, None, "{\"type\": \"trace\"}");
        ws.emit(Kind::Note, None, "{\"type\": \"note\", \"application\": null, \"text\": \"n\"}");
        ws.emit(
            Kind::Console,
            Some("door".into()),
            "{\"type\": \"console\", \"application\": \"door\", \"line\": \"x\"}",
        );
        let before = ws.seq();
        assert_eq!(ws.history_since(0).len(), 3);
        ws.start().unwrap();
        let left: Vec<u64> = ws.history_since(0).iter().map(|e| e.seq).filter(|&seq| seq <= before).collect();
        ws.close();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(left.is_empty(), "events from before the start: {left:?}");
    }
}
