//! What a host keeps between runs, so that invites stay good: its key, its port and the
//! friends it has given an invite. All of it is secret.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use velark_kit::{Identity, key_from_text, key_to_text, stored_identity};

const KEY: &str = "host.key";
const GUESTS: &str = "guests.txt";
const PORT: &str = "port.txt";
/// The most friends one folder holds.
pub const MOST_NAMED: usize = 64;
/// Far more than the longest file of that many friends.
const LONGEST: u64 = 16 * 1024;

/// A friend who has an invite.
#[derive(Clone, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    /// What their invite lets them in with.
    pub secret: [u8; 32],
}
impl Named {
    /// How the host knows them while they are connected.
    pub fn key(&self) -> [u8; 32] {
        Identity::from_private(self.secret).public()
    }
}

/// The folder for this user, beside the settings of the voice chat.
pub fn default_folder() -> PathBuf {
    let from = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        from("APPDATA")
    } else if cfg!(target_os = "macos") {
        from("HOME").map(|home| home.join("Library/Application Support"))
    } else {
        from("XDG_CONFIG_HOME").or_else(|| from("HOME").map(|home| home.join(".config")))
    };
    base.unwrap_or_default().join("velark").join("share")
}

/// Whether a name can be kept: short, one word, nothing unseen.
pub fn good_name(name: &str) -> bool {
    (1..=32).contains(&name.len()) && !name.contains(|c: char| c.is_whitespace() || c.is_control())
}

/// One program at a time should write to a folder: the last one wins.
#[derive(Clone, Debug)]
pub struct Store {
    folder: PathBuf,
}
impl Store {
    pub fn open(folder: &Path) -> io::Result<Self> {
        fs::create_dir_all(folder).map_err(|e| about(folder, e))?;
        Ok(Self {
            folder: folder.to_owned(),
        })
    }

    pub fn identity(&self) -> io::Result<Identity> {
        let path = self.folder.join(KEY);
        stored_identity(&path).map_err(|e| about(&path, e))
    }

    /// The port that the invites name, if there was a run before.
    pub fn port(&self) -> Option<u16> {
        self.read(PORT)
            .ok()?
            .trim()
            .parse()
            .ok()
            .filter(|&p| p != 0)
    }
    pub fn set_port(&self, port: u16) -> io::Result<()> {
        self.write(PORT, &format!("{port}\n"))
    }

    pub fn guests(&self) -> io::Result<Vec<Named>> {
        let text = self.read(GUESTS)?;
        let line = |line: &str| {
            let (name, secret) = line.split_once(' ')?;
            let secret = key_from_text(secret.trim())?;
            good_name(name).then(|| Named {
                name: name.into(),
                secret,
            })
        };
        let all: Option<Vec<_>> = text.lines().filter(|l| !l.is_empty()).map(line).collect();
        match all {
            Some(all) if all.len() <= MOST_NAMED => Ok(all),
            // Not dropped in silence: it would be written over at the next change.
            _ => {
                let damaged = io::Error::new(ErrorKind::InvalidData, "the file is damaged");
                Err(about(&self.folder.join(GUESTS), damaged))
            }
        }
    }

    /// The friend of this name, who gets a new secret if there is none yet.
    pub fn add(&self, name: &str) -> io::Result<Named> {
        let invalid = |what: &str| Err(io::Error::new(ErrorKind::InvalidInput, what.to_owned()));
        if !good_name(name) {
            return invalid("a name is one word of up to 32 letters");
        }
        let mut all = self.guests()?;
        if let Some(there) = all.iter().find(|g| g.name == name) {
            return Ok(there.clone());
        }
        if all.len() >= MOST_NAMED {
            return invalid("too many friends, remove one first");
        }
        let secret = Identity::generate().map_err(|e| io::Error::other(e.to_string()))?;
        let new = Named {
            name: name.into(),
            secret: *secret.private(),
        };
        all.push(new.clone());
        self.save(&all)?;
        Ok(new)
    }

    /// Forget a friend. Their invite works no longer once the host has been told.
    pub fn remove(&self, name: &str) -> io::Result<Option<Named>> {
        let mut all = self.guests()?;
        let Some(at) = all.iter().position(|g| g.name == name) else {
            return Ok(None);
        };
        let gone = all.remove(at);
        self.save(&all)?;
        Ok(Some(gone))
    }

    fn save(&self, all: &[Named]) -> io::Result<()> {
        let line = |g: &Named| format!("{} {}\n", g.name, key_to_text(&g.secret));
        self.write(GUESTS, &all.iter().map(line).collect::<String>())
    }

    /// Empty if there is no such file.
    fn read(&self, name: &str) -> io::Result<String> {
        let path = self.folder.join(name);
        let mut text = String::new();
        let read = File::open(&path).and_then(|f| f.take(LONGEST).read_to_string(&mut text));
        match read {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(about(&path, e)),
            _ => Ok(text),
        }
    }

    /// Written beside and then renamed, so that a crash leaves the old file or the new one.
    /// On Unix only the user can read it, elsewhere it has the permissions of its folder.
    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        let path = self.folder.join(name);
        let draft = self.folder.join(format!("{name}.new"));
        // What a crash left there.
        let _ = fs::remove_file(&draft);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&draft)
            .and_then(|mut file| {
                file.write_all(text.as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&draft, &path))
            .map_err(|e| about(&path, e))
    }
}

fn about(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn friends_and_keys_stay() {
        let folder = std::env::temp_dir().join(format!("velark-share-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let store = Store::open(&folder).unwrap();
        assert_eq!(store.port(), None);
        assert!(store.guests().unwrap().is_empty());
        let key = store.identity().unwrap().public();
        let ann = store.add("ann").unwrap();
        let ben = store.add("ben").unwrap();
        assert!(store.add("ann").unwrap() == ann && ann.secret != ben.secret);
        for bad in ["", "a b", "a\n", &"x".repeat(33)] {
            assert!(store.add(bad).is_err(), "{bad:?}");
        }
        store.set_port(47800).unwrap();

        let again = Store::open(&folder).unwrap();
        assert_eq!(again.identity().unwrap().public(), key);
        assert_eq!(again.port(), Some(47800));
        assert!(again.guests().unwrap() == [ann.clone(), ben.clone()]);
        assert!(again.remove("ann").unwrap() == Some(ann));
        assert!(again.remove("ann").unwrap().is_none());
        assert!(again.guests().unwrap() == [ben]);

        fs::write(folder.join(GUESTS), "ann nonsense\n").unwrap();
        assert!(again.guests().is_err() && again.add("cat").is_err());
        fs::remove_dir_all(&folder).unwrap();
    }
}
