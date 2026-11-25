//! Encoding and decoding of control-channel messages.

use crate::consts::*;

/// Information-buffer offsets in QUERY and SET count from the RequestId field
/// (Microsoft ff570641, ff570638 and ff570654; `rndis_query` in Linux `rndis_host.c`).
const INFO_BASE: usize = REQUEST_ID;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    #[error("message of {0} bytes has no header")]
    TooShort(usize),
    #[error(
        "message type {kind:#010x} claims {claimed} bytes, {available} present, {minimum} required"
    )]
    BadLength {
        kind: u32,
        claimed: usize,
        available: usize,
        minimum: usize,
    },
    #[error("information buffer at {offset} of length {len} lies outside the message")]
    BadInfoBuffer { offset: usize, len: usize },
    #[error("unexpected message type {0:#010x}")]
    UnknownType(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitComplete {
    pub major: u32,
    pub minor: u32,
    pub device_flags: u32,
    pub medium: u32,
    pub max_packets_per_message: u32,
    pub max_transfer_size: u32,
    pub packet_alignment: u32,
}

/// Anything a device may return on the control channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message<'a> {
    InitComplete {
        request_id: u32,
        status: u32,
        body: InitComplete,
    },
    QueryComplete {
        request_id: u32,
        status: u32,
        info: &'a [u8],
    },
    SetComplete {
        request_id: u32,
        status: u32,
    },
    ResetComplete {
        status: u32,
        addressing_reset: bool,
    },
    Keepalive {
        request_id: u32,
    },
    KeepaliveComplete {
        request_id: u32,
        status: u32,
    },
    Indicate {
        status: u32,
    },
}

impl<'a> Message<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        if bytes.len() < REQUEST_ID {
            return Err(DecodeError::TooShort(bytes.len()));
        }
        let kind = get(bytes, MESSAGE_TYPE);
        let claimed = get(bytes, MESSAGE_LENGTH) as usize;
        let minimum = match kind {
            INIT_C => INIT_C_LEN,
            QUERY_C => QUERY_C_LEN,
            SET_C => SET_C_LEN,
            RESET_C => RESET_C_LEN,
            MSG_KEEPALIVE => KEEPALIVE_LEN,
            KEEPALIVE_C => KEEPALIVE_C_LEN,
            MSG_INDICATE => INDICATE_LEN,
            _ => return Err(DecodeError::UnknownType(kind)),
        };
        if claimed < minimum || claimed > bytes.len() {
            return Err(DecodeError::BadLength {
                kind,
                claimed,
                available: bytes.len(),
                minimum,
            });
        }
        let m = &bytes[..claimed];
        let request_id = get(m, REQUEST_ID);
        Ok(match kind {
            INIT_C => Message::InitComplete {
                request_id,
                status: get(m, INIT_C_STATUS),
                body: InitComplete {
                    major: get(m, INIT_C_MAJOR),
                    minor: get(m, INIT_C_MINOR),
                    device_flags: get(m, INIT_C_DEVICE_FLAGS),
                    medium: get(m, INIT_C_MEDIUM),
                    max_packets_per_message: get(m, INIT_C_MAX_PACKETS),
                    max_transfer_size: get(m, INIT_C_MAX_TRANSFER),
                    packet_alignment: get(m, INIT_C_ALIGNMENT),
                },
            },
            QUERY_C => Message::QueryComplete {
                request_id,
                status: get(m, QUERY_C_STATUS),
                info: info_buffer(m)?,
            },
            SET_C => Message::SetComplete {
                request_id,
                status: get(m, SET_C_STATUS),
            },
            RESET_C => Message::ResetComplete {
                status: get(m, RESET_C_STATUS),
                addressing_reset: get(m, RESET_C_ADDRESSING) != 0,
            },
            MSG_KEEPALIVE => Message::Keepalive { request_id },
            KEEPALIVE_C => Message::KeepaliveComplete {
                request_id,
                status: get(m, KEEPALIVE_C_STATUS),
            },
            _ => Message::Indicate {
                status: get(m, INDICATE_STATUS),
            },
        })
    }
}

