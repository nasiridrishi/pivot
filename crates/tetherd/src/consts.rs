//! Protocol numbers that the libc crate does not define for macOS.

// Source: sdk netinet/ip_icmp.h ICMP_ECHO
pub const ICMP_ECHO: u8 = 8;
// Source: sdk netinet/ip_icmp.h ICMP_ECHOREPLY
pub const ICMP_ECHOREPLY: u8 = 0;
// Source: sdk netinet/ip_icmp.h ICMP_MINLEN
pub const ICMP_MINLEN: usize = 8;
