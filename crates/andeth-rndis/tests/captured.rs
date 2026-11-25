//! Messages captured from a Galaxy S23 Ultra. See `fixtures/README.md`.

use andeth_rndis::consts::*;
use andeth_rndis::control::{self, InitComplete, Message};
use andeth_rndis::data::Packets;

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("fixtures/", $name, ".bin")).as_slice()
    };
}

#[test]
fn requests_encode_to_the_bytes_the_phone_accepted() {
    assert_eq!(
        control::init(1, HOST_MAX_TRANSFER),
        fixture!("init_request")
    );
    assert_eq!(
        control::query(2, OID_802_3_PERMANENT_ADDRESS, MAC_QUERY_INPUT_LEN),
        fixture!("mac_request")
    );
    assert_eq!(
        control::query(3, OID_GEN_MAXIMUM_FRAME_SIZE, 4),
        fixture!("frame_request")
    );
    assert_eq!(control::keepalive(4), fixture!("keepalive_request"));
    assert_eq!(control::reset(), fixture!("reset_request"));
    assert_eq!(control::halt(5), fixture!("halt_request"));
}

#[test]
fn initialize_completion() {
    assert_eq!(
        Message::decode(fixture!("init_complete")),
        Ok(Message::InitComplete {
            request_id: 1,
            status: STATUS_SUCCESS,
            body: InitComplete {
                major: 1,
                minor: 0,
                device_flags: 1,
                medium: 0,
                max_packets_per_message: 15,
                max_transfer_size: 23700,
                packet_alignment: 4,
            },
        })
    );
}

#[test]
fn query_completions() {
    assert_eq!(
        Message::decode(fixture!("mac_complete")),
        Ok(Message::QueryComplete {
            request_id: 2,
            status: STATUS_SUCCESS,
            info: &[2, 0, 0, 0, 0, 1],
        })
    );
    assert_eq!(
        Message::decode(fixture!("frame_complete")),
        Ok(Message::QueryComplete {
            request_id: 3,
            status: STATUS_SUCCESS,
            info: &1500u32.to_le_bytes(),
        })
    );
}

#[test]
fn keepalive_and_reset_completions() {
    assert_eq!(
        Message::decode(fixture!("keepalive_complete")),
        Ok(Message::KeepaliveComplete {
            request_id: 4,
            status: STATUS_SUCCESS,
        })
    );
    assert_eq!(
        Message::decode(fixture!("reset_complete")),
        Ok(Message::ResetComplete {
            status: STATUS_SUCCESS,
            addressing_reset: true,
        })
    );
}

#[test]
fn every_truncation_of_every_response_is_an_error() {
    for m in [
        fixture!("init_complete"),
        fixture!("mac_complete"),
        fixture!("frame_complete"),
        fixture!("keepalive_complete"),
        fixture!("reset_complete"),
    ] {
        for n in 0..m.len() {
            assert!(Message::decode(&m[..n]).is_err(), "length {n}");
        }
    }
}

#[test]
fn set_filter_round_trip() {
    let filter = PACKET_TYPE_DIRECTED | PACKET_TYPE_MULTICAST | PACKET_TYPE_BROADCAST;
    assert_eq!(
        control::set(2, OID_GEN_CURRENT_PACKET_FILTER, filter),
        fixture!("set_filter_request")
    );
    assert_eq!(
        Message::decode(fixture!("set_filter_complete")),
        Ok(Message::SetComplete {
            request_id: 2,
            status: STATUS_SUCCESS,
        })
    );
}

#[test]
fn batched_and_single_transfers() {
    for (transfer, count) in [(fixture!("bulk_batched"), 3), (fixture!("bulk_single"), 1)] {
        let frames: Vec<&[u8]> = Packets::new(transfer).map(Result::unwrap).collect();
        assert_eq!(frames.len(), count);
        for frame in frames {
            assert_eq!(frame.len(), 150);
            assert_eq!(frame[..6], [0x33, 0x33, 0, 0, 0, 0x16]);
            assert_eq!(frame[12..14], ETHERTYPE_IPV6.to_be_bytes());
        }
    }
}
