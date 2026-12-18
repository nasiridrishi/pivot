//! What the user chose, kept across restarts.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Routing {
    /// The phone carries default traffic only if nothing macOS ranks higher is up.
    #[default]
    Automatic,
    Always,
    /// The phone carries only what asks for its interface.
    Never,
}

impl From<Routing> for andeth_proto::Routing {
    fn from(r: Routing) -> Self {
        match r {
            Routing::Automatic => Self::Automatic,
            Routing::Always => Self::Always,
            Routing::Never => Self::Never,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub routing: Routing,
    /// Whether tetherd connects without being asked to.
    pub auto_connect: bool,
    /// Whether every connection is measured and a better one recommended.
    pub watch_links: bool,
    /// Whether tetherd switches to the connection it would recommend, without being asked.
    pub auto_switch: bool,
    /// The built-in interface to put ahead of the others, such as `en1`.
    pub prefer: Option<String>,
    /// A host to measure the links against, in place of the tunnel that tetherd finds itself.
    pub important_host: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            routing: Routing::default(),
            auto_connect: true,
            watch_links: true,
            auto_switch: false,
            prefer: None,
            important_host: None,
        }
    }
}

pub fn default_path() -> anyhow::Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join("Library/Application Support/andeth/settings.json"))
}

impl Settings {
    /// The defaults, if nothing has been saved.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("could not read {}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("could not read {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let temporary = path.with_extension("json.new");
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut f| f.write_all(&bytes))
            .and_then(|()| fs::rename(&temporary, path))
            .with_context(|| format!("could not write {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_are_loaded_and_missing_ones_are_the_defaults() {
        let dir = std::env::temp_dir().join(format!("andeth-settings-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        let chosen = Settings {
            routing: Routing::Always,
            auto_connect: false,
            watch_links: false,
            auto_switch: true,
            prefer: Some("en1".into()),
            important_host: Some("192.0.2.1".into()),
        };
        chosen.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), chosen);
        fs::write(&path, br#"{"routing":"never"}"#).unwrap();
        let partial = Settings::load(&path).unwrap();
        assert_eq!(partial.routing, Routing::Never);
        assert!(partial.auto_connect);
        assert!(partial.watch_links);
        assert!(!partial.auto_switch);
        assert_eq!(partial.prefer, None);
        fs::write(&path, b"nonsense").unwrap();
        assert!(Settings::load(&path).is_err());
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
