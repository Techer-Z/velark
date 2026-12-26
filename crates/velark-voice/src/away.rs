//! Be right back: who has stepped away, and whose voice may go into the recap of what they
//! missed meanwhile.
//!
//! The recap is made on the computer of who is away, from the voices that come there anyway.
//! Everybody is told before it takes anything of them, and can stay out: a voice is only used
//! once the program of that person has answered that its user was told. Older programs do not
//! answer, so their users never are in it. Whoever says no later is also taken out of what was
//! made until then.
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};

/// The first byte of our messages, which go the way of those about files.
const AWAY: u8 = 0x30;
const MAY: u8 = 0x31;
/// Who learns of it later than that was not there when it happened.
const LIVE: Duration = Duration::from_secs(3);
/// So many absences are remembered with what the user said about their recap.
const MOST_ANSWERS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Message {
    /// Of who sends it: that they are away since then, or back.
    Away {
        /// Names this absence.
        id: u32,
        away: bool,
        /// Whether there will be a recap.
        recap: bool,
        since: Duration,
    },
    /// Whether our voice may go into the recap of that absence of yours.
    May { id: u32, yes: bool },
}
impl Message {
    pub fn write(&self) -> Vec<u8> {
        match *self {
            Self::Away {
                id,
                away,
                recap,
                since,
            } => {
                let mut out = vec![AWAY];
                out.extend(id.to_be_bytes());
                out.push(u8::from(away) | u8::from(recap) << 1);
                let since = u32::try_from(since.as_millis()).unwrap_or(u32::MAX);
                out.extend(since.to_be_bytes());
                out
            }
            Self::May { id, yes } => {
                let mut out = vec![MAY];
                out.extend(id.to_be_bytes());
                out.push(yes.into());
                out
            }
        }
    }
    /// `None` if it is about something else, or nonsense.
    pub fn read(body: &[u8]) -> Option<Self> {
        let (&kind, rest) = body.split_first()?;
        let (id, rest) = rest.split_first_chunk()?;
        let id = u32::from_be_bytes(*id);
        match (kind, rest) {
            (AWAY, &[bits, a, b, c, d]) => Some(Self::Away {
                id,
                away: bits & 1 != 0,
                recap: bits & 2 != 0,
                since: Duration::from_millis(u32::from_be_bytes([a, b, c, d]).into()),
            }),
            // Only a plain yes is one.
            (MAY, &[yes]) => Some(Self::May { id, yes: yes == 1 }),
            _ => None,
        }
    }
}

/// What a recap is made from.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// We have stepped away.
    Began,
    /// 20 ms of the voice of somebody who may be in it. `at` counts from `Began`.
    Voice {
        name: String,
        at: Duration,
        sound: Box<[i16; crate::sound::FRAME]>,
    },
    /// Take everything of this person out again, also what is already written down.
    Forget(String),
    /// The connection was gone, so nobody was heard.
    Gap { from: Duration, to: Duration },
    /// We are back, or have left the room.
    Over { at: Duration },
}
/// Takes what a recap is made from. It is called where the network is served, so it must
/// never wait.
#[derive(Clone)]
pub struct Recorder(pub Arc<dyn Fn(Heard) + Send + Sync>);
impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Recorder")
    }
}

/// How it is with somebody else, for the user.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Here,
    /// `ours` is whether our voice is in their recap, if they make one.
    Away {
        since: Instant,
        ours: Option<bool>,
    },
}

/// Our own absence.
struct Ours {
    id: u32,
    since: Instant,
    /// Whether a recap is made.
    recap: bool,
    /// Who has answered for this absence, and how.
    may: BTreeMap<u32, bool>,
    /// Who was told.
    told: BTreeSet<u32>,
    /// Since when nobody is heard.
    lost: Option<Instant>,
}
struct Theirs {
    id: u32,
    recap: bool,
    since: Instant,
}

/// Who is away, ourselves included.
pub struct Presence {
    recorder: Option<Recorder>,
    /// The user wants to be in nobody's recap.
    never: bool,
    ours: Option<Ours>,
    others: BTreeMap<u32, Theirs>,
    /// The recaps that the user has said no to. Kept over a lost connection.
    refused: BTreeSet<u32>,
    /// And those that they said yes to by hand, which counts more than `never`.
    agreed: BTreeSet<u32>,
}
impl Presence {
    pub fn new(recorder: Option<Recorder>, never: bool) -> Self {
        Self {
            recorder,
            never,
            ours: None,
            others: BTreeMap::new(),
            refused: BTreeSet::new(),
            agreed: BTreeSet::new(),
        }
    }
    fn record(&self, heard: Heard) {
        if let Some(recorder) = &self.recorder {
            (recorder.0)(heard);
        }
    }

    // ---- ourselves ----

