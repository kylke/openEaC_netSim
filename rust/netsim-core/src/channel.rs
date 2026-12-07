// SPDX-License-Identifier: Apache-2.0
//! The Bus Channel protocol, versions 1 and 2 (`spec/bus-channel.md`, openEaC's):
//! records framed with COBS, each followed by `0x00`. This module holds the
//! records and their framing, and the client that connects to a Bus Channel
//! (`docs/design/bus-channel-client.md`).

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

/// The newest protocol version netsim speaks.
pub const PROTOCOL_VERSION: u8 = 2;
/// The protocol versions netsim knows.
pub const KNOWN_VERSIONS: [u8; 2] = [1, 2];
/// The most data bytes of a classic CAN frame.
pub const MAX_LENGTH: usize = 8;
/// The longest record of versions 1 and 2: a frame record with 8 data bytes.
pub const MAX_RECORD: usize = FRAME_HEADER + MAX_LENGTH;
/// The longest run of bytes between two zeros that can hold a record: the
/// longest record plus its COBS code. A longer run is dropped without decoding.
pub const MAX_WIRE_RUN: usize = MAX_RECORD + 1;

const RECORD_HELLO: u8 = 0x00;
const RECORD_FRAME: u8 = 0x01;
const RECORD_HELLO_REQUEST: u8 = 0x02;
const FLAG_EXTENDED: u8 = 0x01;
const FLAG_REMOTE: u8 = 0x02;
/// type (u8), can_id (u32), flags (u8), length (u8), time_us (u32), little-endian.
const FRAME_HEADER: usize = 11;

/// A run of bytes that is not valid COBS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MalformedCobs;

impl fmt::Display for MalformedCobs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("malformed COBS record")
    }
}

impl std::error::Error for MalformedCobs {}

/// Appends the COBS encoding of `data` to `out`, followed by its `0x00`.
pub fn cobs_encode(data: &[u8], out: &mut Vec<u8>) {
    let mut code_pos = out.len();
    out.push(0);
    let mut code: u8 = 1;
    for &byte in data {
        if byte == 0 {
            out[code_pos] = code;
            code_pos = out.len();
            out.push(0);
            code = 1;
        } else {
            out.push(byte);
            code += 1;
            if code == 0xFF {
                out[code_pos] = code;
                code_pos = out.len();
                out.push(0);
                code = 1;
            }
        }
    }
    out[code_pos] = code;
    out.push(0);
}

/// Appends the record that `run` (the bytes between two zeros, without them)
/// encodes to `out`. A code of 0, or one that announces more bytes than the run
/// holds, is malformed: the last group must end at the end of the run.
pub fn cobs_decode(run: &[u8], out: &mut Vec<u8>) -> Result<(), MalformedCobs> {
    let mut i = 0;
    while i < run.len() {
        let code = run[i] as usize;
        if code == 0 || i + code > run.len() {
            return Err(MalformedCobs);
        }
        out.extend_from_slice(&run[i + 1..i + code]);
        i += code;
        if code != 0xFF && i < run.len() {
            out.push(0);
        }
    }
    Ok(())
}

/// A CAN frame read from or written to a Bus Channel.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    /// The CAN identifier, without flag bits.
    pub can_id: u32,
    data: [u8; MAX_LENGTH],
    len: u8,
    /// The ECU time of a frame the ECU sent (0 for one netsim sends).
    pub time_us: u32,
    /// A 29-bit identifier.
    pub extended: bool,
    /// When the host read or wrote it.
    pub host_time: Instant,
}

impl Frame {
    /// A frame; `data` holds at most [`MAX_LENGTH`] bytes, or `None`.
    pub fn new(can_id: u32, data: &[u8], time_us: u32, extended: bool, host_time: Instant) -> Option<Frame> {
        if data.len() > MAX_LENGTH {
            return None;
        }
        let mut bytes = [0; MAX_LENGTH];
        bytes[..data.len()].copy_from_slice(data);
        Some(Frame {
            can_id,
            data: bytes,
            len: data.len() as u8,
            time_us,
            extended,
            host_time,
        })
    }

    /// Its data bytes.
    pub fn data(&self) -> &[u8] {
        &self.data[..self.len as usize]
    }
}

