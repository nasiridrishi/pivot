//! Finds RNDIS functions by interface class. Vendor and product IDs are never consulted.

use serde::Serialize;

use crate::consts::*;
use crate::descriptors::{AltSetting, ClassTriple, ConfigTree, Endpoint, TransferKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlClass {
    Supported(&'static str),
    Unsupported(&'static str),
    NotRndis,
}

pub fn classify(c: ClassTriple) -> ControlClass {
    match (c.class, (c.subclass, c.protocol)) {
        (CLASS_WIRELESS, WIRELESS_RNDIS) => ControlClass::Supported("wireless-controller RNDIS"),
        (CLASS_COMM, COMM_RNDIS) => ControlClass::Supported("CDC ACM vendor RNDIS"),
        (CLASS_MISC, MISC_RNDIS) => ControlClass::Unsupported("miscellaneous-class RNDIS"),
        (CLASS_MISC, MISC_ACTIVESYNC) => ControlClass::Unsupported("ActiveSync"),
        _ => ControlClass::NotRndis,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ResolvedBy {
    Union,
    Iad,
    Adjacent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RndisFunction {
    pub variant: &'static str,
    pub control_interface: u8,
    pub control_alt: u8,
    pub data_interface: u8,
    pub data_alt: u8,
    pub resolved_by: ResolvedBy,
    /// `None` means responses have to be polled for.
    pub notify: Option<Endpoint>,
    pub bulk_in: Endpoint,
    pub bulk_out: Endpoint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rejection {
    pub control_interface: u8,
    pub class: ClassTriple,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MatchReport {
    pub functions: Vec<RndisFunction>,
    pub rejected: Vec<Rejection>,
}

pub fn find_functions(tree: &ConfigTree) -> MatchReport {
    let mut report = MatchReport::default();
    for control in &tree.alt_settings {
        let outcome = match classify(control.class) {
            ControlClass::NotRndis => continue,
            ControlClass::Unsupported(name) => Err(format!("{name} is not supported")),
            ControlClass::Supported(variant) => build(tree, control, variant),
        };
        match outcome {
            Ok(function) => report.functions.push(function),
            Err(reason) => report.rejected.push(Rejection {
                control_interface: control.interface,
                class: control.class,
                reason,
            }),
        }
    }
    report
}

fn build(
    tree: &ConfigTree,
    control: &AltSetting,
    variant: &'static str,
) -> Result<RndisFunction, String> {
    let (data_interface, resolved_by) = resolve_data_interface(tree, control)
        .ok_or("no CDC data interface found by union, IAD or adjacency")?;
    let (data_alt, bulk_in, bulk_out) = tree
        .alt_settings
        .iter()
        .filter(|a| a.interface == data_interface && a.class.class == CLASS_CDC_DATA)
        .find_map(|a| bulk_pair(a).map(|(i, o)| (a.alt, i, o)))
        .ok_or_else(|| {
            format!(
                "data interface {data_interface} has no alt setting with one bulk IN and one bulk OUT"
            )
        })?;
    let notify = control
        .endpoints
        .iter()
        .find(|e| e.kind == TransferKind::Interrupt && e.is_in())
        .cloned();
    Ok(RndisFunction {
        variant,
        control_interface: control.interface,
        control_alt: control.alt,
        data_interface,
        data_alt,
        resolved_by,
        notify,
        bulk_in,
        bulk_out,
    })
}

fn resolve_data_interface(tree: &ConfigTree, control: &AltSetting) -> Option<(u8, ResolvedBy)> {
    let is_data = |n: u8| {
        tree.alt_settings
            .iter()
            .any(|a| a.interface == n && a.class.class == CLASS_CDC_DATA)
    };
    let by_union = control
        .unions
        .iter()
        .filter(|u| u.master == control.interface)
        .flat_map(|u| u.slaves.iter().copied())
        .find(|&n| is_data(n));
    if let Some(n) = by_union {
        return Some((n, ResolvedBy::Union));
    }
    let by_iad = tree
        .associations
        .iter()
        .filter(|a| a.contains(control.interface))
        .flat_map(|a| {
            tree.alt_settings
                .iter()
                .map(|alt| alt.interface)
                .filter(move |&n| a.contains(n))
        })
        .find(|&n| is_data(n));
    if let Some(n) = by_iad {
        return Some((n, ResolvedBy::Iad));
    }
    control
        .interface
        .checked_add(1)
        .filter(|&n| is_data(n))
        .map(|n| (n, ResolvedBy::Adjacent))
}

fn bulk_pair(alt: &AltSetting) -> Option<(Endpoint, Endpoint)> {
    let only = |want_in: bool| {
        let mut found = alt
            .endpoints
            .iter()
            .filter(|e| e.kind == TransferKind::Bulk && e.is_in() == want_in);
        match (found.next(), found.next()) {
            (Some(e), None) => Some(e.clone()),
            _ => None,
        }
    };
    Some((only(true)?, only(false)?))
}
