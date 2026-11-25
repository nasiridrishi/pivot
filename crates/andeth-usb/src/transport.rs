//! Claims an RNDIS function and carries its control channel.

use std::time::Duration;

use andeth_rndis::consts::{CONTROL_BUFFER_SIZE, CONTROL_TIMEOUT_MS, REQUEST_ID};
use andeth_rndis::session::ControlPipe;
use nusb::transfer::{
    Buffer, Bulk, Completion, ControlIn, ControlOut, ControlType, In, Interrupt, Out, Recipient,
    TransferError,
};
use nusb::{Device, Endpoint, Interface, MaybeFuture};
use tracing::{debug, trace, warn};

use crate::consts::{GET_ENCAPSULATED_RESPONSE, SEND_ENCAPSULATED_COMMAND};
use crate::matcher::RndisFunction;

const TIMEOUT: Duration = Duration::from_millis(CONTROL_TIMEOUT_MS);

#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    #[error("could not claim {role} interface {number}")]
    Claim {
        role: &'static str,
        number: u8,
        source: nusb::Error,
    },
    #[error("could not select alternate setting {alt} of the data interface")]
    AltSetting { alt: u8, source: nusb::Error },
    #[error("could not open bulk endpoint {address:#04x}")]
    Bulk { address: u8, source: nusb::Error },
    #[error("could not open notification endpoint {address:#04x}")]
    Notify { address: u8, source: nusb::Error },
}

/// Both interfaces stay claimed for as long as this lives.
pub struct ClaimedFunction {
    pub control: UsbControl,
    pub data: Interface,
}

pub fn claim(device: &Device, function: &RndisFunction) -> Result<ClaimedFunction, ClaimError> {
    let take = |role, number| {
        device
            .claim_interface(number)
            .wait()
            .map_err(|source| ClaimError::Claim {
                role,
                number,
                source,
            })
            .inspect(|_| debug!(role, number, "claimed interface"))
    };
    let control = take("control", function.control_interface)?;
    let data = take("data", function.data_interface)?;
    if function.data_alt != 0 {
        data.set_alt_setting(function.data_alt)
            .wait()
            .map_err(|source| ClaimError::AltSetting {
                alt: function.data_alt,
                source,
            })?;
    }
    let notify = match &function.notify {
        Some(e) => {
            let endpoint = control
                .endpoint::<Interrupt, In>(e.address)
                .map_err(|source| ClaimError::Notify {
                    address: e.address,
                    source,
                })?;
            Some(Notify { endpoint })
        }
        None => None,
    };
    Ok(ClaimedFunction {
        control: UsbControl {
            interface: control,
            notify,
        },
        data,
    })
}

struct Notify {
    endpoint: Endpoint<Interrupt, In>,
}

impl Notify {
    /// The payload is not checked: Linux's gadget sends two little-endian words here and not
    /// a CDC notification header (`f_rndis.c`, `rndis_response_available`).
    fn wait(&mut self, timeout: Duration) -> Result<(), TransferError> {
        if self.endpoint.pending() == 0 {
            let len = self.endpoint.max_packet_size();
            self.endpoint.submit(Buffer::new(len));
        }
        match self.endpoint.wait_next_complete(timeout) {
            None => Ok(()),
            Some(c) => {
                trace!(bytes = c.actual_len, status = ?c.status, "notification");
                c.status
            }
        }
    }
}

pub struct UsbControl {
    interface: Interface,
    notify: Option<Notify>,
}

impl ControlPipe for UsbControl {
    type Error = TransferError;

    fn send(&mut self, message: &[u8]) -> Result<(), TransferError> {
        trace!(bytes = message.len(), "send encapsulated command");
        self.interface
            .control_out(
                ControlOut {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: SEND_ENCAPSULATED_COMMAND,
                    value: 0,
                    index: self.interface.interface_number().into(),
                    data: message,
                },
                TIMEOUT,
            )
            .wait()
    }