/// Frames are equal when everything but their host time is.
impl PartialEq for Frame {
    fn eq(&self, other: &Frame) -> bool {
        self.can_id == other.can_id && self.data() == other.data() && self.time_us == other.time_us && self.extended == other.extended
    }
}

impl Eq for Frame {}

/// A record a receiver keeps (`spec/bus-channel.md`, Receiving).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Record {
    Hello { version: u8, controller: u8 },
    Frame(Frame),
}

/// The record a decoded `record` is, or `None` for one a receiver drops: an
/// unknown type, a wrong size, more than 8 data bytes, a remote frame, or a
/// hello request (which only the ECU side receives).
pub fn parse_record(record: &[u8], host_time: Instant) -> Option<Record> {
    if record.len() == 3 && record[0] == RECORD_HELLO {
        return Some(Record::Hello {
            version: record[1],
            controller: record[2],
        });
    }
    if record.len() >= FRAME_HEADER && record[0] == RECORD_FRAME {
        let can_id = u32::from_le_bytes([record[1], record[2], record[3], record[4]]);
        let flags = record[5];
        let length = record[6] as usize;
        let time_us = u32::from_le_bytes([record[7], record[8], record[9], record[10]]);
        if length <= MAX_LENGTH && record.len() == FRAME_HEADER + length && flags & FLAG_REMOTE == 0 {
            let frame = Frame::new(can_id, &record[FRAME_HEADER..], time_us, flags & FLAG_EXTENDED != 0, host_time)?;
            return Some(Record::Frame(frame));
        }
    }
    None
}

/// Appends the frame record (before COBS) of a frame to `out`. `data` holds at
/// most [`MAX_LENGTH`] bytes.
pub fn frame_record(can_id: u32, data: &[u8], extended: bool, time_us: u32, out: &mut Vec<u8>) {
    debug_assert!(data.len() <= MAX_LENGTH);
    out.push(RECORD_FRAME);
    out.extend_from_slice(&can_id.to_le_bytes());
    out.push(if extended { FLAG_EXTENDED } else { 0 });
    out.push(data.len() as u8);
    out.extend_from_slice(&time_us.to_le_bytes());
    out.extend_from_slice(data);
}

/// The hello request record (before COBS), sent by the bus side.
pub fn hello_request_record() -> [u8; 1] {
    [RECORD_HELLO_REQUEST]
}

// --- The client (docs/design/bus-channel-client.md) ---------------------------

/// The ECU side does not follow the protocol netsim knows. Its `Display` is
/// the Python netsim's message, which starts with the socket's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolError(pub String);

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProtocolError {}

/// Why `request_hello` got no hello.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelError {
    /// No hello answered (an ECU of version 1), or an unknown version.
    Protocol(ProtocolError),
    /// The channel closed first.
    Closed(String),
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChannelError::Protocol(e) => e.fmt(f),
            ChannelError::Closed(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for ChannelError {}

/// A hello: the ECU side's protocol version and controller id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hello {
    pub version: u8,
    pub controller: u8,
}

/// How a channel started (`BusChannel::start`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// The ECU sent its hello first.
    Hello,
    /// It sent something else first: it was already running. A hello request was sent.
    Running,
    /// Nothing came within the timeout. A hello request was sent.
    Silent,
    /// The ECU side closed the channel before sending anything.
    Closed,
}

/// A listener of a channel's Frames, called on its reader thread (received)
/// or on the sending thread (sent).
pub type FrameListener = Arc<dyn Fn(&Frame) + Send + Sync>;

/// How to connect a [`BusChannel`].
#[derive(Clone)]
pub struct ConnectOptions {
    /// How long to retry connecting (default 5 s).
    pub connect_timeout: Duration,
    /// Sees every Frame received, from the first one.
    pub on_received: Option<FrameListener>,
    /// Sees every Frame sent, once written.
    pub on_sent: Option<FrameListener>,
    /// Called while connecting: when it returns false (the ECU side's process
    /// died), connecting stops.
    pub alive: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// Keep received Frames for `receive()` (default true). A client that only
    /// listens turns it off, so that nothing piles up.
    pub queue_received: bool,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        ConnectOptions {
            connect_timeout: Duration::from_secs(5),
            on_received: None,
            on_sent: None,
            alive: None,
            queue_received: true,
        }
    }
}

