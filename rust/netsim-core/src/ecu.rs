// SPDX-License-Identifier: Apache-2.0
//! Runs an ECU Application: the command that starts its emulator (e.g. the run
//! script openEaC's build generates), its Bus Channels and its console.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::channel::{BusChannel, ConnectOptions, Frame, ProtocolError};
use crate::paths::strerror;

/// How long each channel's hello may take once connected.
pub const HELLO_WAIT: Duration = Duration::from_secs(5);
/// From SIGTERM to SIGKILL, when stopping.
pub const STOP_GRACE: Duration = Duration::from_secs(10);

/// A listener of one bus's Frames: (bus, frame).
pub type BusListener = Arc<dyn Fn(&str, &Frame) + Send + Sync>;
/// A listener of console lines.
pub type ConsoleListener = Arc<dyn Fn(&str) + Send + Sync>;

/// Why an ECU did not start.
#[derive(Debug)]
pub enum EcuError {
    /// Its command could not run.
    Spawn(io::Error),
    /// A Bus Channel could not be connected.
    Connect(io::Error),
    /// A channel did not start with a hello, or spoke an unknown version.
    Protocol(ProtocolError),
}

impl fmt::Display for EcuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EcuError::Spawn(e) => write!(f, "cannot start: {}", strerror(e)),
            EcuError::Connect(e) => write!(f, "cannot connect to its Bus Channels: {}", strerror(e)),
            EcuError::Protocol(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for EcuError {}

/// No console line matched in time. Carries the console, as Python's
/// AssertionError printed it.
#[derive(Debug, Clone)]
pub struct ConsoleTimeout {
    pub pattern: String,
    pub timeout: Duration,
    pub console: Vec<String>,
}

impl fmt::Display for ConsoleTimeout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "no console line matching {} within {} s; console: {:?}",
            crate::pyfmt::str_repr(&self.pattern),
            crate::pyfmt::seconds(self.timeout),
            self.console
        )
    }
}

impl std::error::Error for ConsoleTimeout {}

/// How to run an ECU: `Ecu::new(command, channels)`, then options, then
/// `start()` (or `spawn()` then `connect()`).
#[derive(Clone)]
pub struct Builder {
    command: Vec<String>,
    channels: Vec<(String, PathBuf)>,
    connect_timeout: Duration,
    cwd: Option<PathBuf>,
    on_received: Option<BusListener>,
    on_sent: Option<BusListener>,
    on_console: Option<ConsoleListener>,
    queue_received: bool,
    exits_with_ecu: bool,
    /// The pipe an ECU in simulation time stands still at.
    step_input: Option<PathBuf>,
}

impl Builder {
    /// How long to retry connecting each channel (default 5 s).
    pub fn connect_timeout(mut self, d: Duration) -> Self {
        self.connect_timeout = d;
        self
    }

    /// The folder the command runs in.
    pub fn cwd(mut self, p: impl AsRef<Path>) -> Self {
        self.cwd = Some(p.as_ref().to_path_buf());
        self
    }

    /// Sees each channel's received Frames, from the first one, on reader threads.
    pub fn on_received(mut self, f: impl Fn(&str, &Frame) + Send + Sync + 'static) -> Self {
        self.on_received = Some(Arc::new(f));
        self
    }

    /// Sees each Frame sent to the ECU, once written.
    pub fn on_sent(mut self, f: impl Fn(&str, &Frame) + Send + Sync + 'static) -> Self {
        self.on_sent = Some(Arc::new(f));
        self
    }

    /// Sees each console line.
    pub fn on_console(mut self, f: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.on_console = Some(Arc::new(f));
        self
    }

    /// Keep received Frames for `receive()` (default true).
    pub fn queue_received(mut self, b: bool) -> Self {
        self.queue_received = b;
        self
    }

    /// The command runs as long as the ECU does (it is the emulator, not a
    /// launcher that returns at once): connecting gives up as soon as it exits.
    pub fn exits_with_ecu(mut self, b: bool) -> Self {
        self.exits_with_ecu = b;
        self
    }

    /// The ECU runs in simulation time and stands still at this pipe: stopping
    /// wakes it, since it would not see the SIGTERM there.
    pub fn stands_at(mut self, step_input: impl AsRef<Path>) -> Self {
        self.step_input = Some(step_input.as_ref().to_path_buf());
        self
    }