    /// Linux's gadget stalls when its response queue is empty (`f_rndis.c`, `rndis_setup`),
    /// so a stall here is not an error.
    fn receive(&mut self) -> Result<Option<Vec<u8>>, TransferError> {
        let result = self
            .interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: GET_ENCAPSULATED_RESPONSE,
                    value: 0,
                    index: self.interface.interface_number().into(),
                    length: CONTROL_BUFFER_SIZE as u16,
                },
                TIMEOUT,
            )
            .wait();
        match result {
            Ok(bytes) if bytes.len() >= REQUEST_ID => {
                trace!(bytes = bytes.len(), "encapsulated response");
                Ok(Some(bytes))
            }
            Ok(bytes) => {
                trace!(bytes = bytes.len(), "no response queued");
                Ok(None)
            }
            Err(TransferError::Stall) => {
                trace!("no response queued (stall)");
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    fn wait_ready(&mut self, timeout: Duration) -> Result<(), TransferError> {
        let Some(notify) = &mut self.notify else {
            std::thread::sleep(timeout);
            return Ok(());
        };
        match notify.wait(timeout) {
            Ok(()) => Ok(()),
            Err(TransferError::Disconnected) => Err(TransferError::Disconnected),
            Err(e) => {
                warn!(error = %e, "notification endpoint failed, polling instead");
                self.notify = None;
                Ok(())
            }
        }
    }
}

/// Keeps a fixed set of bulk IN transfers queued and reuses their buffers.
pub struct BulkReader {
    endpoint: Endpoint<Bulk, In>,
}

impl BulkReader {
    pub fn start(
        data: &Interface,
        address: u8,
        transfers: usize,
        transfer_len: usize,
    ) -> Result<Self, ClaimError> {
        let mut endpoint = data
            .endpoint::<Bulk, In>(address)
            .map_err(|source| ClaimError::Bulk { address, source })?;
        let len = transfer_len.next_multiple_of(endpoint.max_packet_size());
        for _ in 0..transfers {
            endpoint.submit(Buffer::new(len));
        }
        Ok(Self { endpoint })
    }

    /// Hands one finished transfer to `consume` and queues its buffer again. Returns `None`
    /// on timeout.
    pub fn next<T>(
        &mut self,
        timeout: Duration,
        consume: impl FnOnce(&[u8]) -> T,
    ) -> Result<Option<T>, TransferError> {
        let Some(Completion {
            mut buffer, status, ..
        }) = self.endpoint.wait_next_complete(timeout)
        else {
            return Ok(None);
        };
        status?;
        let value = consume(&buffer);
        buffer.clear();
        self.endpoint.submit(buffer);
        Ok(Some(value))
    }
}

/// Reuses a fixed set of bulk OUT buffers.
pub struct BulkWriter {
    endpoint: Endpoint<Bulk, Out>,
    idle: Vec<Vec<u8>>,
}

impl BulkWriter {
    pub fn start(
        data: &Interface,
        address: u8,
        buffers: usize,
        buffer_len: usize,
    ) -> Result<Self, ClaimError> {
        let endpoint = data
            .endpoint::<Bulk, Out>(address)
            .map_err(|source| ClaimError::Bulk { address, source })?;
        let idle = (0..buffers)
            .map(|_| Vec::with_capacity(buffer_len))
            .collect();
        Ok(Self { endpoint, idle })
    }

    pub fn max_packet_size(&self) -> usize {
        self.endpoint.max_packet_size()
    }

    /// Returns `None` if every buffer is still in flight after `timeout`.
    pub fn buffer(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, TransferError> {
        while self.endpoint.pending() > 0 {
            let wait = if self.idle.is_empty() {
                timeout
            } else {
                Duration::ZERO
            };
            let Some(done) = self.endpoint.wait_next_complete(wait) else {
                break;
            };
            self.idle.push(done.buffer.into_vec());
            done.status?;
        }
        Ok(self.idle.pop())
    }

    pub fn submit(&mut self, transfer: Vec<u8>) {
        self.endpoint.submit(Buffer::from(transfer));
    }

    /// Returns an unused buffer to the set.
    pub fn release(&mut self, buffer: Vec<u8>) {
        self.idle.push(buffer);
    }
}