#[derive(Default)]
struct State {
    /// The first run of bytes was seen (or the channel closed).
    started: bool,
    hello: Option<Hello>,
    /// Hellos received so far.
    hellos: u64,
    /// A hello request was sent when the channel started.
    asked: bool,
    joined_running: bool,
    closed: bool,
    error: Option<ProtocolError>,
    /// Received Frames, for `receive()`.
    received: VecDeque<Frame>,
}

struct Inner {
    path: PathBuf,
    /// For writing and shutting down; the reader has its own handle.
    stream: UnixStream,
    send_lock: Mutex<()>,
    state: Mutex<State>,
    changed: Condvar,
    listeners: RwLock<Vec<FrameListener>>,
    sent_listeners: RwLock<Vec<FrameListener>>,
    queue_received: bool,
}

/// One Bus Channel, connected to the Unix socket the emulator serves. Cheap
/// to clone: the clones are the same channel.
///
/// The first run of bytes the ECU side sends decides how the channel started:
/// a hello (the ECU started with this client), or anything else (the client
/// joined an ECU already running): that first run may be the end of a record
/// and is dropped, and the channel asks for a hello.
#[derive(Clone)]
pub struct BusChannel {
    inner: Arc<Inner>,
}

const CONNECT_RETRY: Duration = Duration::from_millis(20);

impl BusChannel {
    /// Connects, retrying every 20 ms until the socket accepts, the timeout
    /// passes (the last error), or `alive` returns false.
    pub fn connect(path: impl AsRef<Path>, options: ConnectOptions) -> io::Result<BusChannel> {
        let path = path.as_ref().to_path_buf();
        let deadline = Instant::now() + options.connect_timeout;
        let stream = loop {
            match UnixStream::connect(&path) {
                Ok(stream) => break stream,
                Err(error) => {
                    if let Some(alive) = &options.alive {
                        if !alive() {
                            return Err(io::Error::new(
                                io::ErrorKind::ConnectionAborted,
                                format!("{}: the ECU side ended before serving its socket", path.display()),
                            ));
                        }
                    }
                    if Instant::now() > deadline {
                        return Err(error);
                    }
                    std::thread::sleep(CONNECT_RETRY);
                }
            }
        };
        let reader = stream.try_clone()?;
        let inner = Arc::new(Inner {
            path,
            stream,
            send_lock: Mutex::new(()),
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            listeners: RwLock::new(options.on_received.into_iter().collect()),
            sent_listeners: RwLock::new(options.on_sent.into_iter().collect()),
            queue_received: options.queue_received,
        });
        let for_reader = inner.clone();
        std::thread::Builder::new()
            .name("bus-channel".into())
            .spawn(move || read(for_reader, reader))?;
        Ok(BusChannel { inner })
    }

    /// The socket's path.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The last hello received.
    pub fn hello(&self) -> Option<Hello> {
        self.state().hello
    }

    /// Its first record was not a hello: the ECU was already running.
    pub fn joined_running(&self) -> bool {
        self.state().joined_running
    }

    pub fn is_closed(&self) -> bool {
        self.state().closed
    }

    /// The protocol error that stopped the reader.
    pub fn error(&self) -> Option<ProtocolError> {
        self.state().error.clone()
    }

    /// Waits until the channel is closed; true if it is.
    pub fn wait_closed(&self, timeout: Duration) -> bool {
        let state = self.state();
        let (state, _) = self
            .inner
            .changed
            .wait_timeout_while(state, timeout, |s| !s.closed)
            .unwrap_or_else(|e| e.into_inner());
        state.closed
    }

