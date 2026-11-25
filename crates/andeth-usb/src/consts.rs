//! USB descriptor constants and field offsets.
//!
//! A `struct.field` source means the value is that field's byte offset in the struct.
//! A `products` source means the value appears in the driver's device match table, which
//! gives it as a literal rather than a named symbol.

// Source: linux include/uapi/linux/usb/ch9.h USB_DT_CONFIG
pub const DT_CONFIG: u8 = 0x02;
// Source: linux include/uapi/linux/usb/ch9.h USB_DT_INTERFACE
pub const DT_INTERFACE: u8 = 0x04;
// Source: linux include/uapi/linux/usb/ch9.h USB_DT_ENDPOINT
pub const DT_ENDPOINT: u8 = 0x05;
// Source: linux include/uapi/linux/usb/ch9.h USB_DT_INTERFACE_ASSOCIATION
pub const DT_INTERFACE_ASSOCIATION: u8 = 0x0b;
// Source: linux include/uapi/linux/usb/ch9.h USB_DT_CS_INTERFACE
pub const DT_CS_INTERFACE: u8 = 0x24;
// Source: linux include/uapi/linux/usb/ch9.h USB_DT_SS_ENDPOINT_COMP
pub const DT_SS_ENDPOINT_COMP: u8 = 0x30;

// Source: linux include/uapi/linux/usb/ch9.h USB_DT_CONFIG_SIZE
pub const CONFIG_LEN: usize = 9;
// Source: linux include/uapi/linux/usb/ch9.h usb_config_descriptor.wTotalLength
pub const CONFIG_TOTAL_LENGTH: usize = 2;
// Source: linux include/uapi/linux/usb/ch9.h usb_config_descriptor.bNumInterfaces
pub const CONFIG_NUM_INTERFACES: usize = 4;
// Source: linux include/uapi/linux/usb/ch9.h usb_config_descriptor.bConfigurationValue
pub const CONFIG_VALUE: usize = 5;

// Source: linux include/uapi/linux/usb/ch9.h USB_DT_INTERFACE_SIZE
pub const INTERFACE_LEN: usize = 9;
// Source: linux include/uapi/linux/usb/ch9.h usb_interface_descriptor.bInterfaceNumber
pub const INTERFACE_NUMBER: usize = 2;
// Source: linux include/uapi/linux/usb/ch9.h usb_interface_descriptor.bAlternateSetting
pub const INTERFACE_ALT: usize = 3;
// Source: linux include/uapi/linux/usb/ch9.h usb_interface_descriptor.bNumEndpoints
pub const INTERFACE_NUM_ENDPOINTS: usize = 4;
// Source: linux include/uapi/linux/usb/ch9.h usb_interface_descriptor.bInterfaceClass
pub const INTERFACE_CLASS: usize = 5;
// Source: linux include/uapi/linux/usb/ch9.h usb_interface_descriptor.bInterfaceSubClass
pub const INTERFACE_SUBCLASS: usize = 6;
// Source: linux include/uapi/linux/usb/ch9.h usb_interface_descriptor.bInterfaceProtocol
pub const INTERFACE_PROTOCOL: usize = 7;

// Source: linux include/uapi/linux/usb/ch9.h USB_DT_ENDPOINT_SIZE
pub const ENDPOINT_LEN: usize = 7;
// Source: linux include/uapi/linux/usb/ch9.h usb_endpoint_descriptor.bEndpointAddress
pub const ENDPOINT_ADDRESS: usize = 2;
// Source: linux include/uapi/linux/usb/ch9.h usb_endpoint_descriptor.bmAttributes
pub const ENDPOINT_ATTRIBUTES: usize = 3;
// Source: linux include/uapi/linux/usb/ch9.h usb_endpoint_descriptor.wMaxPacketSize
pub const ENDPOINT_MAX_PACKET: usize = 4;
// Source: linux include/uapi/linux/usb/ch9.h usb_endpoint_descriptor.bInterval
pub const ENDPOINT_INTERVAL: usize = 6;
// Source: linux include/uapi/linux/usb/ch9.h USB_ENDPOINT_DIR_MASK
pub const ENDPOINT_DIR_MASK: u8 = 0x80;
// Source: linux include/uapi/linux/usb/ch9.h USB_ENDPOINT_XFERTYPE_MASK
pub const ENDPOINT_XFERTYPE_MASK: u8 = 0x03;
// Source: linux include/uapi/linux/usb/ch9.h USB_ENDPOINT_XFER_ISOC
pub const ENDPOINT_XFER_ISOC: u8 = 1;
// Source: linux include/uapi/linux/usb/ch9.h USB_ENDPOINT_XFER_BULK
pub const ENDPOINT_XFER_BULK: u8 = 2;
// Source: linux include/uapi/linux/usb/ch9.h USB_ENDPOINT_XFER_INT
pub const ENDPOINT_XFER_INT: u8 = 3;
// Source: linux include/uapi/linux/usb/ch9.h USB_ENDPOINT_MAXP_MASK
pub const ENDPOINT_MAXP_MASK: u16 = 0x07ff;