    /// Runs the command (after removing any file at the channels' paths);
    /// its channels are not connected yet.
    pub fn spawn(self) -> Result<Ecu, EcuError> {
        for (_, path) in &self.channels {
            let _ = std::fs::remove_file(path);
        }
        let (reader, writer) = io::pipe().map_err(EcuError::Spawn)?;
        let mut command = Command::new(&self.command[0]);
        command
            .args(&self.command[1..])
            .stdin(Stdio::null())
            .stdout(writer.try_clone().map_err(EcuError::Spawn)?)
            .stderr(writer);
        if let Some(cwd) = &self.cwd {
            command.current_dir(cwd);
        }
        let child = command.spawn().map_err(EcuError::Spawn)?;
        drop(command); // closes our copies of the pipe's write end
        let inner = Arc::new(Inner {
            pid: AtomicU32::new(child.id()),
            child: Mutex::new(Some(child)),
            status: Mutex::new(None),
            channels: Mutex::new(Vec::new()),
            console: Arc::new(ConsoleState::default()),
            stopped: AtomicBool::new(false),
            builder: self,
        });
        // The console's reader holds the console, not the Ecu: dropping the
        // last clone of the Ecu stops it while its command still prints.
        let (console, on_console) = (inner.console.clone(), inner.builder.on_console.clone());
        std::thread::Builder::new()
            .name("ecu-console".into())
            .spawn(move || read_console(&console, on_console.as_ref(), reader))
            .map_err(EcuError::Spawn)?;
        Ok(Ecu { inner })
    }

    /// Runs the command and connects its channels, waiting for each one's
    /// hello. On a failure, stops what it started.
    pub fn start(self) -> Result<Ecu, EcuError> {
        let ecu = self.spawn()?;
        match ecu.connect() {
            Ok(()) => Ok(ecu),
            Err(e) => {
                ecu.stop();
                Err(e)
            }
        }
    }
}

#[derive(Default)]
struct Console {
    lines: Vec<String>,
    /// Lines no wait_console() or drain_console() has read yet.
    unread: VecDeque<String>,
    ended: bool,
}

/// The console, shared by the `Ecu` and the thread that reads it.
#[derive(Default)]
struct ConsoleState {
    lines: Mutex<Console>,
    changed: Condvar,
}

struct Inner {
    pid: AtomicU32,
    child: Mutex<Option<Child>>,
    /// Its exit status, once it ended (negative: the signal that ended it).
    status: Mutex<Option<i32>>,
    channels: Mutex<Vec<(String, BusChannel)>>,
    console: Arc<ConsoleState>,
    /// `stop()` ran: dropping the last clone does not stop it again.
    stopped: AtomicBool,
    builder: Builder,
}