    fn wait_until(&self, timeout: Duration, mut done: impl FnMut(&State) -> bool) -> MutexGuard<'_, State> {
        let state = self.state();
        let (state, _) = self
            .inner
            .changed
            .wait_timeout_while(state, timeout, |s| !done(s))
            .unwrap_or_else(|e| e.into_inner());
        state
    }

    /// Asks for a hello unless one came or was asked for already; true when
    /// this call sent the request.
    fn ask_hello_once(&self) -> bool {
        ask_hello_once(&self.inner)
    }

    /// Waits for how the channel starts. With `Running` or `Silent`, the
    /// channel has asked for a hello: `wait_hello` tells whether one came;
    /// without one the ECU is taken as version 1. Fails on a protocol version
    /// this tool does not know.
    pub fn start(&self, timeout: Duration) -> Result<Start, ProtocolError> {
        let state = self.wait_until(timeout, |s| s.started);
        if let Some(error) = &state.error {
            return Err(error.clone());
        }
        if state.joined_running {
            return Ok(Start::Running);
        }
        if state.hello.is_some() {
            return Ok(Start::Hello);
        }
        if state.closed {
            return Ok(Start::Closed);
        }
        drop(state);
        if !self.ask_hello_once() && self.hello().is_some() {
            return Ok(Start::Hello); // it came just now, before the request went
        }
        Ok(Start::Silent)
    }

    /// Waits for the ECU's hello and returns the controller id. Fails when
    /// anything else comes first, nothing comes, or the version is unknown.
    pub fn expect_hello(&self, timeout: Duration) -> Result<u8, ProtocolError> {
        let state = self.wait_until(timeout, |s| s.started);
        if let Some(error) = &state.error {
            return Err(error.clone());
        }
        match (state.started, state.hello) {
            (true, Some(hello)) => Ok(hello.controller),
            _ => Err(ProtocolError(format!(
                "{}: expected a hello record first",
                self.inner.path.display()
            ))),
        }
    }

    /// Waits until a hello has been received; true if one has.
    pub fn wait_hello(&self, timeout: Duration) -> bool {
        self.wait_until(timeout, |s| s.hellos > 0 || s.closed).hello.is_some()
    }

    /// Sends a hello request and waits for the hello that answers it; returns
    /// the controller id.
    pub fn request_hello(&self, timeout: Duration) -> Result<u8, ChannelError> {
        let seen = self.state().hellos;
        send_hello_request(&self.inner);
        let state = self.wait_until(timeout, |s| s.hellos > seen || s.closed);
        if let Some(error) = &state.error {
            return Err(ChannelError::Protocol(error.clone()));
        }
        if state.hellos > seen {
            return Ok(state.hello.expect("a hello").controller);
        }
        let path = self.inner.path.display();
        if state.closed {
            return Err(ChannelError::Closed(format!(
                "{path}: the Bus Channel closed before a hello answered the hello request"
            )));
        }
        Err(ChannelError::Protocol(ProtocolError(format!(
            "{path}: no hello within {} s of a hello request",
            crate::pyfmt::seconds(timeout)
        ))))
    }

    /// The next Frame the ECU sent, or `None` when none comes within the
    /// timeout, or the channel is closed.
    pub fn receive(&self, timeout: Duration) -> Option<Frame> {
        let mut state = self.wait_until(timeout, |s| !s.received.is_empty() || s.closed);
        state.received.pop_front()
    }

    /// Calls `listener` on the reader thread for every Frame the ECU sends.
    pub fn listen(&self, listener: impl Fn(&Frame) + Send + Sync + 'static) {
        self.inner
            .listeners
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::new(listener));
    }

    /// Calls `listener` for every Frame sent to the ECU, once written.
    pub fn listen_sent(&self, listener: impl Fn(&Frame) + Send + Sync + 'static) {
        self.inner
            .sent_listeners
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::new(listener));
    }

    /// Sends a Frame (time_us 0), written whole.
    pub fn send(&self, can_id: u32, data: &[u8], extended: bool) -> io::Result<Frame> {
        if data.len() > MAX_LENGTH {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "more than 8 data bytes"));
        }
        let mut record = Vec::with_capacity(MAX_RECORD);
        frame_record(can_id, data, extended, 0, &mut record);
        let mut wire = Vec::with_capacity(MAX_WIRE_RUN + 2);
        cobs_encode(&record, &mut wire);
        let frame = {
            let _guard = self.inner.send_lock.lock().unwrap_or_else(|e| e.into_inner());
            (&self.inner.stream).write_all(&wire)?;
            Frame::new(can_id, data, 0, extended, Instant::now()).expect("at most 8 bytes")
        };
        let listeners = self.inner.sent_listeners.read().unwrap_or_else(|e| e.into_inner()).clone();
        for listener in listeners {
            listener(&frame);
        }
        Ok(frame)
    }

    /// Sends several Frames (time_us 0) in one write; what `send` does for
    /// each, without its listeners.
    pub fn send_batch(&self, frames: &[(u32, [u8; MAX_LENGTH], u8, bool)]) -> io::Result<()> {
        let mut wire = Vec::with_capacity(frames.len() * (MAX_WIRE_RUN + 1));
        let mut record = Vec::with_capacity(MAX_RECORD);
        for (can_id, data, len, extended) in frames {
            record.clear();
            frame_record(*can_id, &data[..*len as usize], *extended, 0, &mut record);
            cobs_encode(&record, &mut wire);
        }
        let _guard = self.inner.send_lock.lock().unwrap_or_else(|e| e.into_inner());
        (&self.inner.stream).write_all(&wire)
    }

    /// Writes bytes as they are, under the lock `send` takes: what the
    /// Python netsim's `channel.sock.sendall` does, for tests of how an ECU
    /// takes a malformed record. No listener hears it.
    pub fn send_raw(&self, wire: &[u8]) -> io::Result<()> {
        let _guard = self.inner.send_lock.lock().unwrap_or_else(|e| e.into_inner());
        (&self.inner.stream).write_all(wire)
    }

    /// Shuts the socket down both ways; the reader then ends.
    pub fn close(&self) {
        let _ = self.inner.stream.shutdown(Shutdown::Both);
    }
}

