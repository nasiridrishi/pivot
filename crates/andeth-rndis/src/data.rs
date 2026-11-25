//! Splitting bulk transfers into Ethernet frames, without copying.

use crate::consts::*;

/// DataOffset counts from its own field (Microsoft ff570635), so this is where it is based.
const DATA_BASE: usize = DATA_OFFSET;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PacketError {
    #[error("transfer of {0} bytes is shorter than a packet header")]
    Runt(usize),
    #[error("message at {at} has type {kind:#010x}, expected a packet")]
    NotPacket { at: usize, kind: u32 },
    #[error("packet at {at} claims {claimed} bytes, {available} present")]
    BadLength {
        at: usize,
        claimed: usize,
        available: usize,
    },
    #[error("packet at {at} places {len} data bytes at {offset}, outside its {claimed} bytes")]
    BadData {
        at: usize,
        offset: usize,
        len: usize,
        claimed: usize,
    },
}

/// Yields the frames in one bulk transfer. Stops after the first error, because the length
/// that would locate the next packet can no longer be trusted.
pub struct Packets<'a> {
    transfer: &'a [u8],
    at: usize,
}

impl<'a> Packets<'a> {
    pub fn new(transfer: &'a [u8]) -> Self {
        Self { transfer, at: 0 }
    }

    fn step(&mut self) -> Result<Option<&'a [u8]>, PacketError> {
        let at = self.at;
        let rest = &self.transfer[at..];
        if rest.len() < DATA_HEADER_LEN {
            // Microsoft ff570635 leaves the last packet's padding out of its length.
            return if at == 0 && !rest.is_empty() {
                Err(PacketError::Runt(rest.len()))
            } else {
                Ok(None)
            };
        }
        let kind = word(rest, MESSAGE_TYPE);
        if kind != MSG_PACKET as usize {
            return if at > 0 && rest.iter().all(|&b| b == 0) {
                Ok(None)
            } else {
                Err(PacketError::NotPacket {
                    at,
                    kind: kind as u32,
                })
            };
        }
        let claimed = word(rest, MESSAGE_LENGTH);
        if claimed < DATA_HEADER_LEN || claimed > rest.len() {
            return Err(PacketError::BadLength {
                at,
                claimed,
                available: rest.len(),
            });
        }
        let offset = word(rest, DATA_OFFSET);
        let len = word(rest, DATA_LENGTH);
        let bad = PacketError::BadData {
            at,
            offset,
            len,
            claimed,
        };
        // Each field is at most u32::MAX, so these sums cannot overflow a 64-bit usize.
        let start = DATA_BASE + offset;
        let end = start + len;
        if start < DATA_HEADER_LEN || end > claimed {
            return Err(bad);
        }
        self.at += claimed;
        Ok(Some(&rest[start..end]))
    }
}

impl<'a> Iterator for Packets<'a> {
    type Item = Result<&'a [u8], PacketError>;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.step().transpose();
        if !matches!(item, Some(Ok(_))) {
            self.at = self.transfer.len();
        }
        item
    }
}

fn word(m: &[u8], at: usize) -> usize {
    u32::from_le_bytes([m[at], m[at + 1], m[at + 2], m[at + 3]]) as usize
}

/// What the device accepts in one bulk OUT transfer.
#[derive(Debug, Clone, Copy)]
pub struct BatchLimits {
    pub max_transfer: usize,
    pub max_packets: usize,
    /// In bytes, and a power of two.
    pub alignment: usize,
    /// The bulk OUT endpoint's maximum packet size.
    pub usb_packet: usize,
}

/// Builds one transfer in place. The buffer never grows past `max_transfer`, so a buffer
/// allocated with that capacity is never reallocated.
pub struct Batch {
    limits: BatchLimits,
    buffer: Vec<u8>,
    packets: usize,
    last: usize,
}

impl Batch {
    pub fn new(limits: BatchLimits, mut buffer: Vec<u8>) -> Self {
        buffer.clear();
        Self {
            limits,
            buffer,
            packets: 0,
            last: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.packets == 0
    }

    /// Returns `false`, changing nothing, if the frame does not fit.
    pub fn push(&mut self, frame: &[u8]) -> bool {
        let start = self.buffer.len().next_multiple_of(self.limits.alignment);
        let end = start + DATA_HEADER_LEN + frame.len();
        // One byte is kept free for the padding that `finish` may add.
        if self.packets == self.limits.max_packets || end >= self.limits.max_transfer {
            return false;
        }
        if self.packets > 0 {
            // Alignment padding belongs to the packet before it (Microsoft ff570635).
            let padded = (start - self.last) as u32;
            put(&mut self.buffer, self.last + MESSAGE_LENGTH, padded);
        }
        self.buffer.resize(start + DATA_HEADER_LEN, 0);
        put(&mut self.buffer, start + MESSAGE_TYPE, MSG_PACKET);
        put(
            &mut self.buffer,
            start + MESSAGE_LENGTH,
            (end - start) as u32,
        );
        put(
            &mut self.buffer,
            start + DATA_OFFSET,
            (DATA_HEADER_LEN - DATA_BASE) as u32,
        );
        put(&mut self.buffer, start + DATA_LENGTH, frame.len() as u32);
        self.buffer.extend_from_slice(frame);
        self.last = start;
        self.packets += 1;
        true
    }

    /// A transfer that is a multiple of the USB packet size would need a zero-length packet
    /// to end it, which RNDIS hosts must not send. One zero byte avoids that (Linux
    /// `usbnet.c`, `usbnet_start_xmit`).
    pub fn finish(mut self) -> Vec<u8> {
        if !self.buffer.is_empty() && self.buffer.len().is_multiple_of(self.limits.usb_packet) {
            self.buffer.push(0);
        }
        self.buffer
    }
}

fn put(m: &mut [u8], at: usize, value: u32) {
    m[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
