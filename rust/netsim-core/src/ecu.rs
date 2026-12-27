// SPDX-License-Identifier: Apache-2.0
//! Runs an ECU Application: the command that starts its emulator (e.g. the run
//! script openEaC's build generates) and its console.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::sys::wait_ready;

/// From SIGTERM to SIGKILL, when stopping.
pub const STOP_GRACE: Duration = Duration::from_secs(10);
/// How often to look whether the console has been read.
const CONSOLE_RETRY: Duration = Duration::from_micros(200);

/// A listener of console lines.
pub type ConsoleListener = Arc<dyn Fn(&str) + Send + Sync>;

/// Why `wait_console()` gave no line.
#[derive(Debug, Clone)]
pub enum ConsoleError {
    /// No line matched in time. Its message shows the whole console.
    Timeout {
        pattern: String,
        timeout: Duration,
        console: Vec<String>,
    },
    /// The pattern is not a regular expression.
    Pattern(regex::Error),
}

impl fmt::Display for ConsoleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConsoleError::Timeout { pattern, timeout, console } => write!(
                f,
                "no console line matching {} within {} s; console: {console:?}",
                crate::pyfmt::str_repr(pattern),
                crate::pyfmt::seconds(*timeout),
            ),
            ConsoleError::Pattern(error) => write!(f, "bad console pattern: {error}"),
        }
    }
}

impl std::error::Error for ConsoleError {}

/// How to run an ECU: `Ecu::new(command)`, then options, then `start()`.
#[derive(Clone)]
pub struct Builder {
    command: Vec<String>,
    cwd: Option<PathBuf>,
    on_console: Option<ConsoleListener>,
    /// The pipe it stands still at.
    step_input: Option<PathBuf>,
}

impl Builder {
    /// The folder the command runs in.
    pub fn cwd(mut self, p: impl AsRef<Path>) -> Self {
        self.cwd = Some(p.as_ref().to_path_buf());
        self
    }

    /// Sees each console line.
    pub fn on_console(mut self, f: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.on_console = Some(Arc::new(f));
        self
    }

    /// The ECU stands still at this pipe between Steps: stopping
    /// wakes it, since it would not see the SIGTERM there.
    pub fn stands_at(mut self, step_input: impl AsRef<Path>) -> Self {
        self.step_input = Some(step_input.as_ref().to_path_buf());
        self
    }

    /// Runs the command.
    pub fn start(self) -> io::Result<Ecu> {
        let (reader, writer) = io::pipe()?;
        let mut command = Command::new(&self.command[0]);
        command
            .args(&self.command[1..])
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer);
        if let Some(cwd) = &self.cwd {
            command.current_dir(cwd);
        }
        let console_pipe = reader.try_clone()?;
        let child = command.spawn()?;
        drop(command); // closes our copies of the pipe's write end
        let inner = Arc::new(Inner {
            pid: child.id(),
            child: Mutex::new(Some(child)),
            status: Mutex::new(None),
            console: Arc::new(ConsoleState::default()),
            console_pipe,
            stopped: AtomicBool::new(false),
            builder: self,
        });
        // The console's reader holds the console, not the Ecu: dropping the
        // last clone of the Ecu stops it while its command still prints.
        let (console, on_console) = (inner.console.clone(), inner.builder.on_console.clone());
        std::thread::Builder::new()
            .name("ecu-console".into())
            .spawn(move || read_console(&console, on_console.as_ref(), reader))?;
        Ok(Ecu { inner })
    }
}

#[derive(Default)]
struct Console {
    lines: Vec<String>,
    /// Lines no wait_console() or drain_console() has read yet.
    unread: VecDeque<String>,
    /// The reader has read bytes whose lines are not all here, or not told yet.
    busy: bool,
    ended: bool,
}

/// The console, shared by the `Ecu` and the thread that reads it.
#[derive(Default)]
struct ConsoleState {
    lines: Mutex<Console>,
    changed: Condvar,
}

struct Inner {
    pid: u32,
    child: Mutex<Option<Child>>,
    /// Its exit status, once it ended (negative: the signal that ended it).
    status: Mutex<Option<i32>>,
    console: Arc<ConsoleState>,
    /// To see whether the console holds bytes that are not read yet.
    console_pipe: io::PipeReader,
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
    /// `command`: the program and its arguments.
    #[allow(clippy::new_ret_no_self)]
    pub fn new<S: Into<String>>(command: impl IntoIterator<Item = S>) -> Builder {
        Builder {
            command: command.into_iter().map(Into::into).collect(),
            cwd: None,
            on_console: None,
            step_input: None,
        }
    }

