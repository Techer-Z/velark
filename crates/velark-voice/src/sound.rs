//! Everything about sound that needs no device: rates, packing, and playing several voices.
use std::collections::{HashMap, VecDeque};

/// Samples a second on the wire. Enough for clear speech.
pub const RATE: u32 = 24_000;
/// 20 ms.
pub const FRAME: usize = 480;
/// Bytes of a packed frame: first sample, step index, 4 bits a sample.
pub const PACKED: usize = 3 + FRAME / 2;

/// Start to play a voice when this much of it waits, to ride out uneven callbacks.
const START: usize = 2 * FRAME;
/// The clocks of two sound cards differ. More than `MOST` is cut back to `START`.
const MOST: usize = 6 * FRAME;
/// Samples that were played and are remembered for the echo canceller.
const REMEMBERED: usize = 5 * FRAME;
/// Fewer frames than `START` are played anyway after waiting this long, as a single frame
/// before a pause would otherwise wait for the next word.
const PATIENCE: usize = 4 * FRAME;
/// Frames in a row that are made up when they are missing.
const MADE_UP: u32 = 3;

// ---- IMA ADPCM ----

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

#[derive(Clone, Copy, Default)]
struct Adpcm {
    sample: i32,
    index: i32,
}
impl Adpcm {
    fn step(&mut self, code: u8) -> i16 {
        let step = STEPS[self.index as usize];
        let mut change = step >> 3;
        for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
            if code & bit != 0 {
                change += part;
            }
        }
        let change = if code & 8 != 0 { -change } else { change };
        self.sample = (self.sample + change).clamp(-32768, 32767);
        let turn = [-1, -1, -1, -1, 2, 4, 6, 8][usize::from(code & 7)];
        self.index = (self.index + turn).clamp(0, 88);
        self.sample as i16
    }
    fn code(&mut self, sample: i16) -> u8 {
        let mut left = i32::from(sample) - self.sample;
        let mut code = if left < 0 { 8 } else { 0 };
        left = left.abs();
        let mut step = STEPS[self.index as usize];
        for bit in [4, 2, 1] {
            if left >= step {
                code |= bit;
                left -= step;
            }
            step >>= 1;
        }
        self.step(code);
        code
    }
}

/// Packs frames to a quarter. Every frame can be read without the ones before it.
#[derive(Default)]
pub struct Packer(Adpcm);
impl Packer {
    pub fn pack(&mut self, frame: &[i16; FRAME]) -> [u8; PACKED] {
        let mut out = [0; PACKED];
        out[..2].copy_from_slice(&(self.0.sample as i16).to_be_bytes());
        out[2] = self.0.index as u8;
        for (byte, pair) in out[3..].iter_mut().zip(frame.as_chunks::<2>().0) {
            *byte = self.0.code(pair[0]) << 4;
            *byte |= self.0.code(pair[1]);
        }
        out
    }
}

/// `None` if it is no frame. It comes from another person's computer.
pub fn unpack(data: &[u8]) -> Option<[i16; FRAME]> {
    let data = <&[u8; PACKED]>::try_from(data).ok()?;
    let mut state = Adpcm {
        sample: i32::from(i16::from_be_bytes([data[0], data[1]])),
        index: i32::from(data[2]),
    };
    if state.index > 88 {
        return None;
    }
    let mut out = [0; FRAME];
    for (pair, byte) in out.as_chunks_mut::<2>().0.iter_mut().zip(&data[3..]) {
        pair[0] = state.step(byte >> 4);
        pair[1] = state.step(byte & 15);
    }
    Some(out)
}

// ---- changing the rate ----

