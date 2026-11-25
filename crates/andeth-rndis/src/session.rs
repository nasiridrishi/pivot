//! Request/response handling over any control pipe.

use std::time::{Duration, Instant};

use crate::consts::*;
use crate::control::{self, DecodeError, InitComplete, Message};

/// The USB side of the control channel.
pub trait ControlPipe {
    type Error: std::error::Error + Send + Sync + 'static;

    fn send(&mut self, message: &[u8]) -> Result<(), Self::Error>;

    /// Returns `None` when the device has no response queued.
    fn receive(&mut self) -> Result<Option<Vec<u8>>, Self::Error>;

    /// Returns early if the device signals that a response is available.
    fn wait_ready(&mut self, timeout: Duration) -> Result<(), Self::Error>;
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError<E: std::error::Error + 'static> {
    #[error("USB control transfer failed")]
    Pipe(#[from] E),
    #[error("malformed response to {what}")]
    Decode {
        what: &'static str,
        source: DecodeError,
    },
    #[error("{what} failed with RNDIS status {status:#010x}")]
    Status { what: &'static str, status: u32 },
    #[error("no response to {what} within {after:?}")]
    Timeout { what: &'static str, after: Duration },
    #[error("{what} returned {len} bytes, expected {expected}")]
    InfoLength {
        what: &'static str,
        len: usize,
        expected: usize,
    },
}

/// Something the device sent that does not answer the current request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Status(u32),
    KeepaliveAnswered(u32),
    /// A completion for a request that is no longer outstanding.
    Stale,
    Unknown(u32),
}

pub struct Session<P: ControlPipe> {
    pipe: P,
    next_id: u32,
    timeout: Duration,
    events: Vec<Event>,
}

type SessionResult<T, P> = std::result::Result<T, SessionError<<P as ControlPipe>::Error>>;

impl<P: ControlPipe> Session<P> {
    pub fn new(pipe: P) -> Self {
        Self {
            pipe,
            next_id: 1,
            timeout: Duration::from_millis(CONTROL_TIMEOUT_MS),
            events: Vec::new(),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Discards responses left over from an earlier session.
    pub fn drain(&mut self) -> SessionResult<usize, P> {
        const LIMIT: usize = 32;
        let mut count = 0;
        while count < LIMIT && self.pipe.receive()?.is_some() {
            count += 1;
        }
        Ok(count)
    }

    pub fn initialize(&mut self) -> SessionResult<InitComplete, P> {
        let id = self.id();
        let request = control::init(id, HOST_MAX_TRANSFER);
        self.transact("INITIALIZE", &request, |m| match m {
            Message::InitComplete {
                request_id,
                status,
                body,
            } if *request_id == id => Some((*status, *body)),
            _ => None,
        })
    }

    /// The address the device assigns to the host end of the link.
    pub fn host_mac(&mut self) -> SessionResult<[u8; MAC_LEN], P> {
        const WHAT: &str = "QUERY permanent address";
        let info = self.query(WHAT, OID_802_3_PERMANENT_ADDRESS, MAC_QUERY_INPUT_LEN)?;
        info.as_slice()
            .try_into()
            .map_err(|_| SessionError::InfoLength {
                what: WHAT,
                len: info.len(),
                expected: MAC_LEN,
            })
    }

    pub fn max_frame_size(&mut self) -> SessionResult<u32, P> {
        const WHAT: &str = "QUERY maximum frame size";
        let info = self.query(WHAT, OID_GEN_MAXIMUM_FRAME_SIZE, size_of::<u32>())?;
        let bytes = info
            .as_slice()
            .try_into()
            .map_err(|_| SessionError::InfoLength {
                what: WHAT,
                len: info.len(),
                expected: size_of::<u32>(),
            })?;
        Ok(u32::from_le_bytes(bytes))
    }

    pub fn set_packet_filter(&mut self, filter: u32) -> SessionResult<(), P> {
        let id = self.id();
        let request = control::set(id, OID_GEN_CURRENT_PACKET_FILTER, filter);
        self.transact("SET packet filter", &request, |m| match m {
            Message::SetComplete { request_id, status } if *request_id == id => Some((*status, ())),
            _ => None,
        })
    }

    pub fn keepalive(&mut self) -> SessionResult<(), P> {
        let id = self.id();
        let request = control::keepalive(id);
        self.transact("KEEPALIVE", &request, |m| match m {
            Message::KeepaliveComplete { request_id, status } if *request_id == id => {
                Some((*status, ()))
            }
            _ => None,
        })
    }

    /// Returns whether the packet filter has to be set again.
    pub fn reset(&mut self) -> SessionResult<bool, P> {
        self.transact("RESET", &control::reset(), |m| match m {
            Message::ResetComplete {
                status,
                addressing_reset,
            } => Some((*status, *addressing_reset)),
            _ => None,
        })
    }

    /// Reads and handles whatever the device has queued outside a request.
    pub fn service(&mut self) -> SessionResult<(), P> {
        const LIMIT: usize = 32;
        for _ in 0..LIMIT {
            let Some(bytes) = self.pipe.receive()? else {
                break;
            };
            self.unexpected("service", &bytes)?;
        }
        Ok(())
    }

    /// Resets the device after a failed exchange, and restores the packet filter if the device
    /// says it lost it. Tries twice, but not if the pipe itself is broken.
    pub fn recover(&mut self, filter: u32) -> SessionResult<(), P> {
        match self.reset_once(filter) {
            Err(SessionError::Pipe(e)) => Err(SessionError::Pipe(e)),
            Err(_) => self.reset_once(filter),
            Ok(()) => Ok(()),
        }
    }

    fn reset_once(&mut self, filter: u32) -> SessionResult<(), P> {
        self.drain()?;
        if self.reset()? {
            self.set_packet_filter(filter)?;
        }
        Ok(())
    }

    /// HALT has no response.
    ///
    /// Nothing calls this in normal operation: on a Galaxy S23 Ultra, a second HALT after the
    /// packet filter had been set left the link dead until the phone was replugged, while
    /// INITIALIZE without a preceding HALT kept working.
    pub fn halt(&mut self) -> SessionResult<(), P> {
        let id = self.id();
        Ok(self.pipe.send(&control::halt(id))?)
    }

    fn query(
        &mut self,
        what: &'static str,
        oid: u32,
        input_len: usize,
    ) -> SessionResult<Vec<u8>, P> {
        let id = self.id();
        let request = control::query(id, oid, input_len);
        self.transact(what, &request, |m| match m {
            Message::QueryComplete {
                request_id,
                status,
                info,
            } if *request_id == id => Some((*status, info.to_vec())),
            _ => None,
        })
    }

    fn transact<T>(
        &mut self,
        what: &'static str,
        request: &[u8],
        accept: impl Fn(&Message) -> Option<(u32, T)>,
    ) -> SessionResult<T, P> {
        self.pipe.send(request)?;
        let deadline = Instant::now() + self.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(SessionError::Timeout {
                    what,
                    after: self.timeout,
                });
            }
            self.pipe
                .wait_ready(remaining.min(Duration::from_millis(POLL_INTERVAL_MS)))?;
            while Instant::now() < deadline {
                let Some(bytes) = self.pipe.receive()? else {
                    break;
                };
                if let Ok(message) = Message::decode(&bytes)
                    && let Some((status, value)) = accept(&message)
                {
                    return if status == STATUS_SUCCESS {
                        Ok(value)
                    } else {
                        Err(SessionError::Status { what, status })
                    };
                }
                self.unexpected(what, &bytes)?;
            }
        }
    }

    fn unexpected(&mut self, what: &'static str, bytes: &[u8]) -> SessionResult<(), P> {
        match Message::decode(bytes) {
            Ok(message) => self.unsolicited(&message),
            Err(DecodeError::UnknownType(kind)) => {
                self.events.push(Event::Unknown(kind));
                Ok(())
            }
            Err(source) => Err(SessionError::Decode { what, source }),
        }
    }

    fn unsolicited(&mut self, message: &Message) -> SessionResult<(), P> {
        let event = match message {
            Message::Indicate { status } => Event::Status(*status),
            Message::Keepalive { request_id } => {
                self.pipe.send(&control::keepalive_complete(*request_id))?;
                Event::KeepaliveAnswered(*request_id)
            }
            _ => Event::Stale,
        };
        self.events.push(event);
        Ok(())
    }

    /// Linux treats a zero id as "no id", so it is skipped on wrap.
    fn id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        id
    }
}
