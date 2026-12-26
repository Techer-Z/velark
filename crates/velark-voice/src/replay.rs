//! What the network lost of a voice, fetched again from who said it.
//!
//! Everybody keeps the last minute of what they sent, as it was sent, in memory only. Who
//! misses a part of it asks for the numbers of those frames. They come beside the chat, never
//! through the live voice, and only to who was meant to hear them in the first place.
use crate::{
    codec::Ear,
    sound::{FRAME, PACKED, unpack},
};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    time::{Duration, Instant},
};
use velark_kit::{MemberId, StreamId};

/// Frames of 20 ms in a second.
const SECOND: u32 = 50;
/// How much of our own voice is kept.
pub const KEPT: u32 = 60 * SECOND;
/// The mixer bridges a few lost frames so that nobody notices. From here on words are missing.
const WORTH: u32 = 5;
/// What is played before and after a gap, or nobody could tell what the words belong to.
const AROUND: u32 = SECOND / 2;
/// Gaps closer than this are one.
const CLOSE: u32 = 2 * AROUND;
/// The longest clip.
const LONGEST: u32 = 30 * SECOND;
/// Frames in one answer, less than 10 kB, so that the chat is not held up behind it.
const PART: u32 = 40;
/// Questions on the way at once: over 3 s of voice for each round trip.
const ON_THE_WAY: usize = 4;
/// Somebody who answers nothing for so long has a program that knows nothing of this.
const PATIENCE: Duration = Duration::from_secs(5);
/// How many frames a second one person may ask for in the long run.
const REFILL: u32 = 2 * SECOND;
/// The most voices watched for gaps, as a room can make up any number of them.
const MOST_VOICES: usize = 512;
/// The most gaps remembered of a voice.
const MOST_GAPS: usize = 64;

/// The first byte of our messages. Those about files begin with less.
const ASK: u8 = 0x20;
const PARTS: u8 = 0x21;

#[derive(Debug, PartialEq)]
pub enum Message {
    /// Give me these frames of that stream of yours.
    Ask {
        run: u32,
        stream: u32,
        first: u32,
        count: u32,
    },
    /// The frames from `first` on. Empty where there is none any more.
    Part {
        run: u32,
        first: u32,
        frames: Vec<Vec<u8>>,
    },
}
impl Message {
    pub fn write(&self) -> Vec<u8> {
        let mut out = vec![];
        match self {
            Self::Ask {
                run,
                stream,
                first,
                count,
            } => {
                out.push(ASK);
                for number in [run, stream, first, count] {
                    out.extend(number.to_be_bytes());
                }
            }
            Self::Part { run, first, frames } => {
                out.push(PARTS);
                out.extend(run.to_be_bytes());
                out.extend(first.to_be_bytes());
                for frame in frames {
                    // None is longer than `PACKED`.
                    out.push(frame.len() as u8);
                    out.extend(frame);
                }
            }
        }
        out
    }
    /// `None` if it is about something else, or nonsense.
    pub fn read(body: &[u8]) -> Option<Self> {
        let (&kind, rest) = body.split_first()?;
        let mut rest = rest;
        let mut number = || {
            let (number, after) = rest.split_first_chunk()?;
            rest = after;
            Some(u32::from_be_bytes(*number))
        };
        match kind {
            ASK => Some(Self::Ask {
                run: number()?,
                stream: number()?,
                first: number()?,
                count: number()?,
            }),
            PARTS => {
                let (run, first) = (number()?, number()?);
                let mut frames = vec![];
                while let Some((&len, after)) = rest.split_first() {
                    let (frame, after) = after.split_at_checked(len.into())?;
                    if frames.len() == PART as usize {
                        return None;
                    }
                    frames.push(frame.to_vec());
                    rest = after;
                }
                Some(Self::Part { run, first, frames })
            }
            _ => None,
        }
    }
}

// ---- who speaks ----

struct Listener {
    /// The first frame that was for them.
    since: u32,
    /// How many frames they may still ask for, and when that was counted.
    left: u32,
    at: Instant,
}