    /// The command's process id.
    pub fn pid(&self) -> u32 {
        self.inner.pid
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

    /// Sends the command SIGTERM, without waiting for it to end.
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
    /// A pattern that is not a regular expression fails at once.
    pub fn wait_console(&self, pattern: &str, timeout: Duration) -> Result<String, ConsoleError> {
        let regex = regex::Regex::new(pattern).map_err(ConsoleError::Pattern)?;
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
                return Err(ConsoleError::Timeout {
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

    /// Waits until every line that is in the console's pipe now has been read
    /// and told to the listener; gives up when `go_on` is false. For an ECU
    /// that stands still: it writes no more meanwhile.
    pub(crate) fn wait_console_read(&self, mut go_on: impl FnMut() -> bool) {
        loop {
            {
                let console = lock(&self.inner.console.lines);
                let left = || wait_ready(self.inner.console_pipe.as_raw_fd(), None, Duration::ZERO);
                if console.ended || (!console.busy && !left()) {
                    return;
                }
            }
            if !go_on() {
                return;
            }
            std::thread::sleep(CONSOLE_RETRY);
        }
    }

    /// Marks every console line printed so far as read.
    pub fn drain_console(&self) {
        lock(&self.inner.console.lines).unread.clear();
    }

    /// Stops its command: SIGTERM, then SIGKILL after 10 s.
    pub fn stop(&self) {
        self.inner.stopped.store(true, Ordering::Relaxed);
        stop(&self.inner);
    }
}

/// What `Ecu::stop` does. It takes the child's lock only for a moment each
/// time, so that `poll()` answers meanwhile.
fn stop(inner: &Inner) {
    let ended = || match lock(&inner.child).as_mut().map(|c| c.try_wait()) {
        Some(Ok(None)) => None,
        Some(Ok(Some(status))) => Some(Some(exit_code(status))),
        Some(Err(_)) | None => Some(None),
    };
    let mut end = ended();
    if end.is_none() {
        crate::sys::terminate(inner.pid);
        let deadline = Instant::now() + STOP_GRACE;
        while end.is_none() && Instant::now() < deadline {
            // again each time: the signal may take a while to reach the emulator (a container)
            if let Some(input) = &inner.builder.step_input {
                crate::step::wake(input);
            }
            std::thread::sleep(Duration::from_millis(10));
            end = ended();
        }
        if end.is_none() {
            if let Some(child) = lock(&inner.child).as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
            end = ended();
        }
    }
    if let Some(Some(code)) = end {
        *lock(&inner.status) = Some(code);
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

fn read_console(console: &ConsoleState, on_console: Option<&ConsoleListener>, mut reader: io::PipeReader) {
    let tell = |bytes: &[u8]| {
        let line = String::from_utf8_lossy(bytes).trim_end_matches(['\r', '\n']).to_string();
        {
            let mut lines = lock(&console.lines);
            lines.lines.push(line.clone());
            lines.unread.push_back(line.clone());
        }
        console.changed.notify_all();
        if let Some(f) = on_console {
            f(&line);
        }
    };
    let mut chunk = [0; 8192];
    let mut line = Vec::new();
    loop {
        // busy from before the bytes leave the pipe: wait_console_read() sees
        // them in one place or the other
        while !wait_ready(reader.as_raw_fd(), None, Duration::from_secs(3600)) {}
        lock(&console.lines).busy = true;
        let n = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        for part in chunk[..n].split_inclusive(|b| *b == b'\n') {
            line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                tell(&line);
                line.clear();
            }
        }
        lock(&console.lines).busy = false;
    }
    if !line.is_empty() {
        tell(&line);
    }
    lock(&console.lines).ended = true;
    console.changed.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Also with a listener that is slow, and a line that is not finished.
    #[test]
    fn a_console_is_read_to_its_end() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let listener = told.clone();
        let script = "for i in 1 2 3 4 5; do echo $i; done; printf 6; echo x > $0; sleep 20";
        let done = std::env::temp_dir().join(format!("netsim-console-{}", std::process::id()));
        let ecu = Ecu::new(["sh", "-c", script, done.to_str().unwrap()])
            .on_console(move |line| {
                std::thread::sleep(Duration::from_millis(20));
                lock(&listener).push(line.to_string());
            })
            .start()
            .unwrap();
        while !done.exists() {
            std::thread::sleep(Duration::from_millis(1));
        }
        std::fs::remove_file(&done).unwrap();
        ecu.wait_console_read(|| true);
        assert_eq!(*lock(&told), ["1", "2", "3", "4", "5"]);
        ecu.stop();
    }
}