/// Turns samples of one rate into another. Averages when it leaves samples out, so that high
/// tones do not come back as noise.
pub struct Resampler {
    /// Input samples per output sample.
    ratio: f64,
    /// How far the next output is beyond `last`, in input samples.
    at: f64,
    last: f32,
    sum: f64,
    weight: f64,
}
impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self {
            ratio: f64::from(from) / f64::from(to),
            at: 1.0,
            last: 0.0,
            sum: 0.0,
            weight: 0.0,
        }
    }
    pub fn push(&mut self, sample: f32, mut out: impl FnMut(f32)) {
        if self.ratio > 1.0 {
            let mut rest = 1.0;
            // Every output is the mean of `ratio` input samples.
            while self.weight + rest >= self.ratio {
                let part = self.ratio - self.weight;
                out(((self.sum + f64::from(sample) * part) / self.ratio) as f32);
                rest -= part;
                (self.sum, self.weight) = (0.0, 0.0);
            }
            self.sum += f64::from(sample) * rest;
            self.weight += rest;
            return;
        }
        while self.at <= 1.0 {
            out(self.last + (sample - self.last) * self.at as f32);
            self.at += self.ratio;
        }
        self.at -= 1.0;
        self.last = sample;
    }
}

/// Cuts what a microphone delivers into frames.
pub struct Cutter {
    resampler: Resampler,
    frame: Vec<i16>,
}
impl Cutter {
    pub fn new(rate: u32) -> Self {
        Self {
            resampler: Resampler::new(rate, RATE),
            frame: Vec::with_capacity(FRAME),
        }
    }
    pub fn push(&mut self, sample: f32, mut ready: impl FnMut([i16; FRAME])) {
        let frame = &mut self.frame;
        self.resampler.push(sample, |s| {
            frame.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
            if let Ok(full) = <[i16; FRAME]>::try_from(&frame[..]) {
                ready(full);
                frame.clear();
            }
        });
    }
}

// ---- playing ----

struct Voice {
    waiting: VecDeque<f32>,
    playing: bool,
    /// What was played last. It fades out when nothing follows, since a jump would click.
    level: f32,
    last: [i16; FRAME],
    number: u32,
    /// Samples that passed since a frame came while not playing.
    waited: usize,
}