fn send_hello_request(inner: &Inner) {
    let mut wire = Vec::with_capacity(3);
    cobs_encode(&hello_request_record(), &mut wire);
    let _guard = inner.send_lock.lock().unwrap_or_else(|e| e.into_inner());
    let _ = (&inner.stream).write_all(&wire); // closed: the reader reports it
}

fn ask_hello_once(inner: &Inner) -> bool {
    {
        let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.hello.is_some() || state.asked {
            return false;
        }
        state.asked = true;
    }
    send_hello_request(inner);
    true
}

/// The reader thread: splits the stream at each 0x00 and handles each run.
fn read(inner: Arc<Inner>, mut stream: UnixStream) {
    let mut buffer: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];
    let mut decoded = Vec::with_capacity(MAX_RECORD);
    'reading: loop {
        let n = match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let host_time = Instant::now();
        buffer.extend_from_slice(&chunk[..n]);
        let mut start = 0;
        while let Some(zero) = buffer[start..].iter().position(|&b| b == 0) {
            let run = &buffer[start..start + zero];
            start += zero + 1;
            if !handle_run(&inner, run, host_time, &mut decoded) {
                break 'reading;
            }
        }
        buffer.drain(..start);
    }
    let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
    state.started = true;
    state.closed = true;
    inner.changed.notify_all();
}

