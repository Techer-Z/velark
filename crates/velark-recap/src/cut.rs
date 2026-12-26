//! Cuts one speaker's voice into utterances at the pauses.
use std::{collections::VecDeque, time::Duration};

pub const FRAME: usize = 480;
const TICK: Duration = Duration::from_millis(20);
/// So much quiet ends an utterance.
const PAUSE: Duration = Duration::from_millis(600);
/// Frames kept from before the first loud one, so that no first sound is cut off.
const BEFORE: usize = 10;
/// Quiet frames left at the end.
const AFTER: u32 = 10;
/// Fewer loud frames are a click or a cough, on which a model makes up words.
const LEAST_LOUD: u32 = 12;
/// The longest utterance, in samples: 20 s. The model takes 30 s at once.
const LONGEST: usize = 1000 * FRAME;
/// One longer is cut at the quietest place in its last 5 s.
const LOOK_BACK: usize = 250;

pub struct Utterance {
    pub from: Duration,
    pub to: Duration,
    /// At 24 kHz.
    pub audio: Vec<i16>,
}

struct Open {
    from: Duration,
    audio: Vec<i16>,
    loud: u32,
    /// Quiet frames since the last loud one.
    quiet: u32,
}

pub struct Cutter {
    /// How loud it is when nobody speaks.
    floor: f32,
    before: VecDeque<(Duration, Vec<i16>)>,
    open: Option<Open>,
    /// Where the last frame ended.
    pub end: Duration,
}

fn level(frame: &[i16]) -> f32 {
    let sum: f32 = frame.iter().map(|&s| f32::from(s) * f32::from(s)).sum();
    (sum / frame.len().max(1) as f32).sqrt()
}

impl Cutter {
    pub fn new() -> Self {
        Self {
            floor: 100.0,
            before: VecDeque::new(),
            open: None,
            end: Duration::ZERO,
        }
    }

    /// Takes the frame that begins at `at`. Utterances that are over go to `out`.
    pub fn push(&mut self, at: Duration, frame: &[i16], out: &mut Vec<Utterance>) {
        let frame = &frame[..frame.len().min(FRAME)];
        // Nothing may come in a pause.
        self.expire(at, out);
        let gap = at.saturating_sub(self.end);
        let level = level(frame);
        // Down at once and up slowly, so that it finds the quiet between words.
        self.floor = if level < self.floor {
            level
        } else {
            (self.floor * 1.002 + 0.1).min(1000.0)
        };
        let loud = level > (self.floor * 3.0).clamp(150.0, 3000.0);
        self.end = at.saturating_add(TICK);
        match &mut self.open {
            Some(open) => {
                // Frames that are missing within an utterance stay as quiet, to keep its pace.
                let missing = (gap.as_millis() / TICK.as_millis()) as usize;
                let len = open.audio.len() + missing * FRAME;
                open.audio.resize(len, 0);
                open.audio.extend_from_slice(frame);
                if loud {
                    open.loud += 1;
                    open.quiet = 0;
                } else {
                    open.quiet += 1 + missing as u32;
                }
                if TICK * open.quiet >= PAUSE {
                    self.close(out);
                } else if open.audio.len() >= LONGEST {
                    self.split(out);
                }
            }
            None if loud => {
                let from = self.before.front().map_or(at, |b| b.0);
                let mut audio: Vec<i16> = self.before.drain(..).flat_map(|b| b.1).collect();
                audio.extend_from_slice(frame);
                self.open = Some(Open {
                    from,
                    audio,
                    loud: 1,
                    quiet: 0,
                });
            }
            None => {
                if gap >= PAUSE {
                    self.before.clear();
                }
                self.before.push_back((at, frame.to_vec()));
                if self.before.len() > BEFORE {
                    self.before.pop_front();
                }
            }
        }
    }

    /// Whether nothing of an utterance is held.
    pub fn idle(&self) -> bool {
        self.open.is_none()
    }

    /// Ends the utterance if the speaker has been silent till `now`.
    pub fn expire(&mut self, now: Duration, out: &mut Vec<Utterance>) {
        if self.open.is_some() && now.saturating_sub(self.end) >= PAUSE {
            self.close(out);
        }
    }

    pub fn close(&mut self, out: &mut Vec<Utterance>) {
        let Some(mut open) = self.open.take() else {
            return;
        };
        let spare = open.quiet.saturating_sub(AFTER) as usize * FRAME;
        open.audio.truncate(open.audio.len().saturating_sub(spare));
        if open.loud >= LEAST_LOUD {
            out.push(done(open.from, open.audio));
        }
    }

    fn split(&mut self, out: &mut Vec<Utterance>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let frames = open.audio.len() / FRAME;
        let quietest = (frames.saturating_sub(LOOK_BACK)..frames.saturating_sub(5))
            .min_by_key(|&f| level(&open.audio[f * FRAME..(f + 5) * FRAME]) as u32)
            .unwrap_or(frames);
        let at = ((quietest + 3) * FRAME).min(open.audio.len());
        let rest = open.audio.split_off(at);
        let head = std::mem::replace(&mut open.audio, rest);
        let from = open.from;
        open.from = from + length(head.len());
        open.loud = LEAST_LOUD;
        out.push(done(from, head));
    }
}

pub fn length(samples: usize) -> Duration {
    Duration::from_micros(samples as u64 * 1_000_000 / u64::from(crate::RATE))
}

fn done(from: Duration, audio: Vec<i16>) -> Utterance {
    Utterance {
        to: from.saturating_add(length(audio.len())),
        from,
        audio,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(parts: &[(bool, usize)]) -> Vec<Utterance> {
        let (mut cutter, mut out, mut n) = (Cutter::new(), Vec::new(), 0);
        for &(loud, frames) in parts {
            for _ in 0..frames {
                let s = if loud { 4000 } else { 20 };
                let frame: Vec<i16> = (0..FRAME)
                    .map(|i| if i % 40 < 20 { s } else { -s })
                    .collect();
                cutter.push(TICK * n, &frame, &mut out);
                n += 1;
            }
        }
        cutter.close(&mut out);
        out
    }

    #[test]
    fn cuts_at_pauses_and_drops_clicks() {
        let out = run(&[
            (false, 50),
            (true, 100),
            (false, 50),
            (true, 3),
            (false, 50),
            (true, 50),
        ]);
        assert_eq!(out.len(), 2);
        // With the frames before the first loud one.
        assert_eq!(out[0].from, Duration::from_millis(800));
        assert_eq!(out[0].audio.len(), (10 + 100 + 10) * FRAME);
    }

    #[test]
    fn a_long_speech_is_cut() {
        let out = run(&[(true, 2600)]);
        assert!(out.len() >= 3);
        assert!(out.iter().all(|u| u.audio.len() <= LONGEST));
        assert_eq!(
            out.iter().map(|u| u.audio.len()).sum::<usize>(),
            2600 * FRAME
        );
    }
}
