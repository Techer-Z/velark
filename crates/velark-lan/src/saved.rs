//! What a computer keeps of a network in a directory, to be in it again with nothing typed:
//! the file `network` of a host, or `join` of a member. They hold the password, so like the
//! keys they are readable by their owner only where the system can say so.
use crate::{
    invite::Invite,
    registry::{Registry, hex, unhex, write_private},
    wire::tidy,
};
use std::{io, path::Path};

/// The membership of one network, as a member keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Joined {
    pub invite: Invite,
    pub password: String,
    pub online: bool,
    /// The host has yet to hear that we left.
    pub leaving: bool,
    pub id: u8,
    pub subnet: [u8; 3],
    pub network: String,
    pub name: String,
}

impl Joined {
    fn to_text(&self) -> String {
        format!(
            "invite {}\npassword {}\nonline {}\nleaving {}\nid {}\nsubnet {}\nnetwork {}\nname {}\n",
            self.invite,
            hex(self.password.as_bytes()),
            u8::from(self.online),
            u8::from(self.leaving),
            self.id,
            hex(&self.subnet),
            self.network,
            self.name,
        )
    }
    fn from_text(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let mut value = |word: &str| {
            let (found, rest) = lines.next()?.split_once(' ')?;
            (found == word).then_some(rest)
        };
        Some(Self {
            invite: value("invite")?.parse().ok()?,
            password: String::from_utf8(unhex(value("password")?)?).ok()?,
            online: value("online")? == "1",
            leaving: value("leaving")? == "1",
            id: value("id")?.parse().ok().filter(|&id| id > 0)?,
            subnet: unhex(value("subnet")?)?.try_into().ok()?,
            network: tidy(value("network")?),
            name: tidy(value("name")?),
        })
    }
    pub fn load(state: &Path) -> io::Result<Option<Self>> {
        let file = state.join("join");
        match std::fs::read_to_string(&file) {
            Ok(text) => Self::from_text(&text).map(Some).ok_or_else(|| {
                let text = format!("{} is damaged", file.display());
                io::Error::new(io::ErrorKind::InvalidData, text)
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub fn save(&self, state: &Path) -> io::Result<()> {
        write_private(&state.join("join"), self.to_text().as_bytes())
    }
    pub fn delete(state: &Path) {
        let _ = std::fs::remove_file(state.join("join"));
    }
}

/// What a directory holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub network: String,
    pub hosting: bool,
    pub online: bool,
    /// We left, and the host has yet to hear it.
    pub leaving: bool,
    pub subnet: [u8; 3],
}

/// The network kept in `state`, if one is.
pub fn kept(state: &Path) -> io::Result<Option<Kept>> {
    if let Some(registry) = Registry::load(&state.join("network"))? {
        return Ok(Some(Kept {
            network: registry.network,
            hosting: true,
            online: registry.online,
            leaving: false,
            subnet: registry.subnet,
        }));
    }
    Ok(Joined::load(state)?.map(|joined| Kept {
        network: joined.network,
        hosting: false,
        online: joined.online,
        leaving: joined.leaving,
        subnet: joined.subnet,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_membership_survives_being_written_down() {
        let joined = Joined {
            invite: Invite {
                addresses: vec!["192.0.2.7:7700".parse().unwrap()],
                key: [5; 32],
                password: "pw".into(),
            },
            password: "another one".into(),
            online: false,
            leaving: true,
            id: 4,
            subnet: [10, 1, 2],
            network: "the usual".into(),
            name: String::new(),
        };
        assert_eq!(Joined::from_text(&joined.to_text()), Some(joined.clone()));
        let text = joined.to_text();
        assert_eq!(Joined::from_text(&text[..text.len() / 2]), None);
    }
}
