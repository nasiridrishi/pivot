//! What a later run has to know: the metrics that were changed, and what the user chose.
//!
//! It is in the registry because only administrators can write to these parts of it. Anyone
//! can make a folder in `ProgramData`, and could have an administrator's run write through it
//! to another place.

use std::io;

use anyhow::Context;

use crate::order::Saved;
use crate::registry::{self, Kind};

/// Volatile: it is gone when Windows restarts, as are the changes that it is there to undo.
const CHANGED: &str = r"SOFTWARE\Pivot";
const METRICS: &str = "ChangedMetrics";

/// Where a service keeps its settings. Removing the service removes them.
const SETTINGS: &str = r"SYSTEM\CurrentControlSet\Services\Pivot\Parameters";
const AUTOMATIC: &str = "Automatic";
const CHOSEN: &str = "Chosen";

pub fn write(saved: &[Saved]) -> io::Result<()> {
    if saved.is_empty() {
        return registry::remove_key(CHANGED);
    }
    let bytes = serde_json::to_vec(saved)?;
    registry::write(CHANGED, true, METRICS, Kind::Binary, &bytes)
}

/// The metrics that an earlier run changed and did not put back.
pub fn read() -> anyhow::Result<Vec<Saved>> {
    let bytes = registry::read(CHANGED, METRICS, Kind::Binary)
        .context("the changed metrics cannot be read")?;
    bytes.map_or(Ok(Vec::new()), |bytes| {
        serde_json::from_slice(&bytes).context("the changed metrics cannot be understood")
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub automatic: bool,
    pub chosen: Option<String>,
}

impl Settings {
    pub fn read() -> io::Result<Self> {
        let automatic = registry::read(SETTINGS, AUTOMATIC, Kind::Number)?;
        let chosen = registry::read(SETTINGS, CHOSEN, Kind::Binary)?;
        Ok(Self {
            automatic: automatic.is_some_and(|n| n.iter().any(|&byte| byte != 0)),
            chosen: chosen.and_then(|name| String::from_utf8(name).ok()),
        })
    }

    pub fn write(&self) -> io::Result<()> {
        let automatic = u32::from(self.automatic).to_ne_bytes();
        registry::write(SETTINGS, false, AUTOMATIC, Kind::Number, &automatic)?;
        match &self.chosen {
            Some(name) => registry::write(SETTINGS, false, CHOSEN, Kind::Binary, name.as_bytes()),
            None => registry::remove_value(SETTINGS, CHOSEN),
        }
    }
}
