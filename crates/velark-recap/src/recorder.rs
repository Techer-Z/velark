//! Takes the voices and has them written down on a thread of its own.
use crate::{
    Gap, Line, MODEL_RATE, Speech, Transcript, Why, clean,
    cut::{Cutter, Utterance, length},
};
use std::{
    collections::{HashMap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};
use thread_priority::{ThreadPriority, set_current_thread_priority};

/// What is kept at most. Memory is bounded by these, however long one is away.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Speech that may wait for the model, 48 KB a second. What is older is left out.
    pub backlog: Duration,
    /// Speakers at once.
    pub speakers: usize,
    /// Lines of the transcript, the newest.
    pub lines: usize,
    /// How long `finish` works on what waits.
    pub finish_within: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            backlog: Duration::from_secs(5 * 60),
            speakers: 32,
            lines: 10_000,
            finish_within: Duration::from_secs(60),
        }
    }
}

/// Stretches that are missing, before they are thrown together.
const MOST_GAPS: usize = 100;
/// Of a name and of a line, in characters.
const LONGEST_NAME: usize = 64;
const LONGEST_LINE: usize = 1000;

struct Speaker {
    name: Arc<str>,
    cutter: Cutter,
}

struct Waiting {
    id: u64,
    name: Arc<str>,
    utterance: Utterance,
}

#[derive(Default)]
struct State {
    speakers: HashMap<u64, Speaker>,
    waiting: VecDeque<Waiting>,
    /// Samples in `waiting`.
    samples: usize,
    lines: VecDeque<Line>,
    gaps: Vec<Gap>,
    /// Whose utterance the model has, `None` if it was forgotten meanwhile.
    working: Option<u64>,
    /// Set by `finish`: when to give up.
    closing: Option<Instant>,
    dropped: bool,
}