/// A running ECU Application. Cheap to clone; stopped by `stop()`, and when
/// the last clone is dropped.
#[derive(Clone)]
pub struct Ecu {
    inner: Arc<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Ecu {
    /// `command`: the program and its arguments; `channels`: (bus, socket
    /// path) of each controller, in the order the emulator serves them.
    #[allow(clippy::new_ret_no_self)]
    pub fn new<S: Into<String>, B: Into<String>, P: AsRef<Path>>(
        command: impl IntoIterator<Item = S>,
        channels: impl IntoIterator<Item = (B, P)>,
    ) -> Builder {
        Builder {
            command: command.into_iter().map(Into::into).collect(),
            channels: channels.into_iter().map(|(b, p)| (b.into(), p.as_ref().to_path_buf())).collect(),
            connect_timeout: Duration::from_secs(5),
            cwd: None,
            on_received: None,
            on_sent: None,
            on_console: None,
            queue_received: true,
            exits_with_ecu: false,
            step_input: None,
        }
    }

    /// Connects its channels in order, then waits for each one's hello.
    pub fn connect(&self) -> Result<(), EcuError> {
        let b = &self.inner.builder;
        for (bus, path) in &b.channels {
            let mut options = ConnectOptions {
                connect_timeout: b.connect_timeout,
                queue_received: b.queue_received,
                ..ConnectOptions::default()
            };
            if let Some(f) = &b.on_received {
                let (f, bus) = (f.clone(), bus.clone());
                options.on_received = Some(Arc::new(move |frame: &Frame| f(&bus, frame)));
            }
            if let Some(f) = &b.on_sent {
                let (f, bus) = (f.clone(), bus.clone());
                options.on_sent = Some(Arc::new(move |frame: &Frame| f(&bus, frame)));
            }
            if b.exits_with_ecu {
                let ecu = self.clone();
                options.alive = Some(Arc::new(move || ecu.poll().is_none()));
            }
            let channel = BusChannel::connect(path, options).map_err(EcuError::Connect)?;
            lock(&self.inner.channels).push((bus.clone(), channel));
        }
        for (_, channel) in self.channels() {
            channel.expect_hello(HELLO_WAIT).map_err(EcuError::Protocol)?;
        }
        Ok(())
    }

    /// Its channels, in order.
    pub fn channels(&self) -> Vec<(String, BusChannel)> {
        lock(&self.inner.channels).clone()
    }

    /// The channel of a bus.
    pub fn channel(&self, bus: &str) -> Option<BusChannel> {
        lock(&self.inner.channels).iter().find(|(b, _)| b == bus).map(|(_, c)| c.clone())
    }

    /// The command's process id.
    pub fn pid(&self) -> u32 {
        self.inner.pid.load(Ordering::Relaxed)
    }

    /// Its exit status once it has ended (negative: the signal that ended
    /// it), as Python's `Popen.poll()`.
    pub fn poll(&self) -> Option<i32> {
        let mut status = lock(&self.inner.status);
        if status.is_none() {
            if let Some(child) = lock(&self.inner.child).as_mut() {
                if let Ok(Some(s)) = child.try_wait() {
                    *status = Some(exit_code(s));
                }
            }
        }
        *status
    }

    /// Sends the command SIGTERM, without waiting (safe from a signal
    /// handler's thread).
    pub fn terminate(&self) {
        if lock(&self.inner.status).is_none() {
            crate::sys::terminate(self.pid());
        }
    }

    /// Every console line so far.
    pub fn console(&self) -> Vec<String> {
        lock(&self.inner.console.lines).lines.clone()
    }

    /// Waits for the next console line matching the regular expression,
    /// among the lines not read yet: each line is read once, by a
    /// wait_console() (the lines before the match too) or by drain_console().
    pub fn wait_console(&self, pattern: &str, timeout: Duration) -> Result<String, ConsoleTimeout> {
        let regex = regex::Regex::new(pattern).map_err(|_| ConsoleTimeout {
            pattern: pattern.into(),
            timeout,
            console: self.console(),
        })?;
        let deadline = Instant::now() + timeout;
        let mut console = lock(&self.inner.console.lines);
        loop {
            while let Some(line) = console.unread.pop_front() {
                if regex.is_match(&line) {
                    return Ok(line);
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(ConsoleTimeout {
                    pattern: pattern.into(),
                    timeout,
                    console: console.lines.clone(),
                });
            }
            console = self
                .inner
                .console
                .changed
                .wait_timeout(console, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Marks every console line printed so far as read.
    pub fn drain_console(&self) {
        lock(&self.inner.console.lines).unread.clear();
    }

    /// Closes its channels, stops its command (SIGTERM, then SIGKILL after
    /// 10 s) and removes the files at its channels' paths.
    pub fn stop(&self) {
        self.inner.stopped.store(true, Ordering::Relaxed);
        stop(&self.inner);
    }
}

/// What `Ecu::stop` does.
fn stop(inner: &Inner) {
    for (_, channel) in lock(&inner.channels).clone() {
        channel.close();
    }
    let mut code = None;
    let mut child = lock(&inner.child);
    if let Some(c) = child.as_mut() {
        if matches!(c.try_wait(), Ok(None)) {
            crate::sys::terminate(c.id());
            let deadline = Instant::now() + STOP_GRACE;
            loop {
                // again each time: the signal may take a while to reach the emulator (a container)
                if let Some(input) = &inner.builder.step_input {
                    crate::step::wake(input);
                }
                match c.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if Instant::now() >= deadline => {
                        let _ = c.kill();
                        let _ = c.wait();
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        }
        if let Ok(Some(s)) = c.try_wait() {
            code = Some(exit_code(s));
        }
    }
    drop(child); // poll() takes the status, then the child: never both the other way
    if code.is_some() {
        *lock(&inner.status) = code;
    }
    for (_, path) in &inner.builder.channels {
        let _ = std::fs::remove_file(path);
    }
}

/// Dropping the last clone of an `Ecu` stops it, unless `stop()` did.
impl Drop for Inner {
    fn drop(&mut self) {
        if !self.stopped.load(Ordering::Relaxed) {
            stop(self);
        }
    }
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| -status.signal().unwrap_or(0))
}

fn read_console(console: &ConsoleState, on_console: Option<&ConsoleListener>, reader: io::PipeReader) {
    let mut reader = BufReader::new(reader);
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&bytes).trim_end_matches(['\r', '\n']).to_string();
        {
            let mut lines = lock(&console.lines);
            lines.lines.push(line.clone());
            lines.unread.push_back(line.clone());
        }
        console.changed.notify_all();
        if let Some(f) = on_console {
            f(&line);
        }
    }
    lock(&console.lines).ended = true;
    console.changed.notify_all();
}