/// The last minute of our own voice.
#[derive(Default)]
pub struct Spoken {
    stream: u32,
    /// Numbers and frames, one after the other.
    frames: VecDeque<(u32, Vec<u8>)>,
    listeners: BTreeMap<u32, Listener>,
}
impl Spoken {
    /// Remember what is being sent. `listeners` are those who can hear it.
    pub fn sent(
        &mut self,
        stream: u32,
        number: u32,
        frame: &[u8],
        listeners: impl Iterator<Item = u32>,
        now: Instant,
    ) {
        if stream != self.stream {
            self.clear();
            self.stream = stream;
        }
        for member in listeners {
            self.listeners.entry(member).or_insert(Listener {
                since: number,
                left: KEPT,
                at: now,
            });
        }
        if self.frames.len() == KEPT as usize {
            self.frames.pop_front();
        }
        self.frames.push_back((number, frame.to_vec()));
    }
    pub fn left(&mut self, member: u32) {
        self.listeners.remove(&member);
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// What `member` gets. With no frames at all if none of it is for them, or they ask for
    /// more than anybody could have missed.
    pub fn give(
        &mut self,
        member: u32,
        (run, stream, first, count): (u32, u32, u32, u32),
        now: Instant,
    ) -> Message {
        let nothing = Message::Part {
            run,
            first,
            frames: vec![],
        };
        let Some(listener) = self.listeners.get_mut(&member) else {
            return nothing;
        };
        let passed = now.saturating_duration_since(listener.at).as_secs();
        if passed > 0 {
            let more = u32::try_from(passed).unwrap_or(KEPT).saturating_mul(REFILL);
            listener.left = listener.left.saturating_add(more).min(KEPT);
            listener.at = now;
        }
        if stream != self.stream || count > PART || listener.left < count {
            return nothing;
        }
        listener.left -= count;
        let Some(&(oldest, _)) = self.frames.front() else {
            return nothing;
        };
        let since = listener.since;
        let frames: Vec<_> = (0..count)
            .map(|n| {
                let number = first.wrapping_add(n);
                let entitled = (number.wrapping_sub(since) as i32) >= 0;
                let at = number.wrapping_sub(oldest) as usize;
                // Every number was sent, so the place follows from it. Checked all the same.
                match self.frames.get(at) {
                    Some((found, frame)) if entitled && *found == number => frame.clone(),
                    _ => vec![],
                }
            })
            .collect();
        if frames.iter().all(Vec::is_empty) {
            return nothing;
        }
        Message::Part { run, first, frames }
    }
}

// ---- who listens ----

/// Frames that did not come in time, and maybe a few between them that did.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Gap {
    first: u32,
    /// The one after the last.
    end: u32,
    lost: u32,
    at: Instant,
}
struct Watched {
    last: u32,
    gaps: VecDeque<Gap>,
}

/// What to fetch of whom.
struct Fetch {
    run: u32,
    member: MemberId,
    /// The first frame and how many, still to be asked for.
    parts: VecDeque<(u32, u32)>,
    /// Asked for, in the order in which it is answered.
    asked: VecDeque<(u32, u32)>,
    stream: u32,
    ear: Option<Box<Ear>>,
    /// The number after the last frame that was played.
    next: Option<u32>,
    got: bool,
    since: Instant,
}

/// What a part brought.
#[derive(Debug, PartialEq)]
pub enum Came {
    /// Sound to play after what came before.
    Sound(Vec<i16>),
    /// It was not one that we wait for.
    Nothing,
}
/// How a fetch ended.
#[derive(Debug, PartialEq)]
pub enum Ended {
    Whole,
    /// They have nothing of it any more, or do not give it.
    Expired,
    Silent,
}

#[derive(Default)]
pub struct Missed {
    voices: HashMap<(MemberId, StreamId), Watched>,
    fetch: Option<Fetch>,
    runs: u32,
}
impl Missed {
    /// This frame is played now, so those before it will not be any more.
    pub fn played(&mut self, from: (MemberId, StreamId), number: u32, now: Instant) {
        if self.voices.len() >= MOST_VOICES && !self.voices.contains_key(&from) {
            return;
        }
        let watched = self.voices.entry(from).or_insert_with(|| Watched {
            last: number.wrapping_sub(1),
            gaps: VecDeque::new(),
        });
        let ahead = number.wrapping_sub(watched.last);
        if ahead == 0 || ahead > u32::MAX / 2 {
            return;
        }
        let (first, lost) = (watched.last.wrapping_add(1), ahead - 1);
        watched.last = number;
        // Nobody has what is older than that, and no line is gone for so long.
        if lost == 0 || lost > KEPT {
            return;
        }
        match watched.gaps.back_mut() {
            Some(gap) if first.wrapping_sub(gap.end) <= CLOSE => {
                (gap.end, gap.at) = (number, now);
                gap.lost += lost;
            }
            _ => {
                if watched.gaps.len() == MOST_GAPS {
                    watched.gaps.pop_front();
                }
                watched.gaps.push_back(Gap {
                    first,
                    end: number,
                    lost,
                    at: now,
                });
            }
        }
    }
    /// The stream is over, but what was missed of it can still be had.
    pub fn left(&mut self, member: MemberId) {
        self.voices.retain(|(m, _), _| *m != member);
        self.fetch.take_if(|f| f.member == member);
    }
    pub fn clear(&mut self) {
        self.voices.clear();
        self.fetch = None;
    }

    fn forget_old(&mut self, now: Instant) {
        // A little less than it is kept, so that what is offered is still there.
        let lasts = Duration::from_secs(u64::from(KEPT / SECOND) - 5);
        for watched in self.voices.values_mut() {
            watched.gaps.retain(|gap| now < gap.at + lasts);
        }
    }
    /// How much is missing of whom, where it is worth hearing.
    pub fn worth(&mut self, now: Instant) -> BTreeMap<u32, Duration> {
        self.forget_old(now);
        let mut worth = BTreeMap::new();
        for ((member, _), watched) in &self.voices {
            let lost: u32 = watched
                .gaps
                .iter()
                .filter(|g| g.lost >= WORTH)
                .map(|g| g.lost)
                .sum();
            if lost > 0 {
                *worth.entry(member.get()).or_default() += Duration::from_millis(20) * lost;
            }
        }
        worth
    }

