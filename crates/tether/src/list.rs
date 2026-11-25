use std::process::ExitCode;
use std::time::Duration;

use andeth_usb::descriptors::{ClassTriple, ConfigTree, Endpoint, TransferKind};
use andeth_usb::matcher::{ControlClass, MatchReport, classify, find_functions};
use anyhow::Context;
use nusb::{DeviceInfo, MaybeFuture};
use serde::Serialize;
use tracing::{error, info, warn};

const STRING_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(clap::Args)]
pub struct Args {
    /// Include devices without RNDIS interfaces, from the registry only
    #[arg(long)]
    all: bool,
    /// Print the raw configuration descriptor
    #[arg(long)]
    hex: bool,
    /// Print JSON
    #[arg(long)]
    json: bool,
}

#[derive(Serialize)]
pub struct DeviceReport {
    vendor_id: u16,
    product_id: u16,
    product: Option<String>,
    serial: Option<String>,
    speed: Option<String>,
    usb_version: u16,
    interfaces: Vec<RegistryInterface>,
    configurations: Vec<ConfigReport>,
    error: Option<String>,
}

impl DeviceReport {
    pub fn usable(&self) -> bool {
        self.configurations
            .iter()
            .any(|c| !c.rndis.functions.is_empty())
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

#[derive(Serialize)]
struct RegistryInterface {
    number: u8,
    class: ClassTriple,
    name: Option<String>,
}

#[derive(Serialize)]
struct ConfigReport {
    active: bool,
    #[serde(flatten)]
    tree: ConfigTree,
    rndis: MatchReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw: Option<String>,
}

/// Devices without RNDIS interfaces are included, unopened, if `all` is set.
pub fn collect(all: bool, hex: bool) -> anyhow::Result<Vec<DeviceReport>> {
    let devices = nusb::list_devices()
        .wait()
        .context("could not enumerate USB devices")?;
    let mut reports = Vec::new();
    for device in devices {
        let candidate = device
            .interfaces()
            .any(|i| classify(registry_class(i)) != ControlClass::NotRndis);
        info!(
            vendor = format_args!("{:04x}", device.vendor_id()),
            product = format_args!("{:04x}", device.product_id()),
            candidate,
            "found device"
        );
        if candidate || all {
            reports.push(report(&device, candidate, hex));
        }
    }
    Ok(reports)
}

pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    let reports = collect(args.all, args.hex)?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    } else {
        for report in &reports {
            print_report(report);
        }
        if !reports.iter().any(DeviceReport::usable) {
            println!("No usable RNDIS function found. Is USB tethering switched on?");
        }
    }

