// SPDX-License-Identifier: Apache-2.0
//! The step protocol, version 1 (`spec/step-protocol.md`, openEaC's): records
//! on two pipes that let an ECU run until a time and bring its Frames back.
//! This module holds the records, and netsim's end of an ECU's pipes, which
//! the clock of a Simulation drives (`docs/design/simulation-time.md`).

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::channel::{cobs_decode, cobs_encode, frame_record, parse_record, Frame, ProtocolError, Record, MAX_LENGTH, MAX_RECORD};
use crate::sys::{self, O_NONBLOCK};

/// The step protocol version netsim speaks.
pub const STEP_VERSION: u8 = 1;
/// The most bytes of a write the host never cuts (`PIPE_BUF`).
const WRITE_MAX: usize = 4096;
/// The longest run of bytes between two zeros that can hold a record: a frame
/// record behind its type and controller, and the COBS code.
const RUN_MAX: usize = 2 + MAX_RECORD + 1;

const RECORD_HELLO: u8 = 0x00;
const RECORD_FRAME: u8 = 0x01;
const RECORD_HELLO_REQUEST: u8 = 0x02;
const RECORD_RUN: u8 = 0x03;
const RECORD_DONE: u8 = 0x04;

/// A record the clock side keeps. Times are the ECU's, from its CAN driver's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepRecord {
    /// `controllers`: bit N is set when it has the CAN controller with id N.
    /// `token`: the hello request's, or 0 when the ECU's CAN driver initializes.
    Hello {
        version: u8,
        controllers: u32,
        time_ns: u64,
        token: u32,
    },
    Frame {
        controller: u8,
        frame: Frame,
    },
    Done {
        time_ns: u64,
    },
}

/// The record a decoded `record` is, or `None` for one the clock side drops.
pub fn parse_step_record(record: &[u8], host_time: Instant) -> Option<StepRecord> {
    let u64_at = |i: usize| u64::from_le_bytes(record[i..i + 8].try_into().expect("8 bytes"));
    match *record.first()? {
        RECORD_HELLO if record.len() == 18 => Some(StepRecord::Hello {
            version: record[1],
            controllers: u32::from_le_bytes(record[2..6].try_into().expect("4 bytes")),
            time_ns: u64_at(6),
            token: u32::from_le_bytes(record[14..18].try_into().expect("4 bytes")),
        }),
        RECORD_FRAME if record.len() > 2 => match parse_record(&record[2..], host_time)? {
            Record::Frame(frame) => Some(StepRecord::Frame {
                controller: record[1],
                frame,
            }),
            Record::Hello { .. } => None,
        },
        RECORD_DONE if record.len() == 9 => Some(StepRecord::Done { time_ns: u64_at(1) }),
        _ => None,
    }
}

/// Appends a Frame for the ECU's controller, as it goes on the pipe. `data`
/// holds at most 8 bytes.
pub fn push_step_frame(controller: u8, can_id: u32, data: &[u8], extended: bool, wire: &mut Vec<u8>) {
    debug_assert!(data.len() <= MAX_LENGTH);
    let mut record = Vec::with_capacity(RUN_MAX);
    record.extend_from_slice(&[RECORD_FRAME, controller]);
    frame_record(can_id, data, extended, 0, &mut record);
    cobs_encode(&record, wire);
}

/// Appends a `run` until that time of the ECU, as it goes on the pipe.
pub fn push_run(until_ns: u64, wire: &mut Vec<u8>) {
    let mut record = [RECORD_RUN; 9];
    record[1..].copy_from_slice(&until_ns.to_le_bytes());
    cobs_encode(&record, wire);
}

/// Appends a hello request, as it goes on the pipe. The hello that answers it
/// has the same `token`.
pub fn push_step_hello_request(token: u32, wire: &mut Vec<u8>) {
    let mut record = [RECORD_HELLO_REQUEST; 5];
    record[1..].copy_from_slice(&token.to_le_bytes());
    cobs_encode(&record, wire);
}

