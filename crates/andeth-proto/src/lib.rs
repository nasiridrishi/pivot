//! What `tetherd` and `tether-helper` say to each other.
//!
//! Requests have a fixed size and carry no strings. The helper chooses interface names, and
//! the only values it takes from a caller are a MAC address, an MTU, one of a few choices and
//! the unit number of a built-in interface, all checked by `Request::decode`.

pub mod fd;
pub mod frames;

pub const SOCKET_PATH: &str = "/var/run/andeth/helper.sock";
pub const VERSION: u8 = 1;
pub const REQUEST_LEN: usize = 16;
pub const REPLY_LEN: usize = 64;
pub const NAME_LEN: usize = 16;
/// The smallest MTU IPv6 allows, and the largest an Ethernet link has.
pub const MTU_RANGE: std::ops::RangeInclusive<u16> = 1280..=1500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Hello,
    Create {
        mac: [u8; 6],
        mtu: u16,
    },
    LinkState {
        up: bool,
    },
    /// Applies to the current link, and ends with it.
    Route(Routing),
    /// Puts the interface `en` plus this unit ahead of the others, or no interface. It lasts
    /// until the next `Prefer` or the end of the connection.
    Prefer(Option<u8>),
    Status,
    Destroy,
}

/// When macOS should send default traffic over the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Routing {
    /// Only if nothing that macOS ranks higher is up.
    Automatic,
    Always,
    /// Only what asks for this interface.
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadRequest {
    Version,
    Operation,
    Mac,
    Mtu,
    Padding,
}

const HELLO: u8 = 1;
const CREATE: u8 = 2;
const LINK_STATE: u8 = 3;
const STATUS: u8 = 4;
const DESTROY: u8 = 5;
const ROUTE: u8 = 6;
const PREFER: u8 = 7;

impl Request {
    pub fn encode(&self) -> [u8; REQUEST_LEN] {
        let mut b = [0; REQUEST_LEN];
        b[0] = VERSION;
        match self {
            Request::Hello => b[1] = HELLO,
            Request::Create { mac, mtu } => {
                b[1] = CREATE;
                b[2..4].copy_from_slice(&mtu.to_le_bytes());
                b[4..10].copy_from_slice(mac);
            }
            Request::LinkState { up } => {
                b[1] = LINK_STATE;
                b[2] = u8::from(*up);
            }
            Request::Route(routing) => {
                b[1] = ROUTE;
                b[2] = match routing {
                    Routing::Automatic => 0,
                    Routing::Always => 1,
                    Routing::Never => 2,
                };
            }
            Request::Prefer(unit) => {
                b[1] = PREFER;
                b[2] = u8::from(unit.is_some());
                b[3] = unit.unwrap_or(0);
            }
            Request::Status => b[1] = STATUS,
            Request::Destroy => b[1] = DESTROY,
        }
        b
    }

    pub fn decode(b: &[u8; REQUEST_LEN]) -> Result<Self, BadRequest> {
        if b[0] != VERSION {
            return Err(BadRequest::Version);
        }
        let request = match b[1] {
            HELLO => Request::Hello,
            CREATE => {
                let mtu = u16::from_le_bytes([b[2], b[3]]);
                let mac: [u8; 6] = b[4..10].try_into().expect("six bytes");
                let multicast = mac[0] & 1 != 0;
                if multicast || mac == [0; 6] {
                    return Err(BadRequest::Mac);
                }
                if !MTU_RANGE.contains(&mtu) {
                    return Err(BadRequest::Mtu);
                }
                Request::Create { mac, mtu }
            }
            LINK_STATE if b[2] <= 1 => Request::LinkState { up: b[2] == 1 },
            ROUTE if b[2] == 0 => Request::Route(Routing::Automatic),
            ROUTE if b[2] == 1 => Request::Route(Routing::Always),
            ROUTE if b[2] == 2 => Request::Route(Routing::Never),
            PREFER if b[2] == 0 => Request::Prefer(None),
            PREFER if b[2] == 1 => Request::Prefer(Some(b[3])),
            STATUS => Request::Status,
            DESTROY => Request::Destroy,
            _ => return Err(BadRequest::Operation),
        };
        if request.encode() != *b {
            return Err(BadRequest::Padding);
        }
        Ok(request)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    BadRequest,
    /// The operation does not apply in the helper's current state.
    WrongState,
    /// A system call failed with this errno.
    System(i32),
    /// The system's DHCP client would not take the interface.
    Dhcp,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    pub to_host: u64,
    pub from_host: u64,
    pub dropped: u64,
}

/// A `Create` reply that reports `Done` is accompanied by the relay socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub outcome: Outcome,
    /// Empty when no link exists.
    pub interface: String,
    pub counters: Counters,
}

