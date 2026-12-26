//! The picture of sound that Whisper hears: how loud each of 80 pitches is, every 10 ms.
use rustfft::{Fft, FftPlanner, num_complex::Complex};
use std::sync::Arc;

pub const BANDS: usize = 80;
const WINDOW: usize = 400;
pub const HOP: usize = 160;
const BINS: usize = WINDOW / 2 + 1;

pub struct Mel {
    fft: Arc<dyn Fft<f32>>,
    hann: [f32; WINDOW],
    /// Of each band the first bin and the weights from there.
    filters: Vec<(usize, Vec<f32>)>,
}

/// The mel scale of Slaney, as `librosa` has it and Whisper was trained with.
fn to_mel(hz: f64) -> f64 {
    if hz < 1000.0 {
        hz * 3.0 / 200.0
    } else {
        15.0 + (hz / 1000.0).ln() / (6.4f64.ln() / 27.0)
    }
}
fn to_hz(mel: f64) -> f64 {
    if mel < 15.0 {
        mel * 200.0 / 3.0
    } else {
        1000.0 * ((mel - 15.0) * (6.4f64.ln() / 27.0)).exp()
    }
}

impl Mel {
    pub fn new() -> Self {
        let step = to_mel(8000.0) / (BANDS + 1) as f64;
        let edges: Vec<f64> = (0..BANDS + 2).map(|i| to_hz(step * i as f64)).collect();
        let filters = edges
            .windows(3)
            .map(|e| {
                let weights: Vec<f32> = (0..BINS)
                    .map(|bin| {
                        let hz = bin as f64 * 16000.0 / WINDOW as f64;
                        let rising = (hz - e[0]) / (e[1] - e[0]);
                        let falling = (e[2] - hz) / (e[2] - e[1]);
                        // Each band weighs the same.
                        (rising.min(falling).max(0.0) * 2.0 / (e[2] - e[0])) as f32
                    })
                    .collect();
                let first = weights.iter().position(|&w| w > 0.0).unwrap_or(0);
                let end = weights.iter().rposition(|&w| w > 0.0).map_or(0, |i| i + 1);
                (first, weights[first..end.max(first)].to_vec())
            })
            .collect();
        let turn = std::f32::consts::TAU / WINDOW as f32;
        Self {
            fft: FftPlanner::new().plan_fft_forward(WINDOW),
            hann: std::array::from_fn(|i| 0.5 - 0.5 * (turn * i as f32).cos()),
            filters,
        }
    }

    /// `frames` columns, band by band. What is after the audio is silence.
    pub fn of(&self, audio: &[f32], frames: usize) -> Vec<f32> {
        // The first and last window are centred on the ends, mirrored as in Whisper.
        let n = audio.len() as isize;
        let at = |i: isize| {
            let i = if i < 0 { -i } else { i };
            let i = if i >= n { 2 * n - 2 - i } else { i };
            usize::try_from(i)
                .ok()
                .and_then(|i| audio.get(i))
                .copied()
                .unwrap_or(0.0)
        };
        let heard = (audio.len() / HOP).min(frames);
        let mut out = vec![-10.0f32; BANDS * frames];
        let mut window = [Complex::new(0.0, 0.0); WINDOW];
        let mut power = [0.0f32; BINS];
        for frame in 0..heard {
            let start = (frame * HOP) as isize - (WINDOW / 2) as isize;
            for (i, w) in window.iter_mut().enumerate() {
                *w = Complex::new(at(start + i as isize) * self.hann[i], 0.0);
            }
            self.fft.process(&mut window);
            for (p, w) in power.iter_mut().zip(&window) {
                *p = w.norm_sqr();
            }
            for (band, (first, weights)) in self.filters.iter().enumerate() {
                let sum: f32 = weights
                    .iter()
                    .zip(&power[*first..])
                    .map(|(w, p)| w * p)
                    .sum();
                out[band * frames + frame] = sum.max(1e-10).log10();
            }
        }
        let loudest = out.iter().copied().fold(-10.0f32, f32::max);
        for v in &mut out {
            *v = (v.max(loudest - 8.0) + 4.0) / 4.0;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_is_loudest_in_its_band() {
        let turn = std::f32::consts::TAU * 1000.0 / 16000.0;
        let audio: Vec<f32> = (0..16000).map(|i| (turn * i as f32).sin()).collect();
        let mel = Mel::new().of(&audio, 200);
        let loudest = (0..BANDS)
            .max_by(|&a, &b| mel[a * 200 + 50].total_cmp(&mel[b * 200 + 50]))
            .unwrap();
        // 1000 Hz is at 15 of the 45.25 mel there are in 81 steps.
        assert!((25..=27).contains(&loudest), "{loudest}");
        // Silence after it.
        assert!(mel[loudest * 200 + 150] < mel[loudest * 200 + 50] - 1.5);
    }
}
