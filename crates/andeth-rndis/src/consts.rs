//! RNDIS wire constants.
//!
//! Every constant names the upstream file and symbol it was read from. The commit each
//! file is pinned to is in `docs/SOURCES.md`, and `scripts/verify_sources.py` compares
//! the values below with the pinned files.

// Source: linux include/linux/rndis.h RNDIS_MAJOR_VERSION
pub const MAJOR_VERSION: u32 = 0x0000_0001;
// Source: linux include/linux/rndis.h RNDIS_MINOR_VERSION
pub const MINOR_VERSION: u32 = 0x0000_0000;

// Source: linux include/linux/rndis.h RNDIS_MSG_COMPLETION
pub const MSG_COMPLETION: u32 = 0x8000_0000;
// Source: linux include/linux/rndis.h RNDIS_MSG_PACKET
pub const MSG_PACKET: u32 = 0x0000_0001;
// Source: linux include/linux/rndis.h RNDIS_MSG_INIT
pub const MSG_INIT: u32 = 0x0000_0002;
// Source: linux include/linux/rndis.h RNDIS_MSG_HALT
pub const MSG_HALT: u32 = 0x0000_0003;
// Source: linux include/linux/rndis.h RNDIS_MSG_QUERY
pub const MSG_QUERY: u32 = 0x0000_0004;
// Source: linux include/linux/rndis.h RNDIS_MSG_SET
pub const MSG_SET: u32 = 0x0000_0005;
// Source: linux include/linux/rndis.h RNDIS_MSG_RESET
pub const MSG_RESET: u32 = 0x0000_0006;
// Source: linux include/linux/rndis.h RNDIS_MSG_INDICATE
pub const MSG_INDICATE: u32 = 0x0000_0007;
// Source: linux include/linux/rndis.h RNDIS_MSG_KEEPALIVE
pub const MSG_KEEPALIVE: u32 = 0x0000_0008;

// Source: linux include/linux/rndis.h RNDIS_STATUS_SUCCESS
pub const STATUS_SUCCESS: u32 = 0x0000_0000;
// Source: linux include/linux/rndis.h RNDIS_STATUS_MEDIA_CONNECT
pub const STATUS_MEDIA_CONNECT: u32 = 0x4001_000B;
// Source: linux include/linux/rndis.h RNDIS_STATUS_MEDIA_DISCONNECT
pub const STATUS_MEDIA_DISCONNECT: u32 = 0x4001_000C;

// Source: linux include/linux/rndis.h RNDIS_OID_GEN_MAXIMUM_FRAME_SIZE
pub const OID_GEN_MAXIMUM_FRAME_SIZE: u32 = 0x0001_0106;
// Source: linux include/linux/rndis.h RNDIS_OID_GEN_CURRENT_PACKET_FILTER
pub const OID_GEN_CURRENT_PACKET_FILTER: u32 = 0x0001_010E;
// Source: linux include/linux/rndis.h RNDIS_OID_802_3_PERMANENT_ADDRESS
pub const OID_802_3_PERMANENT_ADDRESS: u32 = 0x0101_0101;

// Source: linux include/linux/rndis.h RNDIS_PACKET_TYPE_DIRECTED
pub const PACKET_TYPE_DIRECTED: u32 = 0x0000_0001;
// Source: linux include/linux/rndis.h RNDIS_PACKET_TYPE_MULTICAST
pub const PACKET_TYPE_MULTICAST: u32 = 0x0000_0002;
// Source: linux include/linux/rndis.h RNDIS_PACKET_TYPE_BROADCAST
pub const PACKET_TYPE_BROADCAST: u32 = 0x0000_0008;