// Source: linux include/uapi/linux/usb/ch9.h USB_DT_SS_EP_COMP_SIZE
pub const SS_COMP_LEN: usize = 6;
// Source: linux include/uapi/linux/usb/ch9.h usb_ss_ep_comp_descriptor.bMaxBurst
pub const SS_COMP_MAX_BURST: usize = 2;

// Source: linux include/uapi/linux/usb/ch9.h USB_DT_INTERFACE_ASSOCIATION_SIZE
pub const IAD_LEN: usize = 8;
// Source: linux include/uapi/linux/usb/ch9.h usb_interface_assoc_descriptor.bFirstInterface
pub const IAD_FIRST_INTERFACE: usize = 2;
// Source: linux include/uapi/linux/usb/ch9.h usb_interface_assoc_descriptor.bInterfaceCount
pub const IAD_INTERFACE_COUNT: usize = 3;

// Source: linux include/uapi/linux/usb/cdc.h USB_CDC_UNION_TYPE
pub const CDC_UNION_TYPE: u8 = 0x06;
// Source: linux include/uapi/linux/usb/cdc.h usb_cdc_union_desc.bDescriptorSubType
pub const CS_SUBTYPE: usize = 2;
// Source: linux include/uapi/linux/usb/cdc.h usb_cdc_union_desc.bMasterInterface0
pub const UNION_MASTER: usize = 3;
// Source: linux include/uapi/linux/usb/cdc.h usb_cdc_union_desc.bSlaveInterface0
pub const UNION_SLAVE: usize = 4;

// Source: linux include/uapi/linux/usb/ch9.h USB_CLASS_COMM
pub const CLASS_COMM: u8 = 0x02;
// Source: linux include/uapi/linux/usb/ch9.h USB_CLASS_CDC_DATA
pub const CLASS_CDC_DATA: u8 = 0x0a;
// Source: linux include/uapi/linux/usb/ch9.h USB_CLASS_WIRELESS_CONTROLLER
pub const CLASS_WIRELESS: u8 = 0xe0;
// Source: linux include/uapi/linux/usb/ch9.h USB_CLASS_MISC
pub const CLASS_MISC: u8 = 0xef;

// Source: linux drivers/net/usb/rndis_host.c products USB_INTERFACE_INFO(USB_CLASS_WIRELESS_CONTROLLER, 1, 3)
pub const WIRELESS_RNDIS: (u8, u8) = (0x01, 0x03);
// Source: linux drivers/net/usb/rndis_host.c products USB_INTERFACE_INFO(USB_CLASS_COMM, 2 /* ACM */, 0x0ff)
pub const COMM_RNDIS: (u8, u8) = (0x02, 0xff);
// Source: linux drivers/net/usb/rndis_host.c products USB_INTERFACE_INFO(USB_CLASS_MISC, 1, 1)
pub const MISC_ACTIVESYNC: (u8, u8) = (0x01, 0x01);
// Source: linux drivers/net/usb/rndis_host.c products USB_INTERFACE_INFO(USB_CLASS_MISC, 4, 1)
pub const MISC_RNDIS: (u8, u8) = (0x04, 0x01);

// Source: linux include/uapi/linux/usb/cdc.h USB_CDC_SEND_ENCAPSULATED_COMMAND
pub const SEND_ENCAPSULATED_COMMAND: u8 = 0x00;
// Source: linux include/uapi/linux/usb/cdc.h USB_CDC_GET_ENCAPSULATED_RESPONSE
pub const GET_ENCAPSULATED_RESPONSE: u8 = 0x01;
