//! The key that each name had when it was first seen. A host says who the members are, so
//! without this it could later put a key of its own in the place of a friend's and read along.
use crate::registry::{hex, unhex, write_private};
use std::{collections::BTreeMap, io, path::PathBuf};
use velark_native::PublicKey;

/// More names than any real network sees.
const MOST: usize = 4096;

#[derive(Debug, Default)]
pub struct Pins {
    file: Option<PathBuf>,
    keys: BTreeMap<String, PublicKey>,
}

/// Names that look alike by case only are one name.
fn plain(name: &str) -> String {
    name.trim().to_lowercase()
}

impl Pins {
    pub fn load(file: Option<PathBuf>) -> io::Result<Self> {
        let mut pins = Self {
            file,
            keys: BTreeMap::new(),
        };
        let Some(file) = &pins.file else {
            return Ok(pins);
        };
        match std::fs::read_to_string(file) {
            Ok(text) => {
                for line in text.lines() {
                    let pin = line.split_once(' ').and_then(|(key, name)| {
                        let key: PublicKey = unhex(key)?.try_into().ok()?;
                        Some((plain(name), key))
                    });
                    // Better to stop than to trust anew.
                    let (name, key) = pin.ok_or_else(|| {
                        let text = format!("{} is damaged", file.display());
                        io::Error::new(io::ErrorKind::InvalidData, text)
                    })?;
                    pins.keys.insert(name, key);
                }
                Ok(pins)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(pins),
            Err(e) => Err(e),
        }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let line = |(name, key): (&String, &PublicKey)| format!("{} {name}\n", hex(key));
        let text: String = self.keys.iter().map(line).collect();
        if let Err(e) = write_private(file, text.as_bytes()) {
            eprintln!("could not remember the keys of members: {e}");
        }
    }

    /// Whether `name` may have `key`. A new name is remembered with it.
    pub fn check(&mut self, name: &str, key: &PublicKey) -> bool {
        let name = plain(name);
        if name.is_empty() {
            return true;
        }
        match self.keys.get(&name) {
            Some(known) => known == key,
            None => {
                if self.keys.len() < MOST {
                    self.keys.insert(name, *key);
                    self.save();
                }
                true
            }
        }
    }

    /// Accept whatever key `name` has next.
    pub fn forget(&mut self, name: &str) {
        if self.keys.remove(&plain(name)).is_some() {
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_keeps_its_first_key_also_after_a_restart() {
        let file = std::env::temp_dir().join(format!("velark-lan-pins-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut pins = Pins::load(Some(file.clone())).unwrap();
        assert!(pins.check("Bea", &[1; 32]));
        assert!(!pins.check(" bea", &[2; 32]));
        let mut again = Pins::load(Some(file.clone())).unwrap();
        assert!(again.check("BEA", &[1; 32]));
        assert!(!again.check("Bea", &[2; 32]));
        again.forget("Bea");
        assert!(again.check("Bea", &[2; 32]));
        std::fs::write(&file, "nonsense\n").unwrap();
        assert!(Pins::load(Some(file.clone())).is_err());
        let _ = std::fs::remove_file(file);
    }
}
