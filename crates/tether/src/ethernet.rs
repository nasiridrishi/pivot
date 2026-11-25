use std::fmt;

use andeth_rndis::consts::{
    ETHERNET_HEADER_LEN, ETHERTYPE_ARP, ETHERTYPE_IPV4, ETHERTYPE_IPV6, MAC_LEN,
};

pub struct Mac<'a>(pub &'a [u8]);

impl fmt::Display for Mac<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            let separator = if i == 0 { "" } else { ":" };
            write!(f, "{separator}{b:02x}")?;
        }
        Ok(())
    }
}

/// `None` if the frame is too short for an Ethernet header.
pub fn summary(frame: &[u8]) -> Option<String> {
    let header = frame.get(..ETHERNET_HEADER_LEN)?;
    let (dst, rest) = header.split_at(MAC_LEN);
    let (src, kind) = rest.split_at(MAC_LEN);
    let kind = u16::from_be_bytes([kind[0], kind[1]]);
    let name = match kind {
        ETHERTYPE_IPV4 => "IPv4",
        ETHERTYPE_IPV6 => "IPv6",
        ETHERTYPE_ARP => "ARP",
        _ => "other",
    };
    Some(format!(
        "{name:<5} {kind:#06x}  {} > {}  {} bytes",
        Mac(src),
        Mac(dst),
        frame.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::summary;

    #[test]
    fn summarises_source_before_destination() {
        let mut frame = vec![0xff; 6];
        frame.extend([2, 0, 0, 0, 0, 1, 0x08, 0x06]);
        frame.resize(60, 0);
        assert_eq!(
            summary(&frame).unwrap(),
            "ARP   0x0806  02:00:00:00:00:01 > ff:ff:ff:ff:ff:ff  60 bytes"
        );
    }

    #[test]
    fn short_frames_have_no_summary() {
        assert_eq!(summary(&[0; 13]), None);
    }
}
