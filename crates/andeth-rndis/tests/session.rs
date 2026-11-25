//! Synthetic devices that follow the behaviour of Linux's `gadget/function/rndis.c`.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::time::Duration;

use andeth_rndis::consts::*;
use andeth_rndis::control::{self, DecodeError, Message};
use andeth_rndis::session::{ControlPipe, Event, Session, SessionError};

type Handler = Box<dyn FnMut(&[u8]) -> Vec<Vec<u8>>>;

struct Fake {
    sent: Vec<Vec<u8>>,
    queue: VecDeque<Vec<u8>>,
    handler: Handler,
}

impl Fake {
    fn new(handler: impl FnMut(&[u8]) -> Vec<Vec<u8>> + 'static) -> Self {
        Self {
            sent: Vec::new(),
            queue: VecDeque::new(),
            handler: Box::new(handler),
        }
    }
}

impl ControlPipe for &mut Fake {
    type Error = Infallible;

    fn send(&mut self, message: &[u8]) -> Result<(), Infallible> {
        self.sent.push(message.to_vec());
        let replies = (self.handler)(message);
        self.queue.extend(replies);
        Ok(())
    }

    fn receive(&mut self) -> Result<Option<Vec<u8>>, Infallible> {
        Ok(self.queue.pop_front())
    }