/// A token that no earlier clock side of an ECU is likely to have used.
pub fn new_token() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    // std's hashing keys are random
    let random = std::collections::hash_map::RandomState::new().build_hasher().finish();
    (random as u32).max(2)
}

/// The token of the requests that only wake an ECU: `new_token` never gives it.
const TOKEN_WAKE: u32 = 1;

/// What an ECU did in a Step, or how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepEnd {
    /// It stands still at that time of its clock.
    Done { time_ns: u64 },
    /// Its CAN driver initialized again: it stands still at that time of its
    /// new clock, and does not finish the Step.
    Restarted { time_ns: u64 },
    /// Its emulator closed the pipes.
    Closed,
    /// The caller stopped waiting.
    Abandoned,
    /// It speaks another version of the protocol.
    Protocol(ProtocolError),
}

/// netsim's end of an ECU's two pipes.
pub struct StepPipes {
    path: PathBuf,
    input: File,
    output: File,
    /// Read, not decoded yet.
    buffer: Vec<u8>,
    /// The ECU has said something: from then on, the end of the stream is its end.
    /// Before, the emulator may not have opened the pipe yet.
    heard: bool,
}

impl StepPipes {
    /// Opens the pipes once an ECU holds them: `None` while none does (they
    /// may not even exist yet). Fails when another program that drives the
    /// ECU through `StepPipes` has them: reading here would take its records.
    pub fn open(input: &Path, output: &Path) -> io::Result<Option<StepPipes>> {
        let opened = |path: &Path, options: &mut OpenOptions| match options.custom_flags(O_NONBLOCK).open(path) {
            Ok(file) => Ok(Some(file)),
            Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(sys::ENXIO) => Ok(None),
            Err(e) => Err(e),
        };
        // To write, it opens only once the ECU has it open to read.
        let Some(input_file) = opened(input, OpenOptions::new().write(true))? else {
            return Ok(None);
        };
        let Some(output_file) = opened(output, OpenOptions::new().read(true))? else {
            return Ok(None);
        };
        for (path, file) in [(input, &input_file), (output, &output_file)] {
            if !is_pipe(file)? {
                return Err(io::Error::other(format!("{} is not a pipe", path.display())));
            }
        }
        match output_file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(io::Error::other("another netsim drives this ECU")),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        Ok(Some(StepPipes {
            path: output.to_path_buf(),
            input: input_file,
            output: output_file,
            buffer: Vec::with_capacity(4096),
            heard: false,
        }))
    }

    /// Writes whole records. While the pipe is full, it reads what the ECU
    /// says, so that neither waits for the other. False when the ECU has
    /// ended, or `wait` returned false.
    pub fn write(&mut self, wire: &[u8], wait: &mut dyn FnMut() -> bool) -> bool {
        let mut rest = wire;
        while !rest.is_empty() {
            // up to the last whole record that fits
            let end = if rest.len() <= WRITE_MAX {
                rest.len()
            } else {
                1 + rest[..WRITE_MAX]
                    .iter()
                    .rposition(|&b| b == 0)
                    .expect("a record shorter than a write")
            };
            match self.input.write(&rest[..end]) {
                Ok(n) => rest = &rest[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if !self.fill() || !wait() {
                        return false;
                    }
                    // a full write needs PIPE_BUF bytes of room, which poll() tells
                    sys::wait_ready(self.output.as_raw_fd(), Some(self.input.as_raw_fd()), WAIT_SLICE);
                }
                Err(_) => return false,
            }
        }
        true
    }