    pub fn is_away(&self) -> bool {
        self.ours.is_some()
    }
    /// Whether voices go into a recap right now.
    pub fn records(&self) -> bool {
        self.ours.as_ref().is_some_and(|ours| ours.recap)
    }
    /// `id` has to be another each time. Returns whether there will be a recap.
    pub fn leave(&mut self, id: u32, recap: bool, now: Instant) -> bool {
        let recap = recap && self.recorder.is_some();
        self.ours = Some(Ours {
            id,
            since: now,
            recap,
            may: BTreeMap::new(),
            told: BTreeSet::new(),
            lost: None,
        });
        if recap {
            self.record(Heard::Began);
        }
        recap
    }
    /// What to tell everybody, if we were away.
    pub fn come_back(&mut self, now: Instant) -> Option<Message> {
        // First of all, so that nothing more is taken.
        let ours = self.ours.take()?;
        let at = now.saturating_duration_since(ours.since);
        if ours.recap {
            if let Some(lost) = ours.lost {
                let from = lost.saturating_duration_since(ours.since);
                self.record(Heard::Gap { from, to: at });
            }
            self.record(Heard::Over { at });
        }
        Some(Message::Away {
            id: ours.id,
            away: false,
            recap: false,
            since: at,
        })
    }
    /// What to tell this person, if they do not know yet that we are away. To be asked once
    /// they can read it.
    pub fn news_for(&mut self, member: u32, now: Instant) -> Option<Message> {
        let ours = self.ours.as_mut()?;
        ours.told.insert(member).then(|| Message::Away {
            id: ours.id,
            away: true,
            recap: ours.recap,
            since: now.saturating_duration_since(ours.since),
        })
    }
    /// Their answer. `name` is who they are.
    pub fn answered(&mut self, member: u32, name: &str, id: u32, yes: bool) {
        let Some(ours) = self.ours.as_mut().filter(|ours| ours.id == id) else {
            // It may be a recap of before, which the user has not thrown away yet. A no
            // counts for that one as well.
            if !yes {
                self.record(Heard::Forget(name.to_owned()));
            }
            return;
        };
        ours.may.insert(member, yes);
        if !yes {
            self.record(Heard::Forget(name.to_owned()));
        }
    }
    /// A frame of somebody was played. Taken only from who may be in the recap.
    pub fn heard(&self, member: u32, name: &str, sound: &[i16; crate::sound::FRAME], now: Instant) {
        let Some(ours) = self.ours.as_ref().filter(|ours| ours.recap) else {
            return;
        };
        if ours.may.get(&member) == Some(&true) {
            self.record(Heard::Voice {
                name: name.to_owned(),
                at: now.saturating_duration_since(ours.since),
                sound: Box::new(*sound),
            });
        }
    }

    // ---- the others ----

    /// Somebody says that they are away or back. Returns how it is with them now, whether it
    /// has just happened, and what to answer.
    pub fn told(
        &mut self,
        member: u32,
        (id, away, recap, since): (u32, bool, bool, Duration),
        now: Instant,
    ) -> (State, bool, Option<Message>) {
        if !away {
            let was = self.others.remove(&member).is_some();
            return (State::Here, was, None);
        }
        let live = since < LIVE && self.others.get(&member).is_none_or(|t| t.id != id);
        let since = now.checked_sub(since).unwrap_or(now);
        self.others.insert(member, Theirs { id, recap, since });
        let answer = recap.then(|| Message::May {
            id,
            yes: self.takes_part(id),
        });
        (self.state(member), live, answer)
    }
    fn takes_part(&self, id: u32) -> bool {
        self.agreed.contains(&id) || (!self.never && !self.refused.contains(&id))
    }
    pub fn state(&self, member: u32) -> State {
        match self.others.get(&member) {
            None => State::Here,
            Some(theirs) => State::Away {
                since: theirs.since,
                ours: theirs.recap.then(|| self.takes_part(theirs.id)),
            },
        }
    }
    /// Whether our voice may be in the recap of this person. Returns what to tell them.
    pub fn take_part(&mut self, member: u32, yes: bool) -> Option<Message> {
        let id = self.others.get(&member).filter(|t| t.recap)?.id;
        let (to, from) = if yes {
            (&mut self.agreed, &mut self.refused)
        } else {
            (&mut self.refused, &mut self.agreed)
        };
        from.remove(&id);
        if to.len() == MOST_ANSWERS {
            to.pop_first();
        }
        to.insert(id);
        Some(Message::May { id, yes })
    }

    // ---- coming and going ----

    pub fn left(&mut self, member: u32) {
        self.others.remove(&member);
        if let Some(ours) = &mut self.ours {
            ours.may.remove(&member);
            ours.told.remove(&member);
        }
    }
    /// The connection is gone, and with it everybody's number.
    pub fn lost(&mut self, now: Instant) {
        self.others.clear();
        if let Some(ours) = &mut self.ours {
            ours.may.clear();
            ours.told.clear();
            ours.lost.get_or_insert(now);
        }
    }
    pub fn found_again(&mut self, now: Instant) {
        let Some(ours) = &mut self.ours else { return };
        let since = ours.since;
        if let Some(lost) = ours.lost.take()
            && ours.recap
        {
            self.record(Heard::Gap {
                from: lost.saturating_duration_since(since),
                to: now.saturating_duration_since(since),
            });
        }
    }
}
impl Drop for Presence {
    /// Leaving the room ends it as well.
    fn drop(&mut self) {
        self.come_back(Instant::now());
    }
}

#[cfg(test)]
mod tests;
