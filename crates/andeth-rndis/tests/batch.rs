use andeth_rndis::data::{Batch, BatchLimits, Packets};

const PHONE: BatchLimits = BatchLimits {
    max_transfer: 23700,
    max_packets: 15,
    alignment: 16,
    usb_packet: 1024,
};

fn batch(limits: BatchLimits) -> Batch {
    Batch::new(limits, Vec::with_capacity(limits.max_transfer))
}

#[test]
fn one_frame_has_the_documented_header() {
    let mut b = batch(PHONE);
    assert!(b.push(&[7; 60]));
    let t = b.finish();
    let header: Vec<u8> = [1u32, 104, 36, 60, 0, 0, 0, 0, 0, 0, 0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    assert_eq!(t[..44], header);
    assert_eq!(t[44..], [7; 60]);
}

#[test]
fn batches_round_trip_with_every_packet_aligned() {
    let mut b = batch(PHONE);
    let sizes = [60, 61, 1514, 14, 99];
    for (i, n) in sizes.iter().enumerate() {
        assert!(b.push(&vec![i as u8; *n]));
    }
    let t = b.finish();
    let frames: Vec<&[u8]> = Packets::new(&t).map(Result::unwrap).collect();
    assert_eq!(frames.len(), sizes.len());
    for (i, n) in sizes.iter().enumerate() {
        assert_eq!(frames[i], vec![i as u8; *n]);
        let at = frames[i].as_ptr() as usize - t.as_ptr() as usize - 44;
        assert_eq!(at % 16, 0);
    }
}

#[test]
fn the_packet_limit_is_respected() {
    let mut b = batch(PHONE);
    for _ in 0..15 {
        assert!(b.push(&[0; 60]));
    }
    assert!(!b.push(&[0; 60]));
    assert_eq!(Packets::new(&b.finish()).count(), 15);
}

#[test]
fn the_transfer_limit_is_respected_including_padding() {
    for max_transfer in 100..3000 {
        let limits = BatchLimits {
            max_transfer,
            ..PHONE
        };
        let mut b = batch(limits);
        while b.push(&[1; 60]) {}
        let t = b.finish();
        assert!(t.len() <= max_transfer);
        assert!(t.is_empty() || !t.len().is_multiple_of(1024));
    }
}

#[test]
fn exact_usb_multiples_gain_one_zero_byte() {
    let mut b = batch(PHONE);
    assert!(b.push(&[9; 1024 - 44]));
    let t = b.finish();
    assert_eq!((t.len(), t[1024]), (1025, 0));
    assert_eq!(Packets::new(&t).count(), 1);
}

#[test]
fn a_frame_larger_than_the_transfer_is_refused() {
    let mut b = batch(PHONE);
    assert!(!b.push(&vec![0; 23700]));
    assert!(b.is_empty());
}
