//! The network adapters, and the metrics of their interfaces.

use std::io;
use std::net::Ipv4Addr;
use std::ptr::null_mut;

use pivot_links::{Candidate, Flow};
use windows_sys::Win32::Foundation::{
    ERROR_BUFFER_OVERFLOW, ERROR_FILE_NOT_FOUND, ERROR_NO_DATA, ERROR_NOT_FOUND, NO_ERROR,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, GetIfEntry2, GetIpForwardTable2,
    GetIpInterfaceEntry, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, IF_TYPE_WWANPP,
    IF_TYPE_WWANPP2, IP_ADAPTER_ADDRESSES_LH, InitializeIpInterfaceEntry, MIB_IF_ROW2,
    MIB_IPFORWARD_TABLE2, MIB_IPINTERFACE_ROW, SetIpInterfaceEntry,
};
use windows_sys::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
use windows_sys::Win32::Networking::WinSock::{
    ADDRESS_FAMILY, AF_INET, AF_INET6, SOCKADDR, SOCKADDR_IN,
};

use crate::order::{Family, Metric, Saved, System};
use crate::status::Medium;
use crate::store;

pub struct Adapter {
    /// The name is the one that Windows shows, such as `Wi-Fi`.
    pub candidate: Candidate,
    pub luid: u64,
    pub medium: Medium,
    /// In bits per second.
    pub link_speed: u64,
    /// Bytes since the adapter came up.
    pub received: u64,
    pub sent: u64,
}

impl Adapter {
    pub fn flow(&self) -> Flow {
        Flow {
            received: self.received,
            sent: self.sent,
        }
    }
}

/// Physical adapters that are up and have an IPv4 address and a gateway.
pub fn adapters() -> io::Result<Vec<Adapter>> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024;
    // u64 for the alignment that the records need.
    let mut buffer: Vec<u64> = Vec::new();
    let status = loop {
        buffer.resize((size as usize).div_ceil(8), 0);
        // SAFETY: the buffer is live and `size` bytes long.
        let status = unsafe {
            GetAdaptersAddresses(
                AF_INET.into(),
                flags,
                null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != ERROR_BUFFER_OVERFLOW {
            break status;
        }
    };
    match status {
        NO_ERROR => {}
        ERROR_NO_DATA => return Ok(Vec::new()),
        _ => return Err(error(status)),
    }
    let mut found = Vec::new();
    let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // SAFETY: the list was filled in above, lives in `buffer`, and each entry's pointers are
    // null or point into it.
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.Next;
        // SAFETY: as above.
        let (address, gateway) = unsafe {
            (
                entry
                    .FirstUnicastAddress
                    .as_ref()
                    .and_then(|a| ipv4(a.Address.lpSockaddr)),
                entry
                    .FirstGatewayAddress
                    .as_ref()
                    .and_then(|g| ipv4(g.Address.lpSockaddr)),
            )
        };
        let Some(address) = address.filter(|a| !a.is_link_local()) else {
            continue;
        };
        // SAFETY: both views of the union are plain data. The strings end with a zero.
        let (luid, index, name, description) = unsafe {
            (
                entry.Luid.Value,
                entry.Anonymous1.Anonymous.IfIndex,
                text(entry.FriendlyName),
                text(entry.Description),
            )
        };
        let known = matches!(
            entry.IfType,
            IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211 | IF_TYPE_WWANPP | IF_TYPE_WWANPP2
        );
        if gateway.is_none() || entry.OperStatus != IfOperStatusUp || !known {
            continue;
        }
        // A VPN's adapter may call itself Ethernet, but is no hardware. Neither is the one
        // that Hyper-V puts in place of the real adapter when it shares it.
        let Some(row) = interface(luid)? else {
            continue;
        };
        let is_hardware = row.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
        if !is_hardware && !description.starts_with("Hyper-V Virtual Ethernet Adapter") {
            continue;
        }
        let is_mobile = matches!(entry.IfType, IF_TYPE_WWANPP | IF_TYPE_WWANPP2);
        let is_wifi = entry.IfType == IF_TYPE_IEEE80211;
        found.push(Adapter {
            medium: Medium::of(is_wifi, is_mobile, &name, &description),
            candidate: Candidate {
                name,
                index,
                address,
            },
            luid,
            // What a phone on a cable gives is the speed of the cable, not of its radio.
            link_speed: row.ReceiveLinkSpeed,
            received: row.InOctets,
            sent: row.OutOctets,
        });
    }
    Ok(found)
}

