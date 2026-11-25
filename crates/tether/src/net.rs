//! What macOS says about an interface, read from its own tools.

use std::process::Command;

use serde::Serialize;

/// What macOS shows most processes in place of an address.
const MASKED_MAC: &str = "02:00:00:00:00:00";

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Interface {
    pub name: String,
    pub up: bool,
    pub running: bool,
    pub mtu: Option<u32>,
    pub mac: Option<String>,
    pub peer: Option<String>,
    pub link_active: bool,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub counters: Option<InterfaceCounters>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct InterfaceCounters {
    pub rx_packets: u64,
    pub rx_errors: u64,
    pub rx_bytes: u64,
    pub tx_packets: u64,
    pub tx_errors: u64,
    pub tx_bytes: u64,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Lease {
    pub address: String,
    pub server: Option<String>,
    pub subnet_mask: Option<String>,
    pub router: Option<String>,
    pub dns: Vec<String>,
    pub lease_seconds: Option<u64>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Route {
    pub interface: Option<String>,
    pub gateway: Option<String>,
}

pub fn interface_names() -> Vec<String> {
    output("/sbin/ifconfig", &["-l"])
        .map(|s| s.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

pub fn interface(name: &str) -> Option<Interface> {
    let mut i = parse_ifconfig(&output("/sbin/ifconfig", &[name])?)?;
    i.counters = output("/usr/sbin/netstat", &["-ibn", "-I", name]).and_then(|s| parse_netstat(&s));
    Some(i)
}

pub fn lease(name: &str) -> Option<Lease> {
    parse_packet(&output("/usr/sbin/ipconfig", &["getpacket", name])?)
}

pub fn default_route() -> Option<Route> {
    output("/sbin/route", &["-n", "get", "default"]).map(|s| parse_route(&s))
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(program).args(args).output().ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn parse_ifconfig(text: &str) -> Option<Interface> {
    let mut lines = text.lines();
    let (name, rest) = lines.next()?.split_once(": flags=")?;
    let flags = rest.split_once('<')?.1.split_once('>')?.0;
    let has = |f: &str| flags.split(',').any(|x| x == f);
    let mut i = Interface {
        name: name.to_owned(),
        up: has("UP"),
        running: has("RUNNING"),
        mtu: rest
            .split_once("mtu ")
            .and_then(|(_, m)| m.split_whitespace().next()?.parse().ok()),
        ..Interface::default()
    };
    for line in lines {
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some("ether"), Some(mac)) if mac != MASKED_MAC => i.mac = Some(mac.to_owned()),
            (Some("peer:"), Some(peer)) => i.peer = Some(peer.to_owned()),
            (Some("inet"), Some(a)) => i.ipv4.push(a.to_owned()),
            (Some("inet6"), Some(a)) => i.ipv6.push(a.to_owned()),
            (Some("status:"), Some(s)) => i.link_active = s == "active",
            _ => {}
        }
    }
    Some(i)
}

/// The row for the link itself ends in seven numbers; the columns before them vary.
fn parse_netstat(text: &str) -> Option<InterfaceCounters> {
    let row = text.lines().find(|l| l.contains("<Link#"))?;
    let words: Vec<&str> = row.split_whitespace().collect();
    let tail: Vec<u64> = words
        .get(words.len().checked_sub(7)?..)?
        .iter()
        .map(|w| w.parse().ok())
        .collect::<Option<_>>()?;
    Some(InterfaceCounters {
        rx_packets: tail[0],
        rx_errors: tail[1],
        rx_bytes: tail[2],
        tx_packets: tail[3],
        tx_errors: tail[4],
        tx_bytes: tail[5],
    })
}

fn parse_packet(text: &str) -> Option<Lease> {
    let mut lease = Lease::default();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("yiaddr = ") {
            lease.address = v.trim().to_owned();
        }
        let Some((key, value)) = line.split_once(": ") else {
            continue;
        };
        let value = value.trim();
        let list = || -> Vec<String> {
            value
                .trim_matches(['{', '}'])
                .split(", ")
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        };
        match key.split(' ').next() {
            Some("server_identifier") => lease.server = Some(value.to_owned()),
            Some("subnet_mask") => lease.subnet_mask = Some(value.to_owned()),
            Some("router") => lease.router = list().into_iter().next(),
            Some("domain_name_server") => lease.dns = list(),
            Some("lease_time") => {
                lease.lease_seconds = u64::from_str_radix(value.trim_start_matches("0x"), 16).ok();
            }
            _ => {}
        }
    }
    (!lease.address.is_empty()).then_some(lease)
}

fn parse_route(text: &str) -> Route {
    let find = |key: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(key))
            .map(|v| v.trim().to_owned())
    };
    Route {
        interface: find("interface:"),
        gateway: find("gateway:"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ifconfig() {
        let text = "feth0: flags=8843<UP,BROADCAST,RUNNING,SIMPLEX,MULTICAST> mtu 1500\n\
                    \toptions=8<VLAN_HWTAGGING>\n\
                    \tether 02:00:00:00:00:01\n\
                    \tinet 192.0.2.32 netmask 0xffffff00 broadcast 192.0.2.255\n\
                    \tpeer: feth1\n\
                    \tmedia: autoselect (10Gbase-T <full-duplex>)\n\
                    \tstatus: active\n";
        assert_eq!(
            parse_ifconfig(text),
            Some(Interface {
                name: "feth0".into(),
                up: true,
                running: true,
                mtu: Some(1500),
                mac: Some("02:00:00:00:00:01".into()),
                peer: Some("feth1".into()),
                link_active: true,
                ipv4: vec!["192.0.2.32".into()],
                ..Interface::default()
            })
        );
        let masked = text.replace("02:00:00:00:00:01", MASKED_MAC);
        assert_eq!(parse_ifconfig(&masked).unwrap().mac, None);
        assert_eq!(parse_ifconfig("nonsense"), None);
    }

    #[test]
    fn netstat() {
        let text = "Name Mtu Network Address Ipkts Ierrs Ibytes Opkts Oerrs Obytes Coll\n\
                    feth0 1500 <Link#54> 02:00:00:00:00:01 9 0 1598 1 0 342 0\n\
                    feth0 1500 192.0.2 192.0.2.32 9 - 1598 1 - 342 -\n";
        assert_eq!(
            parse_netstat(text),
            Some(InterfaceCounters {
                rx_packets: 9,
                rx_bytes: 1598,
                tx_packets: 1,
                tx_bytes: 342,
                ..InterfaceCounters::default()
            })
        );
        assert_eq!(parse_netstat(""), None);
    }

    #[test]
    fn dhcp_packet() {
        let text = "op = BOOTREPLY\nyiaddr = 192.0.2.32\noptions:\n\
                    server_identifier (ip): 192.0.2.22\n\
                    lease_time (uint32): 0xe0f\n\
                    subnet_mask (ip): 255.255.255.0\n\
                    router (ip_mult): {192.0.2.22}\n\
                    domain_name_server (ip_mult): {192.0.2.22, 192.0.2.23}\n\
                    end (none): \n";
        assert_eq!(
            parse_packet(text),
            Some(Lease {
                address: "192.0.2.32".into(),
                server: Some("192.0.2.22".into()),
                subnet_mask: Some("255.255.255.0".into()),
                router: Some("192.0.2.22".into()),
                dns: vec!["192.0.2.22".into(), "192.0.2.23".into()],
                lease_seconds: Some(3599),
            })
        );
        assert_eq!(parse_packet(""), None);
    }

    #[test]
    fn route() {
        let text = "   route to: default\n    gateway: 192.0.2.1\n  interface: en0\n";
        assert_eq!(
            parse_route(text),
            Route {
                interface: Some("en0".into()),
                gateway: Some("192.0.2.1".into()),
            }
        );
    }
}