    fn wait_ready(&mut self, _: Duration) -> Result<(), Infallible> {
        std::thread::sleep(Duration::from_millis(1));
        Ok(())
    }
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn word(m: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(m[i * 4..i * 4 + 4].try_into().unwrap())
}

fn init_c(id: u32) -> Vec<u8> {
    words(&[0x8000_0002, 52, id, 0, 1, 0, 1, 0, 1, 1580, 0, 0, 0])
}

fn query_c(id: u32, info: &[u8]) -> Vec<u8> {
    let mut m = words(&[
        0x8000_0004,
        24 + info.len() as u32,
        id,
        0,
        info.len() as u32,
        16,
    ]);
    m.extend(info);
    m
}

#[test]
fn encoded_requests_have_the_documented_layout() {
    assert_eq!(control::init(7, 16384), words(&[2, 24, 7, 1, 0, 16384]));
    assert_eq!(control::halt(9), words(&[3, 12, 9]));
    assert_eq!(control::reset(), words(&[6, 12, 0]));
    assert_eq!(control::keepalive(4), words(&[8, 12, 4]));
    assert_eq!(
        control::keepalive_complete(4),
        words(&[0x8000_0008, 16, 4, 0])
    );
    assert_eq!(
        control::set(5, OID_GEN_CURRENT_PACKET_FILTER, 0x0b),
        words(&[5, 32, 5, 0x0001_010e, 4, 20, 0, 0x0b])
    );
    let q = control::query(3, OID_802_3_PERMANENT_ADDRESS, 48);
    assert_eq!(q.len(), 76);
    assert_eq!(q[..28], words(&[4, 76, 3, 0x0101_0101, 48, 20, 0]));
    assert!(q[28..].iter().all(|&b| b == 0));
}

#[test]
fn a_query_without_input_has_no_buffer_offset() {
    assert_eq!(
        control::query(1, OID_GEN_MAXIMUM_FRAME_SIZE, 0),
        words(&[4, 28, 1, 0x0001_0106, 0, 0, 0])
    );
}

#[test]
fn trailing_padding_is_ignored() {
    let mut m = init_c(1);
    m.resize(100, 0xaa);
    assert!(matches!(
        Message::decode(&m),
        Ok(Message::InitComplete { .. })
    ));
}

#[test]
fn bad_lengths_and_buffers_are_rejected() {
    assert_eq!(Message::decode(&[0; 4]), Err(DecodeError::TooShort(4)));
    let m = init_c(1);
    assert!(matches!(
        Message::decode(&m[..51]),
        Err(DecodeError::BadLength { .. })
    ));
    let mut short = init_c(1);
    short[4] = 48;
    assert!(matches!(
        Message::decode(&short),
        Err(DecodeError::BadLength { .. })
    ));
    for (len, offset) in [(6, 17), (7, 16), (6, u32::MAX), (u32::MAX, 16), (6, 0)] {
        let mut m = query_c(1, &[0; 6]);
        m[16..20].copy_from_slice(&u32::to_le_bytes(len));
        m[20..24].copy_from_slice(&u32::to_le_bytes(offset));
        assert!(
            matches!(Message::decode(&m), Err(DecodeError::BadInfoBuffer { .. })),
            "len {len} offset {offset}"
        );
    }
}

#[test]
fn every_truncation_is_an_error() {
    for m in [init_c(1), query_c(1, &[1, 2, 3, 4, 5, 6])] {
        for n in 0..m.len() {
            assert!(Message::decode(&m[..n]).is_err());
        }
    }
}

#[test]
fn handshake() {
    let mut fake = Fake::new(|m| {
        let id = word(m, 2);
        let oid = if m.len() >= 16 { word(m, 3) } else { 0 };
        match (word(m, 0), oid) {
            (2, _) => vec![init_c(id)],
            (4, 0x0101_0101) => vec![query_c(id, &[2, 0, 0, 0, 0, 1])],
            (4, 0x0001_0106) => vec![query_c(id, &1500u32.to_le_bytes())],
            (5, _) => vec![words(&[0x8000_0005, 16, id, 0])],
            _ => vec![],
        }
    });
    let mut s = Session::new(&mut fake);
    let init = s.initialize().unwrap();
    assert_eq!(
        (init.max_transfer_size, init.max_packets_per_message),
        (1580, 1)
    );
    assert_eq!(s.host_mac().unwrap(), [2, 0, 0, 0, 0, 1]);
    assert_eq!(s.max_frame_size().unwrap(), 1500);
    s.set_packet_filter(0x0b).unwrap();
    s.halt().unwrap();
    assert!(s.take_events().is_empty());
    let ids: Vec<u32> = fake.sent.iter().map(|m| word(m, 2)).collect();
    assert_eq!(ids, [1, 2, 3, 4, 5]);
}

#[test]
fn unsolicited_messages_are_handled_before_the_answer() {
    let mut fake = Fake::new(|m| match word(m, 0) {
        2 => vec![
            words(&[7, 20, 0x4001_000b, 0, 0]),
            words(&[8, 12, 77]),
            query_c(999, &[]),
            words(&[0x1234, 12, 0]),
            init_c(word(m, 2)),
        ],
        _ => vec![],
    });
    let mut s = Session::new(&mut fake);
    s.initialize().unwrap();
    assert_eq!(
        s.take_events(),
        [
            Event::Status(STATUS_MEDIA_CONNECT),
            Event::KeepaliveAnswered(77),
            Event::Stale,
            Event::Unknown(0x1234),
        ]
    );
    assert_eq!(fake.sent[1], words(&[0x8000_0008, 16, 77, 0]));
}

#[test]
fn reset_reports_lost_addressing() {
    let mut fake = Fake::new(|_| vec![words(&[0x8000_0006, 16, 0, 1])]);
    assert!(Session::new(&mut fake).reset().unwrap());
}

#[test]
fn failure_status_is_reported() {
    let mut fake = Fake::new(|m| vec![words(&[0x8000_0004, 24, word(m, 2), 0xc000_00bb, 0, 0])]);
    let error = Session::new(&mut fake).max_frame_size().unwrap_err();
    assert!(matches!(
        error,
        SessionError::Status {
            status: 0xc000_00bb,
            ..
        }
    ));
}

#[test]
fn silence_times_out() {
    let mut fake = Fake::new(|_| vec![]);
    let error = Session::new(&mut fake)
        .with_timeout(Duration::from_millis(20))
        .initialize()
        .unwrap_err();
    assert!(matches!(error, SessionError::Timeout { .. }));
}

#[test]
fn endless_unsolicited_messages_still_time_out() {
    struct Chatty(u32);
    impl ControlPipe for Chatty {
        type Error = Infallible;
        fn send(&mut self, _: &[u8]) -> Result<(), Infallible> {
            Ok(())
        }
        fn receive(&mut self) -> Result<Option<Vec<u8>>, Infallible> {
            std::thread::sleep(Duration::from_millis(1));
            Ok(Some(words(&[self.0, 20, 0x4001_000b, 0, 0])))
        }
        fn wait_ready(&mut self, _: Duration) -> Result<(), Infallible> {
            Ok(())
        }
    }
    for kind in [7, 0x1234] {
        let error = Session::new(Chatty(kind))
            .with_timeout(Duration::from_millis(30))
            .initialize()
            .unwrap_err();
        assert!(matches!(error, SessionError::Timeout { .. }));
    }
}

#[test]
fn drain_empties_the_queue() {
    let mut fake = Fake::new(|_| vec![]);
    fake.queue.extend([init_c(1), init_c(2)]);
    assert_eq!(Session::new(&mut fake).drain().unwrap(), 2);
}

#[test]
fn recovery_resets_and_restores_the_filter() {
    let mut fake = Fake::new(|m| match word(m, 0) {
        6 => vec![words(&[0x8000_0006, 16, 0, 1])],
        5 => vec![words(&[0x8000_0005, 16, word(m, 2), 0])],
        _ => vec![],
    });
    Session::new(&mut fake).recover(0x0b).unwrap();
    assert_eq!(word(&fake.sent[0], 0), 6);
    assert_eq!(word(&fake.sent[1], 7), 0x0b);
}

#[test]
fn recovery_leaves_the_filter_alone_if_the_device_kept_it() {
    let mut fake = Fake::new(|_| vec![words(&[0x8000_0006, 16, 0, 0])]);
    Session::new(&mut fake).recover(0x0b).unwrap();
    assert_eq!(fake.sent.len(), 1);
}

#[test]
fn recovery_gives_up_after_two_resets() {
    let mut fake = Fake::new(|_| vec![]);
    let error = Session::new(&mut fake)
        .with_timeout(Duration::from_millis(10))
        .recover(0x0b)
        .unwrap_err();
    assert!(matches!(error, SessionError::Timeout { what: "RESET", .. }));
    assert_eq!(fake.sent.len(), 2);
}
