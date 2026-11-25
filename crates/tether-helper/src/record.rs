//! What this helper has created, kept on disk so that a later process can remove it.
//!
//! `/var/run` is emptied at boot, as are feth interfaces, so a record never outlives what it
//! describes by more than one boot.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub const PATH: &str = "/var/run/andeth/state";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub visible: Option<Entry>,
    pub hidden: Option<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub mac: [u8; 6],
}

impl Record {
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let temporary = path.with_extension("new");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(self.to_text().as_bytes())?;
        fs::rename(&temporary, path)
    }

    pub fn load(path: &Path) -> io::Result<Option<Self>> {
        match fs::read_to_string(path) {
            Ok(text) => Self::from_text(&text).map(Some).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "unreadable state record")
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn remove(path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn to_text(&self) -> String {
        let mut out = String::new();
        for (role, entry) in [("visible", &self.visible), ("hidden", &self.hidden)] {
            if let Some(e) = entry {
                let mac: Vec<String> = e.mac.iter().map(|b| format!("{b:02x}")).collect();
                out.push_str(&format!("{role} {} {}\n", e.name, mac.join(":")));
            }
        }
        out
    }

    fn from_text(text: &str) -> Option<Self> {
        let mut record = Self::default();
        for line in text.lines() {
            let mut words = line.split(' ');
            let (role, name, mac) = (words.next()?, words.next()?, words.next()?);
            if words.next().is_some() || !is_feth(name) {
                return None;
            }
            let bytes: Vec<u8> = mac
                .split(':')
                .map(|b| u8::from_str_radix(b, 16).ok())
                .collect::<Option<_>>()?;
            let slot = match role {
                "visible" => &mut record.visible,
                "hidden" => &mut record.hidden,
                _ => return None,
            };
            *slot = Some(Entry {
                name: name.to_owned(),
                mac: bytes.try_into().ok()?,
            });
        }
        Some(record)
    }
}

fn is_feth(name: &str) -> bool {
    name.len() < 16
        && name
            .strip_prefix("feth")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

/// What an interface of the recorded name looks like now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    pub mac: [u8; 6],
    pub peer: String,
}

/// Names to destroy, in order. An interface is ours only if its address is the recorded one,
/// or it is the peer of one whose address is. A reused name with neither is left alone.
pub fn owned(record: &Record, observe: impl Fn(&str) -> Option<Observed>) -> Vec<String> {
    let look = |entry: &Option<Entry>| {
        entry
            .as_ref()
            .and_then(|e| observe(&e.name).map(|o| (e.clone(), o)))
    };
    let hidden = look(&record.hidden);
    let visible = look(&record.visible);
    let exact = |x: &Option<(Entry, Observed)>| x.as_ref().is_some_and(|(e, o)| e.mac == o.mac);
    let peer_of = |x: &Option<(Entry, Observed)>, other: &Option<(Entry, Observed)>| {
        exact(other)
            && match (x, other) {
                (Some((e, o)), Some((oe, oo))) => o.peer == oe.name && oo.peer == e.name,
                _ => false,
            }
    };
    let mut names = Vec::new();
    if exact(&hidden) || peer_of(&hidden, &visible) {
        names.extend(hidden.as_ref().map(|(e, _)| e.name.clone()));
    }
    if exact(&visible) || peer_of(&visible, &hidden) {
        names.extend(visible.as_ref().map(|(e, _)| e.name.clone()));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: [u8; 6] = [2, 1, 1, 1, 1, 1];
    const B: [u8; 6] = [2, 2, 2, 2, 2, 2];
    const OTHER: [u8; 6] = [0x66, 0x65, 0x74, 0x68, 0, 0];

    fn record() -> Record {
        Record {
            visible: Some(Entry {
                name: "feth0".into(),
                mac: A,
            }),
            hidden: Some(Entry {
                name: "feth1".into(),
                mac: B,
            }),
        }
    }

    fn world(items: &[(&'static str, [u8; 6], &'static str)]) -> impl Fn(&str) -> Option<Observed> {
        let items = items.to_vec();
        move |name| {
            items
                .iter()
                .find(|(n, _, _)| *n == name)
                .map(|(_, mac, peer)| Observed {
                    mac: *mac,
                    peer: (*peer).into(),
                })
        }
    }

    #[test]
    fn text_round_trips() {
        for r in [
            Record::default(),
            record(),
            Record {
                hidden: None,
                ..record()
            },
        ] {
            assert_eq!(Record::from_text(&r.to_text()), Some(r));
        }
    }

    #[test]
    fn a_record_naming_anything_but_feth_is_refused() {
        for line in [
            "visible en0 02:01:01:01:01:01",
            "visible feth 02:01:01:01:01:01",
            "visible feth0;x 02:01:01:01:01:01",
            "visible feth0 02:01:01:01:01",
            "visible feth0 02:01:01:01:01:zz",
            "other feth0 02:01:01:01:01:01",
            "visible feth0 02:01:01:01:01:01 more",
            "visible",
        ] {
            assert_eq!(Record::from_text(line), None, "{line}");
        }
    }

    #[test]
    fn the_whole_pair_is_ours() {
        let w = world(&[("feth0", A, "feth1"), ("feth1", B, "feth0")]);
        assert_eq!(owned(&record(), w), ["feth1", "feth0"]);
    }

    #[test]
    fn a_reused_name_is_left_alone() {
        let w = world(&[("feth0", OTHER, "feth7"), ("feth1", OTHER, "")]);
        assert!(owned(&record(), w).is_empty());
        let w = world(&[("feth0", OTHER, "feth1"), ("feth1", OTHER, "feth0")]);
        assert!(owned(&record(), w).is_empty());
    }

    #[test]
    fn one_survivor_is_found() {
        assert_eq!(owned(&record(), world(&[("feth1", B, "")])), ["feth1"]);
        assert_eq!(owned(&record(), world(&[("feth0", A, "")])), ["feth0"]);
        assert!(owned(&record(), world(&[])).is_empty());
    }

    #[test]
    fn a_partner_without_its_address_yet_is_found_through_its_peer() {
        let w = world(&[("feth0", OTHER, "feth1"), ("feth1", B, "feth0")]);
        assert_eq!(owned(&record(), w), ["feth1", "feth0"]);
    }

    #[test]
    fn peering_must_be_mutual() {
        let w = world(&[("feth0", OTHER, "feth1"), ("feth1", B, "feth9")]);
        assert_eq!(owned(&record(), w), ["feth1"]);
    }

    #[test]
    fn files_round_trip() {
        let dir = std::env::temp_dir().join(format!("andeth-record-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state");
        assert_eq!(Record::load(&path).unwrap(), None);
        record().save(&path).unwrap();
        assert_eq!(Record::load(&path).unwrap(), Some(record()));
        Record::remove(&path).unwrap();
        Record::remove(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