    /// Reads what is there; false at the end of the stream.
    fn fill(&mut self) -> bool {
        let mut chunk = [0u8; 4096];
        loop {
            match self.output.read(&mut chunk) {
                Ok(0) => return !self.heard,
                Ok(n) => {
                    self.heard = true;
                    self.buffer.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return e.kind() == io::ErrorKind::WouldBlock,
            }
        }
    }

    /// Waits for a record `take` answers with `Some`, giving it each one in
    /// order. `wait` is called at least every `WAIT_SLICE` while nothing
    /// comes: false gives up.
    fn read<T>(&mut self, wait: &mut dyn FnMut() -> bool, mut take: impl FnMut(StepRecord) -> Option<T>) -> Result<T, StepEnd> {
        let mut decoded = Vec::with_capacity(RUN_MAX);
        let mut open = true;
        loop {
            let mut start = 0;
            let mut found = None;
            while let Some(zero) = self.buffer[start..].iter().position(|&b| b == 0) {
                let run = &self.buffer[start..start + zero];
                start += zero + 1;
                if run.is_empty() || run.len() > RUN_MAX {
                    continue;
                }
                decoded.clear();
                if cobs_decode(run, &mut decoded).is_err() {
                    continue;
                }
                let Some(record) = parse_step_record(&decoded, Instant::now()) else {
                    continue;
                };
                if let StepRecord::Hello { version, .. } = record {
                    if version != STEP_VERSION {
                        return Err(StepEnd::Protocol(ProtocolError(format!(
                            "{}: step protocol version {version}, this tool knows {STEP_VERSION}",
                            self.path.display()
                        ))));
                    }
                }
                found = take(record);
                if found.is_some() {
                    break;
                }
            }
            self.buffer.drain(..start);
            if let Some(found) = found {
                return Ok(found);
            }
            if !open {
                return Err(StepEnd::Closed);
            }
            let before = self.buffer.len();
            open = self.fill();
            if open && self.buffer.len() == before {
                if !wait() {
                    return Err(StepEnd::Abandoned);
                }
                if self.heard {
                    sys::wait_ready(self.output.as_raw_fd(), None, WAIT_SLICE);
                } else {
                    std::thread::sleep(OPEN_RETRY);
                }
            }
        }
    }

    /// The ECU's hello with that token, 0 for the one it sends by itself:
    /// (controllers, its time). Drops what comes before.
    pub fn hello(&mut self, token: u32, mut wait: impl FnMut() -> bool) -> Result<(u32, u64), StepEnd> {
        self.read(&mut wait, |record| match record {
            StepRecord::Hello {
                controllers,
                time_ns,
                token: t,
                ..
            } if t == token => Some((controllers, time_ns)),
            _ => None,
        })
    }

    /// Reads the Frames of the Step (their controller, the Frame) until the
    /// ECU is done, or has ended.
    pub fn finish(&mut self, mut wait: impl FnMut() -> bool, mut on_frame: impl FnMut(u8, Frame)) -> StepEnd {
        let done = self.read(&mut wait, |record| match record {
            StepRecord::Done { time_ns } => Some(StepEnd::Done { time_ns }),
            StepRecord::Frame { controller, frame } => {
                on_frame(controller, frame);
                None
            }
            StepRecord::Hello { time_ns, token: 0, .. } => Some(StepEnd::Restarted { time_ns }),
            // it answers a request, such as wake()'s of another netsim that gave up
            StepRecord::Hello { .. } => None,
        });
        done.unwrap_or_else(|end| end)
    }
}

fn is_pipe(file: &File) -> io::Result<bool> {
    use std::os::unix::fs::FileTypeExt;
    Ok(file.metadata()?.file_type().is_fifo())
}

/// Wakes the ECU that stands still at this pipe, if one does, without letting
/// it run: an emulator that waits on its pipe does not see that it was told
/// to end.
pub(crate) fn wake(input: &Path) {
    let mut wire = Vec::new();
    push_step_hello_request(TOKEN_WAKE, &mut wire);
    if let Ok(mut pipe) = OpenOptions::new().write(true).custom_flags(O_NONBLOCK).open(input) {
        if is_pipe(&pipe).unwrap_or(false) {
            let _ = pipe.write(&wire);
        }
    }
}

/// How often to look for an ECU that has not opened its pipes, or said nothing yet.
pub const OPEN_RETRY: Duration = Duration::from_millis(5);
/// How long a wait lasts before its caller is asked again.
pub const WAIT_SLICE: Duration = Duration::from_millis(50);
