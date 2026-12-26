//! What the host remembers about its network, and who may join. No I/O but what
//! [`Registry::load`] and [`Registry::save`] do.
use crate::wire::{Refusal, tidy};
use ring::hmac;
use std::{
    collections::{BTreeMap, HashMap},
    io,
    net::{IpAddr, SocketAddr},
    path::Path,
    time::{Duration, Instant},
};
use velark_native::PublicKey;

/// Addresses .2 to .254. The host has .1.
pub const MOST_MEMBERS: usize = 253;
const MOST_BANNED: usize = 1024;
/// Wrong passwords in [`WINDOW`] after which an address, or everybody, is not heard.
const GUESSES: u32 = 5;
const ALL_GUESSES: u32 = 50;
const WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub key: PublicKey,
    pub name: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Admit(u8),
    /// The host has to say yes first.
    Ask,
    Refuse(Refusal),
}

#[derive(Debug)]
pub struct Registry {
    pub network: String,
    pub password: String,
    pub subnet: [u8; 3],
    pub hub: bool,
    pub locked: bool,
    pub approve: bool,
    /// Whether the host takes part itself.
    pub online: bool,
    /// By number, which is the last byte of the address less one. It stays with the key.
    pub members: BTreeMap<u8, Record>,
    pub banned: Vec<PublicKey>,
    /// The host's own name, which no member gets. Not saved.
    pub host: String,
    /// Where members were last heard from outside, to knock at after a restart.
    pub seen: BTreeMap<u8, SocketAddr>,
    guesses: HashMap<IpAddr, u32>,
    all_guesses: u32,
    window: Option<Instant>,
}

impl Registry {
    pub fn new(network: &str, password: String, subnet: [u8; 3]) -> Self {
        Self {
            network: tidy(network),
            password,
            subnet,
            hub: false,
            locked: false,
            approve: false,
            online: true,
            members: BTreeMap::new(),
            banned: Vec::new(),
            host: String::new(),
            seen: BTreeMap::new(),
            guesses: HashMap::new(),
            all_guesses: 0,
            window: None,
        }
    }

    pub fn id_of(&self, key: &PublicKey) -> Option<u8> {
        let found = self.members.iter().find(|(_, record)| record.key == *key);
        found.map(|(id, _)| *id)
    }

    /// What to do with whoever has `key` and asks to join from `from`.
    pub fn decide(
        &mut self,
        key: &PublicKey,
        password: &str,
        from: IpAddr,
        now: Instant,
    ) -> Decision {
        if self.banned.contains(key) {
            return Decision::Refuse(Refusal::Banned);
        }
        // Members are known by their key, whatever the password is by now.
        if let Some(id) = self.id_of(key) {
            return Decision::Admit(id);
        }
        if self
            .window
            .is_none_or(|since| now.saturating_duration_since(since) >= WINDOW)
        {
            self.window = Some(now);
            self.guesses.clear();
            self.all_guesses = 0;
        }
        let guessed = self.guesses.get(&from).copied().unwrap_or(0);
        if guessed >= GUESSES || self.all_guesses >= ALL_GUESSES {
            return Decision::Refuse(Refusal::Password);
        }
        if !same(password, &self.password) {
            self.all_guesses += 1;
            self.guesses.insert(from, guessed + 1);
            return Decision::Refuse(Refusal::Password);
        }
        if self.locked {
            Decision::Refuse(Refusal::Locked)
        } else if self.members.len() >= MOST_MEMBERS {
            Decision::Refuse(Refusal::Full)
        } else if self.approve {
            Decision::Ask
        } else {
            match self.free() {
                Some(id) => Decision::Admit(id),
                None => Decision::Refuse(Refusal::Full),
            }
        }
    }

    fn free(&self) -> Option<u8> {
        (1..=MOST_MEMBERS as u8).find(|id| !self.members.contains_key(id))
    }

    /// Take `key` in, and return its number.
    pub fn admit(&mut self, key: PublicKey, name: &str) -> Option<u8> {
        let id = self.id_of(&key).or_else(|| self.free())?;
        let name = self.unused(&tidy(name), id);
        self.members.insert(id, Record { key, name });
        Some(id)
    }
    /// `name`, with a number if another member or the host has it: members tell each
    /// other apart by names, and pin keys to them.
    fn unused(&self, name: &str, id: u8) -> String {
        let taken = |name: &str| {
            let name = name.to_lowercase();
            let others = self.members.iter().filter(|(other, _)| **other != id);
            let mut names = others.map(|(_, r)| &r.name).chain([&self.host]);
            !name.is_empty() && names.any(|n| n.to_lowercase() == name)
        };
        let mut unused = name.to_owned();
        for number in 2.. {
            if !taken(&unused) {
                break;
            }
            let mut short = name.to_owned();
            while short.len() > crate::wire::MOST_NAME - 4 {
                short.pop();
            }
            unused = format!("{short} {number}");
        }
        unused
    }
    pub fn remove(&mut self, key: &PublicKey) -> Option<u8> {
        let id = self.id_of(key)?;
        self.members.remove(&id);
        self.seen.remove(&id);
        Some(id)
    }
    pub fn ban(&mut self, key: PublicKey) -> Option<u8> {
        if !self.banned.contains(&key) {
            if self.banned.len() >= MOST_BANNED {
                self.banned.remove(0);
            }
            self.banned.push(key);
        }
        self.remove(&key)
    }
    pub fn unban(&mut self, key: &PublicKey) {
        self.banned.retain(|k| k != key);
    }