// Source: linux include/linux/usb/rndis_host.h rndis_msg_hdr.msg_type
pub const MESSAGE_TYPE: usize = 0;
// Source: linux include/linux/usb/rndis_host.h rndis_msg_hdr.msg_len
pub const MESSAGE_LENGTH: usize = 4;
// Source: linux include/linux/usb/rndis_host.h rndis_msg_hdr.request_id
pub const REQUEST_ID: usize = 8;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_init)
pub const INIT_LEN: usize = 24;
// Source: linux include/linux/usb/rndis_host.h rndis_init.major_version
pub const INIT_MAJOR: usize = 12;
// Source: linux include/linux/usb/rndis_host.h rndis_init.minor_version
pub const INIT_MINOR: usize = 16;
// Source: linux include/linux/usb/rndis_host.h rndis_init.max_transfer_size
pub const INIT_MAX_TRANSFER: usize = 20;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_init_c)
pub const INIT_C_LEN: usize = 52;
// Source: linux include/linux/usb/rndis_host.h rndis_init_c.status
pub const INIT_C_STATUS: usize = 12;
// Source: linux include/linux/usb/rndis_host.h rndis_init_c.major_version
pub const INIT_C_MAJOR: usize = 16;
// Source: linux include/linux/usb/rndis_host.h rndis_init_c.minor_version
pub const INIT_C_MINOR: usize = 20;
// Source: linux include/linux/usb/rndis_host.h rndis_init_c.device_flags
pub const INIT_C_DEVICE_FLAGS: usize = 24;
// Source: linux include/linux/usb/rndis_host.h rndis_init_c.medium
pub const INIT_C_MEDIUM: usize = 28;
// Source: linux include/linux/usb/rndis_host.h rndis_init_c.max_packets_per_message
pub const INIT_C_MAX_PACKETS: usize = 32;
// Source: linux include/linux/usb/rndis_host.h rndis_init_c.max_transfer_size
pub const INIT_C_MAX_TRANSFER: usize = 36;
// Source: linux include/linux/usb/rndis_host.h rndis_init_c.packet_alignment
pub const INIT_C_ALIGNMENT: usize = 40;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_query)
pub const QUERY_LEN: usize = 28;
// Source: linux include/linux/usb/rndis_host.h rndis_query.oid
pub const QUERY_OID: usize = 12;
// Source: linux include/linux/usb/rndis_host.h rndis_query.len
pub const QUERY_INFO_LEN: usize = 16;
// Source: linux include/linux/usb/rndis_host.h rndis_query.offset
pub const QUERY_INFO_OFFSET: usize = 20;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_query_c)
pub const QUERY_C_LEN: usize = 24;
// Source: linux include/linux/usb/rndis_host.h rndis_query_c.status
pub const QUERY_C_STATUS: usize = 12;
// Source: linux include/linux/usb/rndis_host.h rndis_query_c.len
pub const QUERY_C_INFO_LEN: usize = 16;
// Source: linux include/linux/usb/rndis_host.h rndis_query_c.offset
pub const QUERY_C_INFO_OFFSET: usize = 20;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_set)
pub const SET_LEN: usize = 28;
// Source: linux include/linux/usb/rndis_host.h rndis_set.oid
pub const SET_OID: usize = 12;
// Source: linux include/linux/usb/rndis_host.h rndis_set.len
pub const SET_INFO_LEN: usize = 16;
// Source: linux include/linux/usb/rndis_host.h rndis_set.offset
pub const SET_INFO_OFFSET: usize = 20;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_set_c)
pub const SET_C_LEN: usize = 16;
// Source: linux include/linux/usb/rndis_host.h rndis_set_c.status
pub const SET_C_STATUS: usize = 12;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_halt)
pub const HALT_LEN: usize = 12;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_reset)
pub const RESET_LEN: usize = 12;
// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_reset_c)
pub const RESET_C_LEN: usize = 16;
// Source: linux include/linux/usb/rndis_host.h rndis_reset_c.status
pub const RESET_C_STATUS: usize = 8;
// Source: linux include/linux/usb/rndis_host.h rndis_reset_c.addressing_lost
pub const RESET_C_ADDRESSING: usize = 12;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_keepalive)
pub const KEEPALIVE_LEN: usize = 12;
// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_keepalive_c)
pub const KEEPALIVE_C_LEN: usize = 16;
// Source: linux include/linux/usb/rndis_host.h rndis_keepalive_c.status
pub const KEEPALIVE_C_STATUS: usize = 12;

// Source: linux include/linux/usb/rndis_host.h rndis_indicate.diag_status
pub const INDICATE_LEN: usize = 20;
// Source: linux include/linux/usb/rndis_host.h rndis_indicate.status
pub const INDICATE_STATUS: usize = 8;

// Source: linux include/linux/usb/rndis_host.h CONTROL_BUFFER_SIZE
pub const CONTROL_BUFFER_SIZE: usize = 1025;
// Source: linux include/linux/usb/rndis_host.h RNDIS_CONTROL_TIMEOUT_MS
pub const CONTROL_TIMEOUT_MS: u64 = 5000;
// Source: linux drivers/net/usb/rndis_host.c text msleep(40)
pub const POLL_INTERVAL_MS: u64 = 40;
// Source: linux drivers/net/usb/rndis_host.c text 48, (void **) &bp, &reply_len
pub const MAC_QUERY_INPUT_LEN: usize = 48;
// Source: linux drivers/net/usb/rndis_host.c text dev->rx_urb_size = max_t(size_t, dev->rx_urb_size, 16 * 1024)
pub const HOST_MAX_TRANSFER: u32 = 16 * 1024;
// Source: linux include/uapi/linux/if_ether.h ETH_ALEN
pub const MAC_LEN: usize = 6;

// Source: linux include/linux/usb/rndis_host.h sizeof(rndis_data_hdr)
pub const DATA_HEADER_LEN: usize = 44;
// Source: linux include/linux/usb/rndis_host.h rndis_data_hdr.data_offset
pub const DATA_OFFSET: usize = 8;
// Source: linux include/linux/usb/rndis_host.h rndis_data_hdr.data_len
pub const DATA_LENGTH: usize = 12;

// Source: linux include/uapi/linux/if_ether.h ETH_HLEN
pub const ETHERNET_HEADER_LEN: usize = 14;
// Source: linux include/uapi/linux/if_ether.h ETH_P_IP
pub const ETHERTYPE_IPV4: u16 = 0x0800;
// Source: linux include/uapi/linux/if_ether.h ETH_P_ARP
pub const ETHERTYPE_ARP: u16 = 0x0806;
// Source: linux include/uapi/linux/if_ether.h ETH_P_IPV6
pub const ETHERTYPE_IPV6: u16 = 0x86DD;