/// Mixes everybody who talks. `K` names a voice.
pub struct Mixer<K> {
    voices: HashMap<K, Voice>,
    /// The newest samples that were played, not yet taken.
    played: VecDeque<f32>,
    taken: bool,
}
impl<K> Default for Mixer<K> {
    fn default() -> Self {
        Self {
            voices: HashMap::new(),
            // So that the audio callback never has to grow it.
            played: VecDeque::with_capacity(REMEMBERED),
            taken: false,
        }
    }
}
impl<K: std::hash::Hash + Eq> Mixer<K> {
    pub fn add(&mut self, who: K, number: u32, frame: [i16; FRAME]) {
        let voice = self.voices.entry(who).or_insert_with(|| Voice {
            waiting: VecDeque::new(),
            playing: false,
            level: 0.0,
            last: [0; FRAME],
            number: number.wrapping_sub(1),
            waited: 0,
        });
        voice.waited = 0;
        let missing = number.wrapping_sub(voice.number).wrapping_sub(1);
        // After a longer gap it has run dry, and there is nothing to bridge.
        if voice.playing && missing <= MADE_UP {
            for again in 1..=missing {
                let volume = 0.5_f32.powi(again as i32);
                let copy = voice.last.iter().map(|s| f32::from(*s) / 32768.0 * volume);
                voice.waiting.extend(copy);
            }
        }
        (voice.number, voice.last) = (number, frame);
        voice
            .waiting
            .extend(frame.iter().map(|s| f32::from(*s) / 32768.0));
        if voice.waiting.len() > MOST {
            voice.waiting.drain(..voice.waiting.len() - START);
        }
    }
    pub fn remove(&mut self, who: &K) {
        self.voices.remove(who);
    }
    pub fn clear(&mut self) {
        self.voices.clear();
    }
    /// Whether nothing waits to be played.
    #[cfg(test)]
    pub fn is_dry(&self) -> bool {
        self.voices.values().all(|v| v.waiting.is_empty())
    }
    /// The next sample to play, at `RATE`.
    pub fn next(&mut self) -> f32 {
        let mut sum = 0.0;
        for voice in self.voices.values_mut() {
            if !voice.playing && !voice.waiting.is_empty() {
                voice.waited += 1;
            }
            voice.playing |= voice.waiting.len() >= START || voice.waited > PATIENCE;
            let next = if voice.playing {
                voice.waiting.pop_front()
            } else {
                None
            };
            voice.playing = next.is_some();
            // Cut to zero: a fade that goes on for ever ends in very slow numbers.
            let faded = voice.level * 0.98;
            voice.level = next.unwrap_or(if faded.abs() < 1e-6 { 0.0 } else { faded });
            sum += voice.level;
        }
        let sum = sum.clamp(-1.0, 1.0);
        if self.played.len() == REMEMBERED {
            self.played.pop_front();
        }
        self.played.push_back(sum);
        sum
    }
    /// The oldest `samples` of what was played and not yet taken, about as many as the
    /// microphone has recorded meanwhile. Silence where nothing was.
    pub fn take_played(&mut self, samples: usize) -> Vec<f32> {
        // The speakers may have started long before the microphone.
        if !self.taken && !self.played.is_empty() {
            self.taken = true;
            self.played
                .drain(..self.played.len().saturating_sub(samples));
        }
        (0..samples.min(REMEMBERED))
            .map(|_| self.played.pop_front().unwrap_or(0.0))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hertz: f32, samples: usize) -> Vec<f32> {
        let turn = std::f32::consts::TAU * hertz / rate as f32;
        (0..samples)
            .map(|i| (turn * i as f32).sin() * 0.5)
            .collect()
    }
    /// Loudness of `hertz` in a signal, and the loudness of all of it.
    fn heard(signal: &[f32], rate: u32, hertz: f32) -> (f32, f32) {
        let turn = std::f32::consts::TAU * hertz / rate as f32;
        let (mut a, mut b) = (0.0, 0.0);
        for (i, s) in signal.iter().enumerate() {
            a += s * (turn * i as f32).sin();
            b += s * (turn * i as f32).cos();
        }
        let n = signal.len() as f32;
        let all = signal.iter().map(|s| s * s).sum::<f32>() / n;
        ((a * a + b * b).sqrt() * 2.0 / n, (2.0 * all).sqrt())
    }
    fn frames(signal: &[f32], rate: u32) -> Vec<[i16; FRAME]> {
        let (mut cutter, mut out) = (Cutter::new(rate), vec![]);
        for s in signal {
            cutter.push(*s, |f| out.push(f));
        }
        out
    }

    #[test]
    fn any_rate_becomes_frames_of_the_same_tone() {
        for rate in [8000, 16_000, 24_000, 44_100, 48_000, 96_000, 192_000] {
            let out = frames(&tone(rate, 440.0, rate as usize), rate);
            assert!((49..=50).contains(&out.len()), "{rate}: {}", out.len());
            let flat: Vec<f32> = out
                .concat()
                .iter()
                .map(|s| f32::from(*s) / 32768.0)
                .collect();
            let (it, all) = heard(&flat, RATE, 440.0);
            assert!(it > 0.48 && all < 0.51, "{rate}: {it} of {all}");
        }
    }

    #[test]
    fn tones_too_high_for_the_wire_get_quiet() {
        let out = frames(&tone(48_000, 23_000.0, 48_000), 48_000).concat();
        let flat: Vec<f32> = out.iter().map(|s| f32::from(*s) / 32768.0).collect();
        assert!(heard(&flat, RATE, 1000.0).1 < 0.05);
    }

    #[test]
    fn packing_keeps_the_sound_and_every_frame_stands_alone() {
        let all = frames(&tone(RATE, 440.0, 50 * FRAME), RATE);
        let mut packer = Packer::default();
        let packed: Vec<_> = all.iter().map(|f| packer.pack(f)).collect();
        // The first frame has to find its step.
        for (frame, data) in all.iter().zip(&packed).skip(1).step_by(7) {
            let back = unpack(data).unwrap();
            let wrong: f64 = (frame.iter().zip(back))
                .map(|(a, b)| (f64::from(*a) - f64::from(b)).powi(2))
                .sum();
            let sound: f64 = frame.iter().map(|a| f64::from(*a).powi(2)).sum();
            assert!(sound / wrong > 300.0, "25 dB, not {}", sound / wrong);
        }
    }

