//! More than one network at a time: each in a directory of its own, with its own socket and
//! adapter, and no two with the same addresses.
use crate::saved::{Kept, kept};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// The /24s of the networks that one program is in. Hand one to all its networks in
/// [`crate::Options::subnets`], and a second one with the same addresses is refused.
#[derive(Clone, Debug, Default)]
pub struct Subnets(Arc<Mutex<Vec<[u8; 3]>>>);

/// A /24 that is in use until this is dropped.
#[derive(Debug)]
pub(crate) struct Claim {
    all: Subnets,
    subnet: [u8; 3],
}

impl Subnets {
    pub(crate) fn claim(&self, subnet: [u8; 3]) -> io::Result<Claim> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if all.contains(&subnet) {
            let [a, b, c] = subnet;
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!(
                    "another network that is running here already uses {a}.{b}.{c}.0/24. Stop \
                     or leave that one first, or have the host of this one choose other addresses"
                ),
            ));
        }
        all.push(subnet);
        Ok(Claim {
            all: self.clone(),
            subnet,
        })
    }
    pub(crate) fn taken(&self) -> Vec<[u8; 3]> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        let mut all = self.all.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|s| *s != self.subnet);
    }
}

/// The networks kept in the directories of `folder`, in the order they were added. One that
/// cannot be read comes with why.
pub fn networks(folder: &Path) -> io::Result<Vec<(PathBuf, io::Result<Kept>)>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut all = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let number = path.file_name().and_then(|n| n.to_str()?.strip_prefix('n'));
        let Some(number) = number.and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        match kept(&path) {
            Ok(Some(kept)) => all.push((number, path, Ok(kept))),
            Ok(None) => {}
            Err(e) => all.push((number, path, Err(e))),
        }
    }
    all.sort_by_key(|(number, ..)| *number);
    Ok(all
        .into_iter()
        .map(|(_, path, kept)| (path, kept))
        .collect())
}

/// A directory in `folder` for one more network. One that holds none is used again.
pub fn new_network(folder: &Path) -> io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    for number in 1u32.. {
        let path = folder.join(format!("n{number}"));
        let used = ["network", "join"].iter().any(|f| path.join(f).exists());
        if !used {
            // Keys and pins of an earlier network are of no use to another one.
            if path.exists() {
                std::fs::remove_dir_all(&path)?;
            }
            std::fs::create_dir(&path)?;
            return Ok(path);
        }
    }
    Err(io::ErrorKind::OutOfMemory.into())
}

/// The file whose presence turns [`lan_games`] off, which is the unusual choice.
const NO_LAN_GAMES: &str = "no-lan-games";

/// "LAN games find each other": whether adapters of the networks in `folder` take the
/// broadcasts of this computer, see [`crate::tun::open`]. On unless turned off.
pub fn lan_games(folder: &Path) -> bool {
    !folder.join(NO_LAN_GAMES).exists()
}
/// Kept in `folder`, and in effect for adapters made from now on.
pub fn set_lan_games(folder: &Path, on: bool) -> io::Result<()> {
    let file = folder.join(NO_LAN_GAMES);
    if !on {
        std::fs::create_dir_all(folder)?;
        return std::fs::write(file, "");
    }
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_range_has_one_user() {
        let all = Subnets::default();
        let first = all.claim([10, 1, 2]).unwrap();
        assert!(all.claim([10, 1, 2]).is_err());
        let _other = all.claim([10, 1, 3]).unwrap();
        drop(first);
        assert!(all.claim([10, 1, 2]).is_ok());
    }
}
