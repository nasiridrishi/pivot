//! Kernel interface numbers that the libc crate does not define for macOS.

// Source: sdk sys/sockio.h SIOCIFCREATE
pub const SIOCIFCREATE: u64 = 0xc020_6978;
// Source: sdk sys/sockio.h SIOCIFDESTROY
pub const SIOCIFDESTROY: u64 = 0x8020_6979;
// Source: sdk sys/sockio.h SIOCSDRVSPEC
pub const SIOCSDRVSPEC: u64 = 0x8028_697b;
// Source: sdk sys/sockio.h SIOCSIFLLADDR
pub const SIOCSIFLLADDR: u64 = 0x8020_693c;
// Source: sdk sys/sockio.h SIOCSIFMTU
pub const SIOCSIFMTU: u64 = 0x8020_6934;
// Source: sdk sys/sockio.h SIOCGIFFLAGS
pub const SIOCGIFFLAGS: u64 = 0xc020_6911;
// Source: sdk sys/sockio.h SIOCSIFFLAGS
pub const SIOCSIFFLAGS: u64 = 0x8020_6910;
// Source: sdk net/bpf.h BIOCSSEESENT
pub const BIOCSSEESENT: u64 = 0x8004_4277;
// Source: sdk net/bpf.h BPF_ALIGNMENT
pub const BPF_ALIGNMENT: usize = 4;
// Source: xnu bsd/net/if_fake_var.h IF_FAKE_S_CMD_SET_PEER
pub const IF_FAKE_S_CMD_SET_PEER: u64 = 1;
// Source: sdk sys/sockio.h SIOCGDRVSPEC
pub const SIOCGDRVSPEC: u64 = 0xc028_697b;
// Source: xnu bsd/net/if_fake_var.h IF_FAKE_G_CMD_GET_PEER
pub const IF_FAKE_G_CMD_GET_PEER: u64 = 1;