    #[test]
    fn anything_can_be_unpacked_or_refused() {
        assert!(unpack(&[]).is_none() && unpack(&[0; PACKED + 1]).is_none());
        for byte in 0..=255 {
            assert_eq!(unpack(&[byte; PACKED]).is_some(), byte <= 88);
            let mut data = [byte; PACKED];
            data[2] = 88;
            assert!(unpack(&data).is_some());
        }
    }

    #[test]
    fn loud_noise_packs_without_running_over() {
        let mut packer = Packer::default();
        let square = std::array::from_fn(|i| if i / 7 % 2 == 0 { i16::MIN } else { i16::MAX });
        for _ in 0..10 {
            assert!(unpack(&packer.pack(&square)).is_some());
        }
    }

    #[test]
    fn voices_add_up_and_a_missing_frame_is_bridged() {
        let mut mixer = Mixer::default();
        for n in 0..3 {
            mixer.add("a", n, [8192; FRAME]);
            mixer.add("b", n, [4096; FRAME]);
        }
        assert_eq!(mixer.next(), 0.375);
        for _ in 1..2 * FRAME {
            assert_eq!(mixer.next(), 0.375);
        }
        // Number 3 of "a" never came.
        mixer.remove(&"b");
        mixer.add("a", 4, [8192; FRAME]);
        let rest: Vec<f32> = (0..3 * FRAME).map(|_| mixer.next()).collect();
        assert_eq!((rest[0], rest[FRAME], rest[2 * FRAME]), (0.25, 0.125, 0.25));
    }

    #[test]
    fn a_voice_that_stops_fades_and_starts_again() {
        let mut mixer = Mixer::default();
        mixer.add(1, 0, [16384; FRAME]);
        assert_eq!(mixer.next(), 0.0, "one frame is too few to start");
        mixer.add(1, 1, [16384; FRAME]);
        let all: Vec<f32> = (0..3 * FRAME).map(|_| mixer.next()).collect();
        assert_eq!((all[0], all[2 * FRAME - 1]), (0.5, 0.5));
        assert!(all.windows(2).all(|w| (w[0] - w[1]).abs() < 0.02));
        assert!(all[3 * FRAME - 1] < 0.001);
        for n in 50..52 {
            mixer.add(1, n, [16384; FRAME]);
        }
        assert_eq!(mixer.next(), 0.5);
    }

    #[test]
    fn a_single_frame_is_played_after_a_while() {
        let mut mixer = Mixer::default();
        mixer.add(1, 0, [16384; FRAME]);
        let all: Vec<f32> = (0..6 * FRAME).map(|_| mixer.next()).collect();
        let first = all.iter().position(|s| *s > 0.4).unwrap();
        assert_eq!(first, PATIENCE);
        assert!(mixer.is_dry());
    }

    #[test]
    fn what_was_played_can_be_taken_and_is_bounded() {
        let mut mixer = Mixer::default();
        mixer.add(1, 0, [16384; FRAME]);
        mixer.add(1, 1, [16384; FRAME]);
        for _ in 0..100 * FRAME {
            mixer.next();
        }
        assert_eq!(mixer.played.len(), REMEMBERED);
        mixer.add(1, 2, [16384; FRAME]);
        mixer.add(1, 3, [16384; FRAME]);
        for _ in 0..FRAME {
            mixer.next();
        }
        assert_eq!(mixer.take_played(FRAME), [0.5; FRAME]);
        assert_eq!(mixer.take_played(FRAME), [0.0; FRAME]);
    }

    #[test]
    fn a_fast_sound_card_does_not_add_delay_for_ever() {
        let mut mixer = Mixer::default();
        for n in 0..1000 {
            mixer.add(1, n, [0; FRAME]);
        }
        assert!(mixer.voices[&1].waiting.len() <= MOST);
    }
}