    Ok(if reports.iter().any(|r| r.error.is_some()) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn registry_class(i: &nusb::InterfaceInfo) -> ClassTriple {
    ClassTriple::new(i.class(), i.subclass(), i.protocol())
}

/// Opens the device only when `open` is set: opening takes exclusive access on macOS,
/// which would disturb unrelated devices.
fn report(device: &DeviceInfo, open: bool, hex: bool) -> DeviceReport {
    let mut report = DeviceReport {
        vendor_id: device.vendor_id(),
        product_id: device.product_id(),
        product: device.product_string().map(str::to_owned),
        serial: None,
        speed: device.speed().map(|s| format!("{s:?}").to_lowercase()),
        usb_version: device.usb_version(),
        interfaces: device
            .interfaces()
            .map(|i| RegistryInterface {
                number: i.interface_number(),
                class: registry_class(i),
                name: i.interface_string().map(str::to_owned),
            })
            .collect(),
        configurations: Vec::new(),
        error: None,
    };
    if open {
        match read_configurations(device, hex) {
            Ok((configurations, serial)) => {
                report.configurations = configurations;
                report.serial = serial.as_deref().map(redact);
            }
            Err(e) => {
                error!(error = format_args!("{e:#}"), "could not read descriptors");
                report.error = Some(format!("{e:#}"));
            }
        }
    }
    report
}

/// nusb's cached serial comes from a registry lookup that continues into parent devices, so
/// a device without one reports its hub's. Asking the device itself avoids that.
fn read_serial(handle: &nusb::Device) -> Option<String> {
    let index = handle.device_descriptor().serial_number_string_index()?;
    let language = handle
        .get_string_descriptor_supported_languages(STRING_TIMEOUT)
        .wait()
        .inspect_err(|e| warn!(error = %e, "could not read string languages"))
        .ok()?
        .next()?;
    handle
        .get_string_descriptor(index, language, STRING_TIMEOUT)
        .wait()
        .inspect_err(|e| warn!(error = %e, "could not read serial number"))
        .ok()
}

fn read_configurations(
    device: &DeviceInfo,
    hex: bool,
) -> anyhow::Result<(Vec<ConfigReport>, Option<String>)> {
    let handle = device.open().wait().context("could not open device")?;
    let active = handle
        .active_configuration()
        .context("device is not configured")?
        .configuration_value();
    let configurations = handle
        .configurations()
        .map(|c| {
            let tree = ConfigTree::parse(c.as_bytes()).with_context(|| {
                format!("configuration {} is malformed", c.configuration_value())
            })?;
            Ok(ConfigReport {
                active: tree.value == active,
                rndis: find_functions(&tree),
                tree,
                raw: hex.then(|| c.as_bytes().iter().map(|b| format!("{b:02x}")).collect()),
            })
        })
        .collect::<anyhow::Result<_>>()?;
    Ok((configurations, read_serial(&handle)))
}

fn redact(serial: &str) -> String {
    let count = serial.chars().count();
    if count <= 4 {
        return "****".into();
    }
    let tail: String = serial.chars().skip(count - 4).collect();
    format!("****{tail}")
}

fn print_report(r: &DeviceReport) {
    println!(
        "{:04x}:{:04x} {}  serial={}  speed={}  bcdUSB={:x}.{:02x}",
        r.vendor_id,
        r.product_id,
        r.product.as_deref().unwrap_or("(no name)"),
        r.serial.as_deref().unwrap_or("-"),
        r.speed.as_deref().unwrap_or("unknown"),
        r.usb_version >> 8,
        r.usb_version & 0xff,
    );
    let name_of = |n: u8| {
        r.interfaces
            .iter()
            .find(|i| i.number == n)
            .and_then(|i| i.name.as_deref())
            .unwrap_or("(no name)")
    };
    if r.configurations.is_empty() {
        for i in &r.interfaces {
            println!("  if{}  {}  \"{}\"", i.number, i.class, name_of(i.number));
        }
    }
    if let Some(e) = &r.error {
        println!("  ERROR {e}");
    }
    for c in &r.configurations {
        println!(
            "  config {}{}  interfaces={}",
            c.tree.value,
            if c.active { " (active)" } else { "" },
            c.tree.declared_interfaces
        );
        for a in &c.tree.associations {
            println!(
                "    IAD first=if{} count={}",
                a.first_interface, a.interface_count
            );
        }
        for a in &c.tree.alt_settings {
            println!(
                "    if{} alt{}  {}  \"{}\"",
                a.interface,
                a.alt,
                a.class,
                name_of(a.interface)
            );
            for u in &a.unions {
                println!(
                    "      CDC union master=if{} slaves={:?}",
                    u.master, u.slaves
                );
            }
            for e in &a.endpoints {
                println!("      ep {}", endpoint(e));
            }
        }
        for f in &c.rndis.functions {
            println!(
                "    RNDIS function: {}  control=if{} data=if{} alt{} (resolved by {:?})",
                f.variant, f.control_interface, f.data_interface, f.data_alt, f.resolved_by
            );
            println!(
                "      notify: {}",
                f.notify.as_ref().map_or("none, poll-only".into(), endpoint)
            );
            println!("      in:     {}", endpoint(&f.bulk_in));
            println!("      out:    {}", endpoint(&f.bulk_out));
        }
        for x in &c.rndis.rejected {
            println!(
                "    rejected: if{} {}: {}",
                x.control_interface, x.class, x.reason
            );
        }
        if let Some(raw) = &c.raw {
            println!("    raw: {raw}");
        }
    }
}

fn endpoint(e: &Endpoint) -> String {
    let kind = match e.kind {
        TransferKind::Control => "control",
        TransferKind::Isochronous => "isochronous",
        TransferKind::Bulk => "bulk",
        TransferKind::Interrupt => "interrupt",
    };
    let burst = e
        .max_burst
        .map(|b| format!(" maxburst={b}"))
        .unwrap_or_default();
    format!(
        "0x{:02x} {kind}-{} maxpacket={} interval={}{burst}",
        e.address,
        if e.is_in() { "in" } else { "out" },
        e.max_packet,
        e.interval
    )
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn serial_keeps_only_last_four() {
        assert_eq!(redact("R5CW123ABCD"), "****ABCD");
        assert_eq!(redact("ABCD"), "****");
    }
}
