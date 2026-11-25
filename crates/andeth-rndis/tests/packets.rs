//! Synthetic transfers.

use andeth_rndis::data::{PacketError, Packets};

fn packet(frame: &[u8], extra_offset: usize, pad: usize) -> Vec<u8> {
    let total = 44 + extra_offset + frame.len() + pad;
    let mut m: Vec<u8> = [
        1,
        total as u32,
        36 + extra_offset as u32,
        frame.len() as u32,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ]
    .iter()
    .flat_map(|v: &u32| v.to_le_bytes())
    .collect();
    m.resize(44 + extra_offset, 0);
    m.extend(frame);
    m.resize(total, 0);
    m
}

fn frames(transfer: &[u8]) -> Result<Vec<Vec<u8>>, PacketError> {
    Packets::new(transfer)
        .map(|r| r.map(<[u8]>::to_vec))
        .collect()
}

#[test]
fn one_packet() {
    assert_eq!(frames(&packet(&[7; 60], 0, 0)).unwrap(), [vec![7; 60]]);
}

#[test]
fn several_packets_with_padding_and_out_of_band_gaps() {
    let transfer = [
        packet(&[1; 61], 0, 3),
        packet(&[2; 60], 16, 4),
        packet(&[3; 1514], 0, 0),
    ]
    .concat();
    assert_eq!(
        frames(&transfer).unwrap(),
        [vec![1; 61], vec![2; 60], vec![3; 1514]]
    );
}

#[test]
fn trailing_padding_is_not_a_packet() {
    for pad in [1, 7, 43, 44, 100] {
        let mut transfer = packet(&[9; 60], 0, 0);
        transfer.resize(transfer.len() + pad, 0);
        assert_eq!(frames(&transfer).unwrap().len(), 1, "pad {pad}");
    }
}

#[test]
fn an_empty_transfer_has_no_packets() {
    assert!(frames(&[]).unwrap().is_empty());
}

#[test]
fn an_empty_frame_is_yielded() {
    assert_eq!(frames(&packet(&[], 0, 0)).unwrap(), [Vec::<u8>::new()]);
}

#[test]
fn runts_are_errors() {
    assert_eq!(frames(&[1, 0, 0]), Err(PacketError::Runt(3)));
}

#[test]
fn a_wrong_type_is_an_error_and_ends_iteration() {
    let mut transfer = [packet(&[1; 60], 0, 0), packet(&[2; 60], 0, 0)].concat();
    transfer[104] = 9;
    let mut packets = Packets::new(&transfer);
    assert!(packets.next().unwrap().is_ok());
    assert_eq!(
        packets.next(),
        Some(Err(PacketError::NotPacket { at: 104, kind: 9 }))
    );
    assert_eq!(packets.next(), None);
}

#[test]
fn bad_lengths_are_errors() {
    for claimed in [0u32, 43, 105, u32::MAX] {
        let mut m = packet(&[1; 60], 0, 0);
        m[4..8].copy_from_slice(&claimed.to_le_bytes());
        assert!(matches!(frames(&m), Err(PacketError::BadLength { .. })));
    }
}

#[test]
fn data_outside_the_packet_is_an_error() {
    for (offset, len) in [(37u32, 60u32), (36, 61), (0, 60), (u32::MAX, u32::MAX)] {
        let mut m = packet(&[1; 60], 0, 0);
        m[8..12].copy_from_slice(&offset.to_le_bytes());
        m[12..16].copy_from_slice(&len.to_le_bytes());
        assert!(matches!(frames(&m), Err(PacketError::BadData { .. })));
    }
}

#[test]
fn corrupted_headers_never_panic() {
    let good = [packet(&[1; 60], 0, 0), packet(&[2; 60], 8, 4)].concat();
    for i in 0..good.len() {
        for value in [0x00, 0x01, 0x7f, 0xff] {
            let mut m = good.clone();
            m[i] = value;
            let _ = frames(&m);
        }
    }
    for n in 0..good.len() {
        let _ = frames(&good[..n]);
    }
}
