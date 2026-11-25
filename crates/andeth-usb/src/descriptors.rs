//! Parser for a raw configuration descriptor and everything that trails it.

use std::fmt;

use serde::Serialize;

use crate::consts::*;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("not a configuration descriptor")]
    NotConfiguration,
    #[error("descriptor set claims {claimed} bytes but only {available} are present")]
    Truncated { claimed: usize, available: usize },
    #[error("descriptor at offset {offset} has invalid bLength {len}")]
    BadLength { offset: usize, len: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ClassTriple {
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
}

impl ClassTriple {
    pub const fn new(class: u8, subclass: u8, protocol: u8) -> Self {
        Self {
            class,
            subclass,
            protocol,
        }
    }
}

impl fmt::Display for ClassTriple {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:02x}/{:02x}/{:02x}",
            self.class, self.subclass, self.protocol
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferKind {
    Control,
    Isochronous,
    Bulk,
    Interrupt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Endpoint {
    pub address: u8,
    pub kind: TransferKind,
    pub max_packet: u16,
    pub interval: u8,
    /// Present only when a SuperSpeed companion descriptor follows the endpoint.
    pub max_burst: Option<u8>,
}

impl Endpoint {
    pub fn is_in(&self) -> bool {
        self.address & ENDPOINT_DIR_MASK != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Union {
    pub master: u8,
    pub slaves: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AltSetting {
    pub interface: u8,
    pub alt: u8,
    pub class: ClassTriple,
    pub declared_endpoints: u8,
    pub endpoints: Vec<Endpoint>,
    pub unions: Vec<Union>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Association {
    pub first_interface: u8,
    pub interface_count: u8,
}

impl Association {
    pub fn contains(&self, interface: u8) -> bool {
        interface
            .checked_sub(self.first_interface)
            .is_some_and(|i| i < self.interface_count)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigTree {
    pub value: u8,
    pub declared_interfaces: u8,
    pub associations: Vec<Association>,
    pub alt_settings: Vec<AltSetting>,
}

impl ConfigTree {
    pub fn parse(bytes: &[u8]) -> Result<Self, ParseError> {
        if bytes.len() < CONFIG_LEN || bytes[1] != DT_CONFIG {
            return Err(ParseError::NotConfiguration);
        }
        let claimed = u16_at(bytes, CONFIG_TOTAL_LENGTH) as usize;
        if claimed > bytes.len() {
            return Err(ParseError::Truncated {
                claimed,
                available: bytes.len(),
            });
        }

        let mut tree = ConfigTree {
            value: bytes[CONFIG_VALUE],
            declared_interfaces: bytes[CONFIG_NUM_INTERFACES],
            associations: Vec::new(),
            alt_settings: Vec::new(),
        };
        let mut offset = checked_len(bytes, 0, claimed, CONFIG_LEN)?;
        while offset < claimed {
            let len = checked_len(bytes, offset, claimed, 2)?;
            tree.add(offset, &bytes[offset..offset + len])?;
            offset += len;
        }
        Ok(tree)
    }

    fn add(&mut self, offset: usize, d: &[u8]) -> Result<(), ParseError> {
        let need = |min: usize| {
            if d.len() < min {
                Err(ParseError::BadLength {
                    offset,
                    len: d.len(),
                })
            } else {
                Ok(())
            }
        };
        match d[1] {
            DT_INTERFACE => {
                need(INTERFACE_LEN)?;
                self.alt_settings.push(AltSetting {
                    interface: d[INTERFACE_NUMBER],
                    alt: d[INTERFACE_ALT],
                    class: ClassTriple::new(
                        d[INTERFACE_CLASS],
                        d[INTERFACE_SUBCLASS],
                        d[INTERFACE_PROTOCOL],
                    ),
                    declared_endpoints: d[INTERFACE_NUM_ENDPOINTS],
                    endpoints: Vec::new(),
                    unions: Vec::new(),
                });
            }
            DT_ENDPOINT => {
                need(ENDPOINT_LEN)?;
                if let Some(alt) = self.alt_settings.last_mut() {
                    alt.endpoints.push(Endpoint {
                        address: d[ENDPOINT_ADDRESS],
                        kind: transfer_kind(d[ENDPOINT_ATTRIBUTES]),
                        max_packet: u16_at(d, ENDPOINT_MAX_PACKET) & ENDPOINT_MAXP_MASK,
                        interval: d[ENDPOINT_INTERVAL],
                        max_burst: None,
                    });
                }
            }
            DT_SS_ENDPOINT_COMP => {
                need(SS_COMP_LEN)?;
                let endpoint = self
                    .alt_settings
                    .last_mut()
                    .and_then(|alt| alt.endpoints.last_mut());
                if let Some(endpoint) = endpoint {
                    endpoint.max_burst = Some(d[SS_COMP_MAX_BURST]);
                }
            }
            DT_INTERFACE_ASSOCIATION => {
                need(IAD_LEN)?;
                self.associations.push(Association {
                    first_interface: d[IAD_FIRST_INTERFACE],
                    interface_count: d[IAD_INTERFACE_COUNT],
                });
            }
            // Only communications-class functional descriptors use the CDC subtype codes.
            DT_CS_INTERFACE => {
                let Some(alt) = self.alt_settings.last_mut() else {
                    return Ok(());
                };
                let cdc = matches!(alt.class.class, CLASS_COMM | CLASS_WIRELESS | CLASS_MISC);
                if cdc && d.len() > UNION_SLAVE && d[CS_SUBTYPE] == CDC_UNION_TYPE {
                    alt.unions.push(Union {
                        master: d[UNION_MASTER],
                        slaves: d[UNION_SLAVE..].to_vec(),
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn checked_len(bytes: &[u8], offset: usize, end: usize, min: usize) -> Result<usize, ParseError> {
    let len = bytes[offset] as usize;
    if len < min || offset + len > end {
        return Err(ParseError::BadLength { offset, len });
    }
    Ok(len)
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn transfer_kind(attributes: u8) -> TransferKind {
    match attributes & ENDPOINT_XFERTYPE_MASK {
        ENDPOINT_XFER_ISOC => TransferKind::Isochronous,
        ENDPOINT_XFER_BULK => TransferKind::Bulk,
        ENDPOINT_XFER_INT => TransferKind::Interrupt,
        _ => TransferKind::Control,
    }
}
