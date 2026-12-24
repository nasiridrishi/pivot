//! What the service and those who ask it say to each other: one line of JSON each way.

use pivot_links::{LinkReport, Recommendation};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Status,
    /// Whether to keep choosing the steadiest connection.
    SetAutomatic(bool),
    /// Whether to also leave a connection that is too slow, for which Pivot downloads a little
    /// now and then.
    SetCheckSpeed(bool),
    /// A connection's name, or nothing to leave the choice to Windows.
    SwitchTo(Option<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Medium {
    Cable,
    Wifi,
    Phone,
}

impl Medium {
    /// `is_wifi` and `is_mobile` are what Windows says of the adapter. An adapter that Hyper-V
    /// shares, and a phone on a cable, both say that they are Ethernet.
    pub fn of(is_wifi: bool, is_mobile: bool, name: &str, description: &str) -> Self {
        let name = name.to_lowercase();
        let described = |part| description.contains(part);
        if is_mobile || described("Remote NDIS") || described("Apple Mobile Device") {
            Self::Phone
        } else if is_wifi || name.contains("wi-fi") || name.contains("wifi") {
            Self::Wifi
        } else {
            Self::Cable
        }
    }
}

/// Without the wrapping that Hyper-V puts around the name of a connection it shares.
pub fn title(name: &str) -> &str {
    name.strip_prefix("vEthernet (")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or(name)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub report: LinkReport,
    pub title: String,
    pub medium: Medium,
    pub address: String,
    /// Bits per second that the cable or the radio runs at.
    pub link_speed: u64,
    /// Bytes since the adapter came up.
    pub received: u64,
    pub sent: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    /// Seconds since the Unix epoch.
    pub at: u64,
    pub to: String,
    pub automatic: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub automatic: bool,
    pub check_speed: bool,
    /// The connection that Pivot keeps first.
    pub chosen: Option<String>,
    pub connections: Vec<Connection>,
    /// When the connections were measured, in milliseconds of a clock that never goes back.
    pub measured: u64,
    pub recommendation: Option<Recommendation>,
    /// Why the last switch did not work.
    pub problem: Option<String>,
    /// The newest last.
    pub switches: Vec<Switch>,
}

impl Status {
    pub fn in_use(&self) -> Option<&Connection> {
        self.connections.iter().find(|c| c.report.primary)
    }

    /// Those that answer, and the one in use even when it does not, since that is then why
    /// nothing loads.
    pub fn shown(&self) -> impl Iterator<Item = &Connection> {
        let wanted = |c: &&Connection| c.report.alive || c.report.primary;
        self.connections.iter().filter(wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_connection_runs_over() {
        let realtek = "Realtek Gaming 2.5GbE Family Controller";
        assert_eq!(Medium::of(false, false, "Ethernet", realtek), Medium::Cable);
        assert_eq!(Medium::of(true, false, "WLAN", "RZ608"), Medium::Wifi);
        let shared = "Hyper-V Virtual Ethernet Adapter #3";
        let name = "vEthernet (VM Wifi switch)";
        assert_eq!(Medium::of(false, false, name, shared), Medium::Wifi);
        let tethered = "Remote NDIS based Internet Sharing Device";
        assert_eq!(
            Medium::of(false, false, "Ethernet 3", tethered),
            Medium::Phone
        );
    }

    #[test]
    fn hyper_v_names_are_unwrapped() {
        assert_eq!(title("vEthernet (VM Lan Switch)"), "VM Lan Switch");
        assert_eq!(title("Ethernet 2"), "Ethernet 2");
    }
}