/// Handles one run; false when the reader must stop (an unknown version).
fn handle_run(inner: &Inner, run: &[u8], host_time: Instant, decoded: &mut Vec<u8>) -> bool {
    let record = if !run.is_empty() && run.len() <= MAX_WIRE_RUN {
        decoded.clear();
        match cobs_decode(run, decoded) {
            Ok(()) => parse_record(decoded, host_time),
            Err(MalformedCobs) => None,
        }
    } else {
        None
    };
    let first = !inner.state.lock().unwrap_or_else(|e| e.into_inner()).started;
    let mut keep_reading = true;
    match record {
        Some(Record::Hello { version, controller }) => {
            let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.hello = Some(Hello { version, controller });
            if !KNOWN_VERSIONS.contains(&version) {
                // Refuse it: close and report, without reading on (spec section 4).
                let known: Vec<String> = KNOWN_VERSIONS.iter().map(|v| v.to_string()).collect();
                state.error = Some(ProtocolError(format!(
                    "{}: Bus Channel protocol version {version}, this tool knows {}",
                    inner.path.display(),
                    known.join(", ")
                )));
                let _ = inner.stream.shutdown(Shutdown::Both);
                keep_reading = false;
            }
            state.hellos += 1;
        }
        _ if first && !run.is_empty() => {
            // Up to and including the first 0x00: dropped.
            inner.state.lock().unwrap_or_else(|e| e.into_inner()).joined_running = true;
            ask_hello_once(inner);
        }
        Some(Record::Frame(frame)) => {
            let listeners = inner.listeners.read().unwrap_or_else(|e| e.into_inner());
            for listener in listeners.iter() {
                listener(&frame);
            }
            drop(listeners);
            if inner.queue_received {
                inner.state.lock().unwrap_or_else(|e| e.into_inner()).received.push_back(frame);
                inner.changed.notify_all();
            }
            return true; // started already: it is not the first run
        }
        None => {}
    }
    if !run.is_empty() {
        inner.state.lock().unwrap_or_else(|e| e.into_inner()).started = true;
    }
    inner.changed.notify_all();
    keep_reading
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reader (a first run that is not a hello) and start() (its timeout)
    /// may both decide to ask for a hello at the same moment: one request goes
    /// (test_one_hello_request_when_the_reader_and_start_decide_it_at_once).
    #[test]
    fn one_hello_request_when_the_reader_and_start_decide_it_at_once() {
        use std::os::unix::net::UnixListener;
        let path = std::env::temp_dir().join(format!("netsim-unit-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let channel = BusChannel::connect(&path, ConnectOptions::default()).unwrap();
        let (mut side, _) = listener.accept().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (channel, barrier) = (channel.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    channel.ask_hello_once()
                })
            })
            .collect();
        let sent = threads.into_iter().map(|t| t.join().unwrap()).filter(|&asked| asked).count();
        assert_eq!(sent, 1);
        channel.close();
        let mut wire = Vec::new();
        side.read_to_end(&mut wire).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(wire, [0x02, 0x02, 0x00]);
    }

    fn cobs(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        cobs_encode(data, &mut out);
        out
    }

    #[test]
    fn a_block_of_254_nonzero_bytes_starts_a_new_group() {
        let data = [7u8; 254];
        let wire = cobs(&data);
        assert_eq!(wire[0], 0xFF);
        assert_eq!(&wire[255..], &[0x01, 0x00]);
        let mut back = Vec::new();
        cobs_decode(&wire[..wire.len() - 1], &mut back).unwrap();
        assert_eq!(back, data);
    }

    #[test]
    fn an_empty_record() {
        assert_eq!(cobs(&[]), [0x01, 0x00]);
        let mut back = Vec::new();
        cobs_decode(&[0x01], &mut back).unwrap();
        assert!(back.is_empty());
    }

    #[test]
    fn a_code_of_zero_is_malformed() {
        assert_eq!(cobs_decode(&[0x00, 0x01], &mut Vec::new()), Err(MalformedCobs));
    }

    #[test]
    fn frames_compare_without_their_host_time() {
        let a = Frame::new(1, &[2], 3, false, Instant::now()).unwrap();
        let b = Frame::new(1, &[2], 3, false, Instant::now() + std::time::Duration::from_secs(1)).unwrap();
        assert_eq!(a, b);
        assert!(Frame::new(1, &[0; 9], 0, false, Instant::now()).is_none());
    }

    #[test]
    fn frames_differing_in_anything_but_their_host_time_differ() {
        let now = Instant::now();
        let a = Frame::new(1, &[2], 3, false, now).unwrap();
        for other in [
            Frame::new(9, &[2], 3, false, now),
            Frame::new(1, &[9], 3, false, now),
            Frame::new(1, &[2, 0], 3, false, now),
            Frame::new(1, &[2], 9, false, now),
            Frame::new(1, &[2], 3, true, now),
        ] {
            assert_ne!(a, other.unwrap());
        }
    }

    /// docs/design/bus-channel-client.md: once the channel is closed, waiting
    /// on it returns at once, not after the timeout.
    #[test]
    fn a_closed_channel_answers_at_once() {
        use std::os::unix::net::UnixListener;
        let path = std::env::temp_dir().join(format!("netsim-unit-closed-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let channel = BusChannel::connect(&path, ConnectOptions::default()).unwrap();
        let (side, _) = listener.accept().unwrap();
        let _ = std::fs::remove_file(&path);
        drop(side);
        assert!(channel.wait_closed(Duration::from_secs(5)));
        let long = Duration::from_secs(10);
        let started = Instant::now();
        assert!(channel.receive(long).is_none());
        assert!(!channel.wait_hello(long));
        assert!(matches!(channel.request_hello(long), Err(ChannelError::Closed(_))));
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    }
}
