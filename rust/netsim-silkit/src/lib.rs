// SPDX-License-Identifier: Apache-2.0
//! The outside connection of kind `silkit` (adr/0006, `docs/design/sil-kit.md`):
//! netsim joins CAN buses of SIL Kit, a library with which programs share
//! simulated buses. In simulation time it takes part in SIL Kit's virtual time
//! (clock.rs), which the Simulation follows. The library is the user's, loaded when a Simulation starts.

mod api;
mod clock;

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use api::{c_string, Api, CanFrame, CanFrameEvent, Clock, ParticipantConnection, ParticipantStatus, WatchHandlers};
use api::{FLAG_EXTENDED, FLAG_FD, FLAG_REMOTE, FLAG_XL, STATE_ERROR};
use clock::Run;
use netsim_core::connection::{ConnectionEvents, ConnectionKind, NextStep, OutsideConnection, OutsideFrame, SetupConnection};

/// The `kind` of a Simulation file.
pub const KIND: &str = "silkit";
/// Where SIL Kit's registry listens unless told otherwise.
pub const DEFAULT_REGISTRY: &str = "silkit://localhost:8500";
/// The name netsim joins under, unique on its registry.
pub const DEFAULT_NAME: &str = "netsim";
/// How long after leaving a registry it may still refuse netsim's name, not
/// having noticed yet: joining is retried until then.
const LEAVING: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_millis(20);

/// The kind of outside connection that joins SIL Kit's buses.
pub struct SilKit {
    library: Option<PathBuf>,
    /// When a connection of this kind last left its registry.
    left: Arc<Mutex<Option<Instant>>>,
}

impl SilKit {
    /// `library`: the path of `libSilKit.so`; `None`: the system's.
    pub fn new(library: Option<&Path>) -> SilKit {
        SilKit {
            library: library.map(Path::to_path_buf),
            left: Arc::default(),
        }
    }
}

/// The settings `registry` and `name`.
fn settings(setup: &SetupConnection) -> Result<(CString, CString), String> {
    if let Some(key) = setup.settings.keys().find(|k| !["registry", "name"].contains(&k.as_str())) {
        return Err(format!("unknown key `{key}` (a {KIND} connection has registry and name)"));
    }
    let text = |key: &str, default: &str| match setup.settings.get(key) {
        None => c_text(key, default),
        Some(value) => match value.as_str() {
            Some(s) if !s.is_empty() => c_text(key, s),
            _ => Err(format!("{key} must be a non-empty string")),
        },
    };
    Ok((text("registry", DEFAULT_REGISTRY)?, text("name", DEFAULT_NAME)?))
}

fn c_text(what: &str, text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| format!("{what} holds a NUL character"))
}

impl ConnectionKind for SilKit {
    fn name(&self) -> &str {
        KIND
    }

    fn check(&self, setup: &SetupConnection) -> Result<(), String> {
        settings(setup)?;
        for b in &setup.buses {
            c_text("a bus's name", b.outside_name())?;
        }
        Ok(())
    }

    fn open(&self, setup: &SetupConnection, events: ConnectionEvents) -> Result<Box<dyn OutsideConnection>, String> {
        self.join(setup, events, None)
    }

    fn has_clock(&self) -> bool {
        true
    }

    fn open_with_clock(
        &self,
        setup: &SetupConnection,
        events: ConnectionEvents,
        step: Duration,
    ) -> Result<Box<dyn OutsideConnection>, String> {
        self.join(setup, events, Some(step))
    }
}

impl SilKit {
    /// `step`: takes part in SIL Kit's virtual time.
    fn join(
        &self,
        setup: &SetupConnection,
        events: ConnectionEvents,
        step: Option<Duration>,
    ) -> Result<Box<dyn OutsideConnection>, String> {
        let (registry, name) = settings(setup)?;
        let api = Api::load(self.library.as_deref())?;
        let participant = loop {
            let left = *self.left.lock().unwrap_or_else(|e| e.into_inner());
            match api.participant(&name, &registry) {
                Err(_) if left.is_some_and(|at| at.elapsed() < LEAVING) => std::thread::sleep(RETRY),
                result => break result?,
            }
        };
        events.note(&format!(
            "SIL Kit {}: joined {} as {}",
            api.version,
            registry.to_string_lossy(),
            name.to_string_lossy()
        ));
        let mut joined = Joined {
            api,
            participant,
            controllers: HashMap::new(),
            contexts: Vec::new(),
            left: self.left.clone(),
            run: step.map(|step| Arc::new(Run::new(events.clone(), &registry, &name, step))),
            clock: None,
        };
        if let Some(step) = step {
            let context = joined.context("", &events);
            // SAFETY: the participant is alive; its contexts outlive it (Joined).
            let clock = unsafe {
                joined
                    .api
                    .clock(joined.participant, step.as_nanos() as u64, context, &clock::HANDLERS)
            }?;
            joined.clock = Some(clock);
        }
        // Dropping `joined` on an error leaves the buses already joined.
        for (i, shared) in setup.buses.iter().enumerate() {
            let context = joined.context(&shared.bus, &events);
            let controller = c_text("a bus's name", &format!("CAN{i}"))?;
            let network = c_text("a bus's name", shared.outside_name())?;
            // SAFETY: the participant is alive; its contexts outlive it (Joined).
            let handle = unsafe { joined.api.join(joined.participant, &controller, &network, context, on_frame) }?;
            joined.controllers.insert(shared.bus.clone(), handle);
        }
        // Last: its handlers note each tool as it joins.
        let context = joined.context("", &events);
        // SAFETY: as above.
        unsafe { joined.api.watch(joined.participant, context, &WATCH) }?;
        if let Some(clock) = joined.clock {
            // SAFETY: as above.
            unsafe { joined.api.start(clock) }?;
        }
        Ok(Box::new(Connection(RwLock::new(Some(joined)))))
    }
}