const INIT_C: u32 = MSG_INIT | MSG_COMPLETION;
const QUERY_C: u32 = MSG_QUERY | MSG_COMPLETION;
const SET_C: u32 = MSG_SET | MSG_COMPLETION;
const RESET_C: u32 = MSG_RESET | MSG_COMPLETION;
const KEEPALIVE_C: u32 = MSG_KEEPALIVE | MSG_COMPLETION;

fn info_buffer(m: &[u8]) -> Result<&[u8], DecodeError> {
    let len = get(m, QUERY_C_INFO_LEN) as usize;
    let offset = get(m, QUERY_C_INFO_OFFSET) as usize;
    if len == 0 {
        return Ok(&[]);
    }
    let start = INFO_BASE + offset;
    if start < QUERY_C_LEN {
        return Err(DecodeError::BadInfoBuffer { offset, len });
    }
    start
        .checked_add(len)
        .and_then(|end| m.get(start..end))
        .ok_or(DecodeError::BadInfoBuffer { offset, len })
}

pub fn init(request_id: u32, max_transfer: u32) -> Vec<u8> {
    let mut m = message(MSG_INIT, INIT_LEN, request_id);
    put(&mut m, INIT_MAJOR, MAJOR_VERSION);
    put(&mut m, INIT_MINOR, MINOR_VERSION);
    put(&mut m, INIT_MAX_TRANSFER, max_transfer);
    m
}

/// `input_len` zero bytes follow the header; some devices require room for the reply.
pub fn query(request_id: u32, oid: u32, input_len: usize) -> Vec<u8> {
    let mut m = message(MSG_QUERY, QUERY_LEN + input_len, request_id);
    put(&mut m, QUERY_OID, oid);
    if input_len > 0 {
        put(&mut m, QUERY_INFO_LEN, input_len as u32);
        put(&mut m, QUERY_INFO_OFFSET, (QUERY_LEN - INFO_BASE) as u32);
    }
    m
}

pub fn set(request_id: u32, oid: u32, value: u32) -> Vec<u8> {
    let data = value.to_le_bytes();
    let mut m = message(MSG_SET, SET_LEN + data.len(), request_id);
    put(&mut m, SET_OID, oid);
    put(&mut m, SET_INFO_LEN, data.len() as u32);
    put(&mut m, SET_INFO_OFFSET, (SET_LEN - INFO_BASE) as u32);
    m[SET_LEN..].copy_from_slice(&data);
    m
}

pub fn halt(request_id: u32) -> Vec<u8> {
    message(MSG_HALT, HALT_LEN, request_id)
}

/// RESET has a reserved field where other messages carry the request id.
pub fn reset() -> Vec<u8> {
    message(MSG_RESET, RESET_LEN, 0)
}

pub fn keepalive(request_id: u32) -> Vec<u8> {
    message(MSG_KEEPALIVE, KEEPALIVE_LEN, request_id)
}

pub fn keepalive_complete(request_id: u32) -> Vec<u8> {
    let mut m = message(KEEPALIVE_C, KEEPALIVE_C_LEN, request_id);
    put(&mut m, KEEPALIVE_C_STATUS, STATUS_SUCCESS);
    m
}

fn message(kind: u32, len: usize, request_id: u32) -> Vec<u8> {
    let mut m = vec![0; len];
    put(&mut m, MESSAGE_TYPE, kind);
    put(&mut m, MESSAGE_LENGTH, len as u32);
    put(&mut m, REQUEST_ID, request_id);
    m
}

fn get(m: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([m[at], m[at + 1], m[at + 2], m[at + 3]])
}

fn put(m: &mut [u8], at: usize, value: u32) {
    m[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