    /// Fetch what is missing of `member`. False if nothing is, or we are at it already.
    pub fn fetch(&mut self, member: MemberId, now: Instant) -> bool {
        self.forget_old(now);
        if self.fetch.is_some() {
            return false;
        }
        // One stream at a time: a person has one, except in the moment of coming back.
        let voices = self.voices.iter_mut().filter(|((m, _), _)| *m == member);
        let newest = |w: &Watched| {
            w.gaps
                .iter()
                .filter(|g| g.lost >= WORTH)
                .map(|g| g.at)
                .max()
        };
        let best = voices.max_by_key(|(_, w)| newest(w));
        let Some(((_, stream), watched)) = best else {
            return false;
        };
        let mut spans: Vec<(u32, u32)> = vec![];
        for gap in watched.gaps.drain(..).filter(|g| g.lost >= WORTH) {
            let first = gap.first.wrapping_sub(AROUND);
            let len = gap.end.wrapping_sub(gap.first).min(LONGEST) + 2 * AROUND;
            match spans.last_mut() {
                // What surrounds two gaps may overlap.
                Some((start, long)) if first.wrapping_sub(*start) <= *long => {
                    *long = first.wrapping_sub(*start) + len;
                }
                _ => spans.push((first, len)),
            }
        }
        // The newest, if it is too much.
        let mut left = LONGEST;
        let mut parts = VecDeque::new();
        for (first, len) in spans.into_iter().rev() {
            let take = len.min(left);
            left -= take;
            let first = first.wrapping_add(len - take);
            let mut done = take;
            while done > 0 {
                let count = (done - 1) % PART + 1;
                done -= count;
                parts.push_front((first.wrapping_add(done), count));
            }
        }
        if parts.is_empty() {
            return false;
        }
        self.runs = self.runs.wrapping_add(1);
        self.fetch = Some(Fetch {
            run: self.runs,
            member,
            parts,
            asked: VecDeque::new(),
            stream: stream.get().into(),
            ear: None,
            next: None,
            got: false,
            since: now,
        });
        true
    }
    pub fn stop(&mut self) {
        self.fetch = None;
    }
    pub fn is_fetching(&self) -> bool {
        self.fetch.is_some()
    }
    /// The next questions, and to whom.
    pub fn questions(&mut self) -> Vec<(u32, Message)> {
        let mut out = vec![];
        let Some(fetch) = &mut self.fetch else {
            return out;
        };
        while fetch.asked.len() < ON_THE_WAY
            && let Some((first, count)) = fetch.parts.pop_front()
        {
            fetch.asked.push_back((first, count));
            let ask = Message::Ask {
                run: fetch.run,
                stream: fetch.stream,
                first,
                count,
            };
            out.push((fetch.member.get(), ask));
        }
        out
    }
    /// An answer. They come in the order of the questions.
    pub fn came(
        &mut self,
        member: MemberId,
        run: u32,
        first: u32,
        frames: Vec<Vec<u8>>,
        now: Instant,
    ) -> Came {
        let Some(fetch) = &mut self.fetch else {
            return Came::Nothing;
        };
        let expected = fetch
            .asked
            .front()
            .is_some_and(|(at, count)| *at == first && frames.len() <= *count as usize);
        if (fetch.member, fetch.run) != (member, run) || !expected {
            return Came::Nothing;
        }
        fetch.asked.pop_front();
        fetch.since = now;
        let mut sound = vec![];
        for (n, frame) in frames.iter().enumerate() {
            if frame.is_empty() {
                continue;
            }
            let number = first.wrapping_add(n as u32);
            // A breath between two parts that do not belong together.
            if fetch.next.is_some_and(|next| next != number) {
                sound.extend([0; 10 * FRAME]);
            }
            let samples = if frame.len() == PACKED {
                unpack(frame)
            } else {
                if fetch.ear.is_none() {
                    fetch.ear = Ear::new(number).map(Box::new);
                }
                fetch.ear.as_mut().and_then(|e| e.unpack(number, frame))
            };
            sound.extend(samples.unwrap_or([0; FRAME]));
            fetch.next = Some(number.wrapping_add(1));
            fetch.got = true;
        }
        Came::Sound(sound)
    }
    /// Whether it is over, and how.
    pub fn ended(&mut self, now: Instant) -> Option<Ended> {
        let fetch = self.fetch.as_ref()?;
        let ended = if fetch.parts.is_empty() && fetch.asked.is_empty() {
            if fetch.got {
                Ended::Whole
            } else {
                Ended::Expired
            }
        } else if now >= fetch.since + PATIENCE {
            Ended::Silent
        } else {
            return None;
        };
        self.fetch = None;
        Some(ended)
    }
    pub fn next_tick(&self) -> Option<Instant> {
        self.fetch.as_ref().map(|fetch| fetch.since + PATIENCE)
    }
}

#[cfg(test)]
mod tests;