/// # Safety
/// The pointer is null or points to a live address of the family it names.
unsafe fn ipv4(address: *const SOCKADDR) -> Option<Ipv4Addr> {
    // SAFETY: given by the caller.
    unsafe {
        if address.as_ref()?.sa_family != AF_INET {
            return None;
        }
        let raw = (*address.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr;
        Some(Ipv4Addr::from(raw.to_ne_bytes()))
    }
}

/// # Safety
/// The pointer is null or points to live text that ends with a zero.
unsafe fn text(start: *const u16) -> String {
    if start.is_null() {
        return String::new();
    }
    // SAFETY: given by the caller.
    unsafe {
        let len = (0..).take_while(|&i| *start.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(start, len))
    }
}

fn interface(luid: u64) -> io::Result<Option<MIB_IF_ROW2>> {
    // SAFETY: the row is plain data, for which all zeroes is a valid value.
    let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
    row.InterfaceLuid = NET_LUID_LH { Value: luid };
    // SAFETY: the row is live and names the interface.
    let status = unsafe { GetIfEntry2(&mut row) };
    match status {
        NO_ERROR => Ok(Some(row)),
        ERROR_FILE_NOT_FOUND | ERROR_NOT_FOUND => Ok(None),
        _ => Err(error(status)),
    }
}

fn error(status: u32) -> io::Error {
    io::Error::from_raw_os_error(status as i32)
}

fn family_number(family: Family) -> ADDRESS_FAMILY {
    match family {
        Family::V4 => AF_INET,
        Family::V6 => AF_INET6,
    }
}

/// The metrics that Windows uses now.
pub struct Windows;

impl Windows {
    fn row(luid: u64, family: Family) -> io::Result<Option<MIB_IPINTERFACE_ROW>> {
        // SAFETY: the row is plain data, for which all zeroes is a valid value, and is live
        // for both calls.
        let (row, status) = unsafe {
            let mut row: MIB_IPINTERFACE_ROW = std::mem::zeroed();
            InitializeIpInterfaceEntry(&mut row);
            row.Family = family_number(family);
            row.InterfaceLuid = NET_LUID_LH { Value: luid };
            let status = GetIpInterfaceEntry(&mut row);
            (row, status)
        };
        match status {
            NO_ERROR => Ok(Some(row)),
            ERROR_FILE_NOT_FOUND | ERROR_NOT_FOUND => Ok(None),
            _ => Err(error(status)),
        }
    }
}

impl System for Windows {
    fn metric(&self, luid: u64, family: Family) -> io::Result<Option<Metric>> {
        Ok(Self::row(luid, family)?.map(|row| Metric {
            automatic: row.UseAutomaticMetric,
            value: row.Metric,
        }))
    }

    fn set_metric(&mut self, luid: u64, family: Family, metric: Metric) -> io::Result<bool> {
        let Some(mut row) = Self::row(luid, family)? else {
            return Ok(false);
        };
        row.UseAutomaticMetric = metric.automatic;
        row.Metric = metric.value;
        if family == Family::V4 {
            // Windows fills this in for IPv4 too, and then refuses the row over it.
            row.SitePrefixLength = 0;
        }
        // SAFETY: the row is live and was filled in by Windows.
        let status = unsafe { SetIpInterfaceEntry(&mut row) };
        match status {
            NO_ERROR => Ok(true),
            ERROR_FILE_NOT_FOUND | ERROR_NOT_FOUND => Ok(false),
            _ => Err(error(status)),
        }
    }

    fn route_metric(&self, luid: u64, family: Family) -> io::Result<Option<u32>> {
        let mut table: *mut MIB_IPFORWARD_TABLE2 = null_mut();
        // SAFETY: the out-pointer is live.
        let status = unsafe { GetIpForwardTable2(family_number(family), &mut table) };
        match status {
            NO_ERROR => {}
            ERROR_FILE_NOT_FOUND | ERROR_NOT_FOUND => return Ok(None),
            _ => return Err(error(status)),
        }
        // SAFETY: the table is valid until it is freed, and holds the rows it says it does.
        unsafe {
            let count = (*table).NumEntries as usize;
            let rows = std::slice::from_raw_parts((&raw const (*table).Table).cast(), count);
            let lowest = rows
                .iter()
                .filter(
                    |row: &&windows_sys::Win32::NetworkManagement::IpHelper::MIB_IPFORWARD_ROW2| {
                        row.InterfaceLuid.Value == luid && row.DestinationPrefix.PrefixLength == 0
                    },
                )
                .map(|row| row.Metric)
                .min();
            FreeMibTable(table.cast());
            Ok(lowest)
        }
    }

    fn save(&mut self, saved: &[Saved]) -> io::Result<()> {
        store::write(saved)
    }
}
