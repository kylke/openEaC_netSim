// SPDX-License-Identifier: Apache-2.0
//! The Bus Channel protocol, versions 1 and 2 (`spec/bus-channel.md`, openEaC's):
//! records framed with COBS, each followed by `0x00`. This module holds the
//! records and their framing; the client that connects to a Bus Channel comes
//! with the Simulation (`docs/design/bus-channel-client.md`).

use std::fmt;
use std::time::Instant;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