struct Shared {
    state: Mutex<State>,
    more: Condvar,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Recorder {
    shared: Arc<Shared>,
    limits: Limits,
    worker: Option<thread::JoinHandle<()>>,
    cut: Vec<Utterance>,
}

impl Recorder {
    pub fn new(limits: Limits, speech: impl Speech + 'static) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            more: Condvar::new(),
        });
        let (theirs, lines) = (shared.clone(), limits.lines);
        let worker = thread::Builder::new()
            .name("recap".into())
            .spawn(move || work(&theirs, speech, lines));
        Self {
            shared,
            limits,
            worker: worker.ok(),
            cut: Vec::new(),
        }
    }

    /// One frame of 20 ms at 24 kHz of one speaker, which began at `at`. Never waits for the
    /// model: the lock it takes is never held while that works.
    pub fn push(&mut self, speaker_id: u64, name: &str, at: Duration, frame: &[i16]) {
        let mut state = self.shared.lock();
        // Who stopped sending has finished speaking.
        let before = state.waiting.len();
        let mut closed = Vec::new();
        for (&id, speaker) in &mut state.speakers {
            if id != speaker_id {
                speaker.cutter.expire(at, &mut self.cut);
                closed.extend(self.cut.drain(..).map(|u| (id, speaker.name.clone(), u)));
            }
        }
        for (id, name, utterance) in closed {
            state.wait(id, name, utterance, self.limits.backlog);
        }
        if !state.speakers.contains_key(&speaker_id) && state.speakers.len() >= self.limits.speakers
        {
            // Makes room of who is silent longest; over hours many come and go.
            let silent = state.speakers.iter().filter(|s| s.1.cutter.idle());
            if let Some(&id) = silent.min_by_key(|s| s.1.cutter.end).map(|s| s.0) {
                state.speakers.remove(&id);
            }
        }
        if !state.speakers.contains_key(&speaker_id) && state.speakers.len() >= self.limits.speakers
        {
            let name = shortened(name, LONGEST_NAME);
            state.gap(speaker_id, &name, at, at, Why::TooMuch);
            return;
        }
        let speaker = state.speakers.entry(speaker_id).or_insert_with(|| Speaker {
            name: shortened(name, LONGEST_NAME).into(),
            cutter: Cutter::new(),
        });
        speaker.cutter.push(at, frame, &mut self.cut);
        let name = speaker.name.clone();
        for utterance in self.cut.drain(..) {
            state.wait(speaker_id, name.clone(), utterance, self.limits.backlog);
        }
        if state.waiting.len() != before {
            self.shared.more.notify_one();
        }
    }

    /// The speaker does not want to be in it: drops their voice and their lines, at once.
    /// What the model has in hand is thrown away when it is done.
    pub fn forget(&mut self, speaker_id: u64) {
        let mut state = self.shared.lock();
        state.speakers.remove(&speaker_id);
        state.waiting.retain(|w| w.id != speaker_id);
        state.samples = state.waiting.iter().map(|w| w.utterance.audio.len()).sum();
        state.lines.retain(|l| l.speaker_id != speaker_id);
        state.gaps.retain(|g| g.speaker_id != speaker_id);
        if state.working == Some(speaker_id) {
            state.working = None;
        }
    }

    /// Speech that waits for the model.
    pub fn backlog(&self) -> Duration {
        length(self.shared.lock().samples)
    }

    /// Writes down what waits, and gives the transcript. It takes as long as that does, at
    /// most about `Limits::finish_within`: call it where waiting is fine.
    pub fn finish(mut self) -> Transcript {
        {
            let mut state = self.shared.lock();
            let mut closed = Vec::new();
            for (&id, speaker) in &mut state.speakers {
                speaker.cutter.close(&mut self.cut);
                closed.extend(self.cut.drain(..).map(|u| (id, speaker.name.clone(), u)));
            }
            closed.sort_by_key(|c| c.2.from);
            for (id, name, utterance) in closed {
                state.wait(id, name, utterance, self.limits.backlog);
            }
            state.closing = Some(Instant::now() + self.limits.finish_within);
        }
        self.shared.more.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let mut state = self.shared.lock();
        // The worker is gone early only if it could not start.
        while let Some(w) = state.waiting.pop_front() {
            state.gap(w.id, &w.name, w.utterance.from, w.utterance.to, Why::Failed);
        }
        let mut lines: Vec<Line> = state.lines.drain(..).collect();
        lines.sort_by_key(|l| l.at);
        Transcript {
            lines,
            gaps: std::mem::take(&mut state.gaps),
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.dropped = true;
        state.waiting.clear();
        state.speakers.clear();
        state.lines.clear();
        self.shared.more.notify_one();
    }
}

impl State {
    fn wait(&mut self, id: u64, name: Arc<str>, utterance: Utterance, most: Duration) {
        self.samples += utterance.audio.len();
        self.waiting.push_back(Waiting {
            id,
            name,
            utterance,
        });
        // The oldest goes: on return the newest is worth the most.
        while length(self.samples) > most {
            let Some(w) = self.waiting.pop_front() else {
                break;
            };
            self.samples -= w.utterance.audio.len();
            self.gap(
                w.id,
                &w.name,
                w.utterance.from,
                w.utterance.to,
                Why::TooSlow,
            );
        }
    }

    fn gap(&mut self, id: u64, name: &str, from: Duration, to: Duration, why: Why) {
        let near = Duration::from_secs(10);
        let same = self.gaps.iter_mut().rev().find(|g| {
            g.speaker_id == id && g.why == why && from <= g.to + near && g.from <= to + near
        });
        if let Some(gap) = same {
            gap.from = gap.from.min(from);
            gap.to = gap.to.max(to);
        } else if self.gaps.len() < MOST_GAPS {
            self.gaps.push(Gap {
                speaker_id: id,
                speaker: name.to_string(),
                from,
                to,
                why,
            });
        } else if let Some(last) = self.gaps.last_mut() {
            last.speaker = "several people".to_string();
            last.to = last.to.max(to);
        }
    }
}

