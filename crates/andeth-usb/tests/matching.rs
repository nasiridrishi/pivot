//! Everything here except the Samsung fixture is a synthetic descriptor.

use andeth_usb::descriptors::{ConfigTree, ParseError, TransferKind};
use andeth_usb::matcher::{MatchReport, ResolvedBy, RndisFunction, find_functions};

const SAMSUNG: &[u8] = include_bytes!("fixtures/samsung_04e8_6863_config.bin");

const WIRELESS: [u8; 3] = [0xe0, 0x01, 0x03];
const ACM_VENDOR: [u8; 3] = [0x02, 0x02, 0xff];
const DATA: [u8; 3] = [0x0a, 0x00, 0x00];

fn config(parts: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = parts.concat();
    let total = (9 + body.len()) as u16;
    let interfaces = parts.iter().filter(|p| p[1] == 0x04 && p[3] == 0).count() as u8;
    let mut out = vec![9, 0x02];
    out.extend(total.to_le_bytes());
    out.extend([interfaces, 1, 0, 0x80, 50]);
    out.extend(body);
    out
}

fn interface(number: u8, alt: u8, endpoints: u8, class: [u8; 3]) -> Vec<u8> {
    vec![
        9, 0x04, number, alt, endpoints, class[0], class[1], class[2], 0,
    ]
}

fn endpoint(address: u8, attributes: u8, max_packet: u16) -> Vec<u8> {
    let [lo, hi] = max_packet.to_le_bytes();
    vec![7, 0x05, address, attributes, lo, hi, 4]
}

fn union(master: u8, slave: u8) -> Vec<u8> {
    vec![5, 0x24, 0x06, master, slave]
}

fn iad(first: u8, count: u8) -> Vec<u8> {
    vec![8, 0x0b, first, count, 0xe0, 1, 3, 0]
}

fn notify() -> Vec<u8> {
    endpoint(0x82, 3, 8)
}

fn bulk_pair() -> [Vec<u8>; 2] {
    [endpoint(0x81, 2, 512), endpoint(0x01, 2, 512)]
}

fn run(parts: &[Vec<u8>]) -> MatchReport {
    find_functions(&ConfigTree::parse(&config(parts)).unwrap())
}

fn only(report: MatchReport) -> RndisFunction {
    assert!(report.rejected.is_empty(), "{:?}", report.rejected);
    assert_eq!(report.functions.len(), 1);
    report.functions.into_iter().next().unwrap()
}

#[test]
fn samsung_s23_ultra_capture() {
    let tree = ConfigTree::parse(SAMSUNG).unwrap();
    assert_eq!((tree.value, tree.declared_interfaces), (1, 2));
    let f = only(find_functions(&tree));
    assert_eq!(
        (f.control_interface, f.data_interface, f.data_alt),
        (0, 1, 0)
    );
    assert_eq!(f.resolved_by, ResolvedBy::Union);
    let n = f.notify.unwrap();
    assert_eq!(
        (n.address, n.kind, n.max_packet),
        (0x82, TransferKind::Interrupt, 8)
    );
    assert_eq!(
        (f.bulk_in.address, f.bulk_in.max_packet, f.bulk_in.max_burst),
        (0x81, 1024, Some(6))
    );
    assert_eq!(
        (
            f.bulk_out.address,
            f.bulk_out.max_packet,
            f.bulk_out.max_burst
        ),
        (0x01, 1024, Some(6))
    );
}

#[test]
fn acm_vendor_variant_with_union() {
    let [i, o] = bulk_pair();
    let f = only(run(&[
        interface(0, 0, 1, ACM_VENDOR),
        union(0, 1),
        notify(),
        interface(1, 0, 2, DATA),
        i,
        o,
    ]));
    assert_eq!(f.resolved_by, ResolvedBy::Union);
}

#[test]
fn iad_resolves_a_non_adjacent_data_interface() {
    let [i, o] = bulk_pair();
    let f = only(run(&[
        iad(0, 3),
        interface(0, 0, 1, WIRELESS),
        notify(),
        interface(1, 0, 0, [0xff, 0, 0]),
        interface(2, 0, 2, DATA),
        i,
        o,
    ]));
    assert_eq!((f.data_interface, f.resolved_by), (2, ResolvedBy::Iad));
}

#[test]
fn adjacency_is_the_last_resort() {
    let [i, o] = bulk_pair();
    let f = only(run(&[
        interface(3, 0, 1, WIRELESS),
        notify(),
        interface(4, 0, 2, DATA),
        i,
        o,
    ]));
    assert_eq!((f.data_interface, f.resolved_by), (4, ResolvedBy::Adjacent));
}