impl Reply {
    pub fn encode(&self) -> [u8; REPLY_LEN] {
        let mut b = [0; REPLY_LEN];
        let (code, errno) = match self.outcome {
            Outcome::Done => (0, 0),
            Outcome::BadRequest => (1, 0),
            Outcome::WrongState => (2, 0),
            Outcome::System(errno) => (3, errno),
            Outcome::Dhcp => (4, 0),
        };
        b[0] = VERSION;
        b[1] = code;
        b[4..8].copy_from_slice(&errno.to_le_bytes());
        let name = self.interface.as_bytes();
        let len = name.len().min(NAME_LEN - 1);
        b[8..8 + len].copy_from_slice(&name[..len]);
        for (i, n) in [
            self.counters.to_host,
            self.counters.from_host,
            self.counters.dropped,
        ]
        .iter()
        .enumerate()
        {
            b[24 + i * 8..32 + i * 8].copy_from_slice(&n.to_le_bytes());
        }
        b
    }

    /// `None` if the bytes are not a reply of this version.
    pub fn decode(b: &[u8; REPLY_LEN]) -> Option<Self> {
        if b[0] != VERSION {
            return None;
        }
        let errno = i32::from_le_bytes(b[4..8].try_into().ok()?);
        let outcome = match b[1] {
            0 => Outcome::Done,
            1 => Outcome::BadRequest,
            2 => Outcome::WrongState,
            3 => Outcome::System(errno),
            4 => Outcome::Dhcp,
            _ => return None,
        };
        let name = &b[8..8 + NAME_LEN];
        let end = name.iter().position(|&c| c == 0)?;
        let interface = std::str::from_utf8(&name[..end]).ok()?.to_owned();
        if !interface.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        let word = |i: usize| -> Option<u64> {
            Some(u64::from_le_bytes(
                b[24 + i * 8..32 + i * 8].try_into().ok()?,
            ))
        };
        Some(Reply {
            outcome,
            interface,
            counters: Counters {
                to_host: word(0)?,
                from_host: word(1)?,
                dropped: word(2)?,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

    #[test]
    fn requests_round_trip() {
        for r in [
            Request::Hello,
            Request::Create {
                mac: MAC,
                mtu: 1500,
            },
            Request::LinkState { up: true },
            Request::LinkState { up: false },
            Request::Route(Routing::Automatic),
            Request::Route(Routing::Always),
            Request::Route(Routing::Never),
            Request::Prefer(None),
            Request::Prefer(Some(0)),
            Request::Prefer(Some(255)),
            Request::Status,
            Request::Destroy,
        ] {
            assert_eq!(Request::decode(&r.encode()), Ok(r));
        }
    }

    #[test]
    fn out_of_range_values_are_refused() {
        let bad = |mac, mtu| Request::decode(&Request::Create { mac, mtu }.encode());
        assert_eq!(bad([1, 0, 0, 0, 0, 1], 1500), Err(BadRequest::Mac));
        assert_eq!(bad([0; 6], 1500), Err(BadRequest::Mac));
        assert_eq!(bad(MAC, 1279), Err(BadRequest::Mtu));
        assert_eq!(bad(MAC, 1501), Err(BadRequest::Mtu));
    }

    #[test]
    fn anything_unrecognised_is_refused() {
        assert_eq!(Request::decode(&[0; 16]), Err(BadRequest::Version));
        let mut b = [0; 16];
        b[0] = VERSION;
        for op in (0..=255).filter(|op| !(1..=7).contains(op)) {
            b[1] = op;
            assert_eq!(Request::decode(&b), Err(BadRequest::Operation));
        }
        let mut b = Request::Destroy.encode();
        b[15] = 1;
        assert_eq!(Request::decode(&b), Err(BadRequest::Padding));
        let mut b = Request::LinkState { up: true }.encode();
        b[2] = 2;
        assert_eq!(Request::decode(&b), Err(BadRequest::Operation));
        let mut b = Request::Route(Routing::Never).encode();
        b[2] = 3;
        assert_eq!(Request::decode(&b), Err(BadRequest::Operation));
        let mut b = Request::Prefer(None).encode();
        b[3] = 1;
        assert_eq!(Request::decode(&b), Err(BadRequest::Padding));
        let mut b = Request::Prefer(Some(1)).encode();
        b[2] = 2;
        assert_eq!(Request::decode(&b), Err(BadRequest::Operation));
    }

    #[test]
    fn replies_round_trip() {
        for outcome in [
            Outcome::Done,
            Outcome::BadRequest,
            Outcome::WrongState,
            Outcome::System(13),
            Outcome::Dhcp,
        ] {
            let r = Reply {
                outcome,
                interface: "feth12".into(),
                counters: Counters {
                    to_host: 1,
                    from_host: u64::MAX,
                    dropped: 3,
                },
            };
            assert_eq!(Reply::decode(&r.encode()), Some(r));
        }
    }

    #[test]
    fn a_reply_name_that_is_not_an_interface_name_is_refused() {
        let mut b = Reply {
            outcome: Outcome::Done,
            interface: "feth0".into(),
            counters: Counters::default(),
        }
        .encode();
        b[8] = b'/';
        assert_eq!(Reply::decode(&b), None);
    }
}