fn shortened(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

fn work(shared: &Shared, mut speech: impl Speech, most_lines: usize) {
    // The call and whatever else runs go first. Not every system lets us.
    let _ = set_current_thread_priority(ThreadPriority::Min);
    let mut state = shared.lock();
    loop {
        if state.dropped {
            return;
        }
        if state.closing.is_some_and(|by| Instant::now() >= by) {
            while let Some(w) = state.waiting.pop_front() {
                state.gap(
                    w.id,
                    &w.name,
                    w.utterance.from,
                    w.utterance.to,
                    Why::TooSlow,
                );
            }
            state.samples = 0;
        }
        let Some(w) = state.waiting.pop_front() else {
            if state.closing.is_some() {
                return;
            }
            state = shared
                .more
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        state.samples -= w.utterance.audio.len();
        state.working = Some(w.id);
        drop(state);
        let (from, to) = (w.utterance.from, w.utterance.to);
        let audio = resample(&w.utterance.audio);
        drop(w.utterance);
        // A model that panics must not take the rest of the call with it.
        let heard = catch_unwind(AssertUnwindSafe(|| speech.transcribe(&audio)));
        state = shared.lock();
        if state.working.take() != Some(w.id) {
            continue;
        }
        let Ok(Ok(heard)) = heard else {
            state.gap(w.id, &w.name, from, to, Why::Failed);
            continue;
        };
        if let Some(text) = clean::clean(&heard.text, heard.doubtful) {
            state.lines.push_back(Line {
                at: from,
                speaker_id: w.id,
                speaker: w.name.to_string(),
                text: shortened(&text, LONGEST_LINE),
                english: heard.english,
            });
            while state.lines.len() > most_lines {
                if let Some(old) = state.lines.pop_front() {
                    state.gap(old.speaker_id, &old.speaker, old.at, old.at, Why::TooMuch);
                }
            }
        }
    }
}

/// From 24 kHz to `MODEL_RATE`: twice as many samples, filtered below 8 kHz, every third.
fn resample(audio: &[i16]) -> Vec<f32> {
    const HALF: isize = 48;
    const _: () = assert!(MODEL_RATE * 3 == crate::RATE * 2);
    // A windowed sinc at 48 kHz that passes up to 7.6 kHz.
    let taps: Vec<f32> = (-HALF..=HALF)
        .map(|i| {
            let cut = 7600.0 / 48_000.0 * 2.0;
            let x = std::f32::consts::PI * i as f32 * cut;
            let sinc = if i == 0 { 1.0 } else { x.sin() / x };
            let window = 0.54 + 0.46 * (std::f32::consts::PI * i as f32 / HALF as f32).cos();
            // Twice, since every other sample of the input is a zero.
            2.0 * cut * sinc * window / 32768.0
        })
        .collect();
    let length = audio.len() as isize * 2 / 3;
    (0..length)
        .map(|n| {
            let middle = n * 3;
            // The first even place within reach.
            let first = (middle - HALF + 1).div_euclid(2).max(0);
            let last = (middle + HALF).div_euclid(2).min(audio.len() as isize - 1);
            (first..=last)
                .map(|s| f32::from(audio[s as usize]) * taps[(s * 2 - middle + HALF) as usize])
                .sum()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(rate: f32, tone: f32) -> f32 {
        let turn = std::f32::consts::TAU * tone / rate;
        let audio: Vec<i16> = (0..2400)
            .map(|i| ((turn * i as f32).sin() * 16000.0) as i16)
            .collect();
        let out = resample(&audio);
        assert_eq!(out.len(), 1600);
        (out[100..1500].iter().map(|s| s * s).sum::<f32>() / 1400.0).sqrt()
    }

    #[test]
    fn keeps_speech_and_not_what_would_alias() {
        let whole = 16000.0 / 32768.0 / 2f32.sqrt();
        assert!((power(24000.0, 1000.0) / whole - 1.0).abs() < 0.02);
        assert!(power(24000.0, 10_000.0) < whole * 0.02);
    }
}