#[test]
fn union_naming_a_non_data_interface_falls_through() {
    let [i, o] = bulk_pair();
    let f = only(run(&[
        interface(0, 0, 1, WIRELESS),
        union(0, 9),
        notify(),
        interface(1, 0, 2, DATA),
        i,
        o,
    ]));
    assert_eq!(f.resolved_by, ResolvedBy::Adjacent);
}

#[test]
fn unrelated_interfaces_are_ignored() {
    let [i, o] = bulk_pair();
    let f = only(run(&[
        interface(0, 0, 3, [0xff, 0xff, 0]),
        endpoint(0x83, 2, 512),
        endpoint(0x03, 2, 512),
        endpoint(0x84, 3, 28),
        iad(1, 2),
        interface(1, 0, 1, WIRELESS),
        union(1, 2),
        notify(),
        interface(2, 0, 2, DATA),
        i,
        o,
        interface(3, 0, 2, [0xff, 0x42, 0x01]),
        endpoint(0x85, 2, 512),
        endpoint(0x05, 2, 512),
    ]));
    assert_eq!((f.control_interface, f.data_interface), (1, 2));
}

#[test]
fn plain_cdc_acm_modem_does_not_match() {
    let [i, o] = bulk_pair();
    let report = run(&[
        interface(0, 0, 1, [0x02, 0x02, 0x01]),
        union(0, 1),
        notify(),
        interface(1, 0, 2, DATA),
        i,
        o,
    ]);
    assert_eq!(report, MatchReport::default());
}

#[test]
fn data_endpoints_on_a_later_alt_setting() {
    let [i, o] = bulk_pair();
    let f = only(run(&[
        interface(0, 0, 1, WIRELESS),
        union(0, 1),
        notify(),
        interface(1, 0, 0, DATA),
        interface(1, 1, 2, DATA),
        i,
        o,
    ]));
    assert_eq!(f.data_alt, 1);
}

#[test]
fn missing_interrupt_endpoint_means_poll_only() {
    let [i, o] = bulk_pair();
    let f = only(run(&[
        interface(0, 0, 0, WIRELESS),
        union(0, 1),
        interface(1, 0, 2, DATA),
        i,
        o,
    ]));
    assert_eq!(f.notify, None);
}

#[test]
fn two_bulk_in_endpoints_are_rejected() {
    let [i, o] = bulk_pair();
    let report = run(&[
        interface(0, 0, 1, WIRELESS),
        union(0, 1),
        notify(),
        interface(1, 0, 3, DATA),
        i,
        o,
        endpoint(0x83, 2, 512),
    ]);
    assert!(report.functions.is_empty());
    assert!(report.rejected[0].reason.contains("no alt setting"));
}

#[test]
fn no_data_interface_is_rejected() {
    let report = run(&[interface(0, 0, 1, WIRELESS), notify()]);
    assert!(report.functions.is_empty());
    assert!(report.rejected[0].reason.contains("no CDC data interface"));
}

#[test]
fn unsupported_variants_are_reported() {
    for class in [[0xef, 0x04, 0x01], [0xef, 0x01, 0x01]] {
        let report = run(&[interface(0, 0, 0, class)]);
        assert!(report.functions.is_empty());
        assert!(report.rejected[0].reason.contains("not supported"));
    }
}

#[test]
fn zero_length_descriptor_is_an_error() {
    let mut bytes = config(&[interface(0, 0, 0, WIRELESS)]);
    bytes[9] = 0;
    assert_eq!(
        ConfigTree::parse(&bytes),
        Err(ParseError::BadLength { offset: 9, len: 0 })
    );
}

#[test]
fn descriptor_overrunning_the_set_is_an_error() {
    let mut bytes = config(&[interface(0, 0, 0, WIRELESS)]);
    bytes[9] = 40;
    assert_eq!(
        ConfigTree::parse(&bytes),
        Err(ParseError::BadLength { offset: 9, len: 40 })
    );
}

#[test]
fn short_interface_descriptor_is_an_error() {
    let bytes = config(&[vec![4, 0x04, 0, 0]]);
    assert_eq!(
        ConfigTree::parse(&bytes),
        Err(ParseError::BadLength { offset: 9, len: 4 })
    );
}

#[test]
fn every_truncation_of_the_capture_fails_without_panicking() {
    for n in 0..SAMSUNG.len() {
        assert!(ConfigTree::parse(&SAMSUNG[..n]).is_err(), "length {n}");
    }
}

#[test]
fn every_single_byte_corruption_is_handled_without_panicking() {
    for i in 0..SAMSUNG.len() {
        for value in [0x00, 0x01, 0x7f, 0xff] {
            let mut bytes = SAMSUNG.to_vec();
            bytes[i] = value;
            if let Ok(tree) = ConfigTree::parse(&bytes) {
                find_functions(&tree);
            }
        }
    }
}