    pub fn to_text(&self) -> String {
        let mut text = format!(
            "network {}\npassword {}\nsubnet {}\nhub {}\nlocked {}\napprove {}\n",
            self.network,
            hex(self.password.as_bytes()),
            hex(&self.subnet),
            u8::from(self.hub),
            u8::from(self.locked),
            u8::from(self.approve),
        );
        text += &format!("online {}\n", u8::from(self.online));
        for (id, record) in &self.members {
            text += &format!("member {id} {} {}\n", hex(&record.key), record.name);
        }
        for (id, at) in &self.seen {
            text += &format!("seen {id} {at}\n");
        }
        for key in &self.banned {
            text += &format!("banned {}\n", hex(key));
        }
        text
    }
    pub fn from_text(text: &str) -> Option<Self> {
        let mut registry = Self::new("", String::new(), [10, 0, 0]);
        for line in text.lines() {
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            match word {
                "network" => registry.network = tidy(rest),
                "password" => registry.password = String::from_utf8(unhex(rest)?).ok()?,
                "subnet" => registry.subnet = unhex(rest)?.try_into().ok()?,
                "hub" => registry.hub = rest == "1",
                "locked" => registry.locked = rest == "1",
                "approve" => registry.approve = rest == "1",
                "online" => registry.online = rest == "1",
                "member" => {
                    let mut parts = rest.splitn(3, ' ');
                    let id = parts.next()?.parse().ok()?;
                    let key = unhex(parts.next()?)?.try_into().ok()?;
                    let name = tidy(parts.next().unwrap_or(""));
                    registry.members.insert(id, Record { key, name });
                }
                "seen" => {
                    let (id, at) = rest.split_once(' ')?;
                    registry.seen.insert(id.parse().ok()?, at.parse().ok()?);
                }
                "banned" => registry.banned.push(unhex(rest)?.try_into().ok()?),
                "" => {}
                _ => return None,
            }
        }
        Some(registry)
    }
    pub fn load(path: &Path) -> io::Result<Option<Self>> {
        match std::fs::read_to_string(path) {
            Ok(text) => match Self::from_text(&text) {
                Some(registry) => Ok(Some(registry)),
                None => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} is damaged", path.display()),
                )),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_private(path, self.to_text().as_bytes())
    }
}

/// Without telling by the time taken how much of a guess was right.
fn same(given: &str, expected: &str) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"velark-lan password");
    let tag = hmac::sign(&key, expected.as_bytes());
    hmac::verify(&key, given.as_bytes(), tag.as_ref()).is_ok()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// Replace a file in one step, readable by its owner only where the system can say so.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let new = path.with_extension("new");
    let mut options = std::fs::OpenOptions::new();
    // Anew, so that it gets these rights and not those of one left behind.
    let _ = std::fs::remove_file(&new);
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&new)?.write_all(data)?;
    std::fs::rename(&new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    #[test]
    fn password_lock_ban_and_approval() {
        let now = Instant::now();
        let mut r = Registry::new("us", "secret".into(), [10, 1, 2]);
        let (a, b) = ([1; 32], [2; 32]);
        assert_eq!(
            r.decide(&a, "wrong", IP, now),
            Decision::Refuse(Refusal::Password)
        );
        assert_eq!(r.decide(&a, "secret", IP, now), Decision::Admit(1));
        assert_eq!(r.admit(a, "A"), Some(1));
        r.locked = true;
        assert_eq!(
            r.decide(&b, "secret", IP, now),
            Decision::Refuse(Refusal::Locked)
        );
        // A member returns, whatever it says.
        assert_eq!(r.decide(&a, "", IP, now), Decision::Admit(1));
        r.locked = false;
        r.approve = true;
        assert_eq!(r.decide(&b, "secret", IP, now), Decision::Ask);
        assert_eq!(r.ban(a), Some(1));
        assert_eq!(
            r.decide(&a, "secret", IP, now),
            Decision::Refuse(Refusal::Banned)
        );
        r.unban(&a);
        assert_eq!(r.decide(&a, "secret", IP, now), Decision::Ask);
    }

    #[test]
    fn no_two_members_have_one_name() {
        let mut r = Registry::new("us", "secret".into(), [10, 1, 2]);
        r.host = "Hal".into();
        r.admit([1; 32], "Bea");
        r.admit([2; 32], "bea");
        r.admit([3; 32], "hal");
        r.admit([1; 32], "Bea");
        let names: Vec<_> = r.members.values().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["Bea", "bea 2", "hal 2"]);
    }

    #[test]
    fn guessing_stops_being_heard() {
        let now = Instant::now();
        let mut r = Registry::new("us", "secret".into(), [10, 1, 2]);
        for _ in 0..GUESSES {
            r.decide(&[1; 32], "no", IP, now);
        }
        let refused = Decision::Refuse(Refusal::Password);
        assert_eq!(r.decide(&[1; 32], "secret", IP, now), refused);
        let later = now + WINDOW;
        assert_eq!(r.decide(&[1; 32], "secret", IP, later), Decision::Admit(1));
    }

    #[test]
    fn survives_being_written_down() {
        let mut r = Registry::new("the usual", "pass word".into(), [10, 9, 8]);
        r.locked = true;
        r.admit([3; 32], "Cal the second");
        r.ban([4; 32]);
        let again = Registry::from_text(&r.to_text()).unwrap();
        assert_eq!(again.to_text(), r.to_text());
        assert_eq!(again.members, r.members);
        assert!(Registry::from_text("nonsense here").is_none());
    }
}
