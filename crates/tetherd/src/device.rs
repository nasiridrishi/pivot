use andeth_usb::descriptors::{ClassTriple, ConfigTree};
use andeth_usb::matcher::{ControlClass, RndisFunction, classify, find_functions};
use anyhow::{Context, bail};
use nusb::{Device, MaybeFuture};
use tracing::warn;

pub fn open_only_function() -> anyhow::Result<(Device, RndisFunction)> {
    let phone = find()?.context("no usable RNDIS function found. Is USB tethering switched on?")?;
    Ok((phone.device, phone.function))
}

pub struct Phone {
    pub device: Device,
    pub function: RndisFunction,
    /// The product name the phone gives over USB, which is rarely its model.
    pub name: Option<String>,
}

/// `None` if no phone offers RNDIS.
pub fn find() -> anyhow::Result<Option<Phone>> {
    let mut found = Vec::new();
    for info in nusb::list_devices()
        .wait()
        .context("could not enumerate USB devices")?
    {
        let candidate = info.interfaces().any(|i| {
            classify(ClassTriple::new(i.class(), i.subclass(), i.protocol()))
                != ControlClass::NotRndis
        });
        if !candidate {
            continue;
        }
        let device = info.open().wait().with_context(|| {
            format!(
                "could not open {:04x}:{:04x}",
                info.vendor_id(),
                info.product_id()
            )
        })?;
        let tree = ConfigTree::parse(
            device
                .active_configuration()
                .context("device is not configured")?
                .as_bytes(),
        )?;
        let report = find_functions(&tree);
        for r in &report.rejected {
            warn!(interface = r.control_interface, reason = %r.reason, "rejected");
        }
        found.extend(report.functions.into_iter().map(|function| Phone {
            device: device.clone(),
            function,
            name: info.product_string().map(str::to_owned),
        }));
    }
    match found.len() {
        0 => Ok(None),
        1 => Ok(Some(found.remove(0))),
        n => bail!("{n} RNDIS functions found; connect only one phone"),
    }
}
