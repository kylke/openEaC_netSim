// SPDX-License-Identifier: Apache-2.0
//! A classic CAN frame, as it goes over the buses of a Simulation.

/// The most data bytes of a classic CAN frame.
pub const MAX_LENGTH: usize = 8;

/// A CAN frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// The CAN identifier, without flag bits.
    pub can_id: u32,
    data: [u8; MAX_LENGTH],
    len: u8,
    /// The ECU time of a frame the ECU sent (0 for one netsim sends).
    pub time_us: u32,
    /// A 29-bit identifier.
    pub extended: bool,
}

impl Frame {
    /// A frame; `data` holds at most [`MAX_LENGTH`] bytes, or `None`.
    pub fn new(can_id: u32, data: &[u8], time_us: u32, extended: bool) -> Option<Frame> {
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
        })
    }

    /// Its data bytes.
    pub fn data(&self) -> &[u8] {
        &self.data[..self.len as usize]
    }
}