const WATCH: WatchHandlers = WatchHandlers {
    joined: on_joined,
    left: on_left,
    status: on_status,
    system: on_system,
};

/// What a handler gets back from SIL Kit.
struct Context {
    /// The network's name of the bus; empty for the joining and leaving of tools.
    bus: Arc<str>,
    events: ConnectionEvents,
    /// In simulation time.
    run: Option<Arc<Run>>,
}

/// netsim on SIL Kit's buses, until dropped.
struct Joined {
    api: Api,
    participant: *mut c_void,
    /// Bus -> its CAN controller.
    controllers: HashMap<String, *mut c_void>,
    /// What the handlers point to: freed only after the participant is destroyed.
    contexts: Vec<*mut Context>,
    /// Told when it has left the registry.
    left: Arc<Mutex<Option<Instant>>>,
    /// In simulation time: how the common run goes, and netsim's part in it.
    run: Option<Arc<Run>>,
    clock: Option<Clock>,
}

// SAFETY: SIL Kit's handles may be used from any thread; the contexts are only
// read, by its handlers, until `drop`.
unsafe impl Send for Joined {}
unsafe impl Sync for Joined {}

impl Joined {
    fn context(&mut self, bus: &str, events: &ConnectionEvents) -> *mut c_void {
        let context = Box::into_raw(Box::new(Context {
            bus: bus.into(),
            events: events.clone(),
            run: self.run.clone(),
        }));
        self.contexts.push(context);
        context.cast()
    }
}

impl Drop for Joined {
    fn drop(&mut self) {
        if let (Some(run), Some(clock)) = (&self.run, self.clock) {
            run.leave(&self.api, clock);
        }
        // SAFETY: destroyed once. It waits for SIL Kit's thread, so no handler
        // runs after it, and the contexts are no longer read. If it fails, one
        // might: they are then leaked.
        unsafe {
            if self.api.destroy(self.participant).is_ok() {
                for context in self.contexts.drain(..) {
                    drop(Box::from_raw(context));
                }
            }
        }
        *self.left.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }
}

/// `None` once closed. Sending holds the lock for reading, so that closing
/// waits for it.
struct Connection(RwLock<Option<Joined>>);

impl OutsideConnection for Connection {
    fn send(&self, bus: &str, can_id: u32, data: &[u8], extended: bool) -> Result<(), String> {
        let joined = self.0.read().unwrap_or_else(|e| e.into_inner());
        let Some(joined) = &*joined else { return Ok(()) };
        let Some(&controller) = joined.controllers.get(bus) else {
            return Err(format!("bus {bus} is not shared"));
        };
        // SAFETY: the participant is alive while `joined` is.
        unsafe { joined.api.send(controller, &CanFrame::classic(can_id, extended, data)) }
    }

    fn next_step(&self, go_on: &mut dyn FnMut() -> bool) -> NextStep {
        let run = {
            let joined = self.0.read().unwrap_or_else(|e| e.into_inner());
            let Some(joined) = &*joined else { return NextStep::GaveUp };
            let (Some(run), Some(clock)) = (&joined.run, joined.clock) else {
                return NextStep::Broken("it was opened without its clock".into());
            };
            if let Err(error) = run.finish_step(&joined.api, clock) {
                return NextStep::Broken(error);
            }
            run.clone()
        };
        run.wait(go_on)
    }

    fn close(&self) {
        let joined = self.0.write().unwrap_or_else(|e| e.into_inner()).take();
        drop(joined); // without the lock: a handler may be running
    }
}

unsafe extern "C" fn on_frame(context: *mut c_void, _controller: *mut c_void, event: *const CanFrameEvent) {
    let context = &*context.cast::<Context>();
    let frame = &*(*event).frame;
    let data = if frame.data.data.is_null() {
        &[]
    } else {
        std::slice::from_raw_parts(frame.data.data, frame.data.size)
    };
    context.events.received(
        &context.bus,
        &OutsideFrame {
            can_id: frame.id,
            extended: frame.flags & FLAG_EXTENDED != 0,
            remote: frame.flags & FLAG_REMOTE != 0,
            fd: frame.flags & (FLAG_FD | FLAG_XL) != 0,
            data,
            // what came before the run has a time before 0
            time_ns: u64::try_from((*event).timestamp as i64).unwrap_or(0),
        },
    );
}

unsafe extern "C" fn on_joined(context: *mut c_void, _monitor: *mut c_void, who: *const ParticipantConnection) {
    let context = &*context.cast::<Context>();
    let name = c_string((*who).name);
    context.events.note(&format!("{name} joined SIL Kit"));
    if let Some(run) = &context.run {
        run.joined(name);
    }
}

unsafe extern "C" fn on_left(context: *mut c_void, _monitor: *mut c_void, who: *const ParticipantConnection) {
    let context = &*context.cast::<Context>();
    let name = c_string((*who).name);
    context.events.note(&format!("{name} left SIL Kit"));
    if let Some(run) = &context.run {
        run.left(&name);
    }
}

unsafe extern "C" fn on_status(context: *mut c_void, _monitor: *mut c_void, name: *const c_char, status: *const ParticipantStatus) {
    if let Some(run) = &(*context.cast::<Context>()).run {
        run.status(&c_string(name), (*status).state, &c_string((*status).reason));
    }
}

unsafe extern "C" fn on_system(context: *mut c_void, _monitor: *mut c_void, state: i16) {
    if let (Some(run), STATE_ERROR) = (&(*context.cast::<Context>()).run, state) {
        run.failed();
    }
}
