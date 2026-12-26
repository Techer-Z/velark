//! OpenAI's Whisper, run by candle, on the processor.
use crate::{
    Error, Heard, MODEL_RATE, MODELS, Speech,
    mel::{BANDS, HOP, Mel},
    models::verified,
};
use candle_core::{Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{Config, DTYPE, model};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::path::Path;
use thread_priority::{ThreadPriority, set_current_thread_priority};

/// The most positions the sound is heard in, 30 s of 20 ms each.
const WHOLE: usize = 1500;
/// Tokens of one utterance at most. 20 s of fast speech are some 100.
const MOST_TOKENS: usize = 160;

#[derive(Clone, Debug)]
pub struct Options {
    /// Threads the model works with, all of low priority. More of them make it barely faster,
    /// and take that from the call.
    pub threads: usize,
    /// Whisper was made for 30 s at once, and short utterances would cost as much as long
    /// ones. With this it hears only as much as there is, and some silence.
    pub short_context: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            threads: 1,
            short_context: true,
        }
    }
}

/// What each token is worth at `position` of what the decoder made of the text so far.
fn worth(net: &model::Whisper, made: &Tensor, position: usize) -> candle_core::Result<Vec<f32>> {
    let one = made.narrow(1, position, 1)?;
    net.decoder.final_linear(&one)?.i((0, 0))?.to_vec1()
}

/// The special tokens.
struct Marks {
    start: u32,
    end: u32,
    plain: u32,
    silence: Option<u32>,
    /// Of a model of many languages: English, the first and the last language, and what
    /// says to write down and not translate.
    languages: Option<(u32, u32, u32, u32)>,
}

pub struct Model {
    net: Box<model::Whisper>,
    mel: Mel,
    pool: ThreadPool,
    short: bool,
    /// The bytes of each token. Empty for special ones.
    words: Vec<Vec<u8>>,
    /// Tokens that are never words.
    never: Vec<u32>,
    marks: Marks,
}

/// GPT-2 writes each byte as a letter of its own.
fn byte_letters() -> std::collections::HashMap<char, u8> {
    let printable = |b: u32| matches!(b, 33..=126 | 161..=172 | 174..=255);
    let mut next = 256;
    (0..256u32)
        .map(|b| {
            let letter = if printable(b) {
                b
            } else {
                next += 1;
                next - 1
            };
            (char::from_u32(letter).unwrap_or('?'), b as u8)
        })
        .collect()
}

/// The bytes of each, those that are never words, and the special ones.
type Tokens = (Vec<Vec<u8>>, Vec<u32>, Marks);

fn tokens(json: &[u8]) -> Result<Tokens, Error> {
    let bad = || Error("the tokenizer is not as expected".into());
    let json: serde_json::Value = serde_json::from_slice(json).map_err(|_| bad())?;
    let vocab = json["model"]["vocab"].as_object().ok_or_else(bad)?;
    let added = json["added_tokens"].as_array().ok_or_else(bad)?;
    let special: std::collections::HashMap<&str, u32> = added
        .iter()
        .filter_map(|t| Some((t["content"].as_str()?, t["id"].as_u64()? as u32)))
        .collect();
    let mark = |name: &str| special.get(name).copied().ok_or_else(bad);
    let size = vocab
        .values()
        .filter_map(|v| v.as_u64())
        .chain(special.values().map(|&id| u64::from(id)))
        .max()
        .ok_or_else(bad)? as usize
        + 1;
    let letters = byte_letters();
    let mut words = vec![Vec::new(); size.min(60_000)];
    for (text, id) in vocab {
        if let Some(word) = id.as_u64().and_then(|id| words.get_mut(id as usize)) {
            *word = text
                .chars()
                .filter_map(|c| letters.get(&c).copied())
                .collect();
        }
    }
    let marks = Marks {
        start: mark("<|startoftranscript|>")?,
        end: mark("<|endoftext|>")?,
        plain: mark("<|notimestamps|>")?,
        silence: mark("<|nocaptions|>")
            .or_else(|_| mark("<|nospeech|>"))
            .ok(),
        languages: match mark("<|en|>") {
            Ok(en) => {
                let transcribe = mark("<|transcribe|>")?;
                let translate = mark("<|translate|>")?;
                Some((en, en, translate - 1, transcribe))
            }
            Err(_) => None,
        },
    };
    let never = never_words(&words, marks.end);
    Ok((words, never, marks))
}

impl Model {
    /// The model in `folder`, one of `MODELS`, after its files were checked.
    pub fn open(folder: &Path) -> Result<Self, Error> {
        Self::open_with(folder, Options::default())
    }

    pub fn open_with(folder: &Path, options: Options) -> Result<Self, Error> {
        let spec = MODELS
            .iter()
            .find(|s| folder.join(s.files[0].name).is_file())
            .ok_or_else(|| Error("there is no known model in this folder".into()))?;
        let weights = verified(folder, &spec.files[0])?;
        let (words, never, mut marks) = tokens(&verified(folder, &spec.files[1])?)?;
        // The tokenizer of an English model knows the languages too, which must not be asked.
        if spec.name.contains(".en") {
            marks.languages = None;
        }
        let large = spec.name.starts_with("base");
        let config = Config {
            num_mel_bins: BANDS,
            max_source_positions: WHOLE,
            d_model: if large { 512 } else { 384 },
            encoder_attention_heads: if large { 8 } else { 6 },
            encoder_layers: if large { 6 } else { 4 },
            vocab_size: words.len(),
            max_target_positions: 448,
            decoder_attention_heads: if large { 8 } else { 6 },
            decoder_layers: if large { 6 } else { 4 },
            suppress_tokens: Vec::new(),
        };
        let device = Device::Cpu;
        let failed = |e: candle_core::Error| Error(format!("the model did not load: {e}"));
        let vb = VarBuilder::from_buffered_safetensors(weights, DTYPE, &device).map_err(failed)?;
        let net = Box::new(model::Whisper::load(&vb, config).map_err(failed)?);
        let pool = ThreadPoolBuilder::new()
            .num_threads(options.threads.max(1))
            .thread_name(|i| format!("recap-{i}"))
            .start_handler(|_| {
                let _ = set_current_thread_priority(ThreadPriority::Min);
            })
            .build()
            .map_err(|e| Error(e.to_string()))?;
        Ok(Self {
            net,
            mel: Mel::new(),
            pool,
            short: options.short_context,
            words,
            never,
            marks,
        })
    }
}

/// The tokens that are never words: those after the one that ends the text, and notes on
/// sounds such as [music] and music signs.
fn never_words(words: &[Vec<u8>], end: u32) -> Vec<u32> {
    (0..words.len() as u32)
        .filter(|&id| {
            let word = &words[id as usize];
            // The one that ends the text is itself written <|endoftext|>.
            id > end
                || (id < end
                    && (word.iter().any(|b| b"[](){}*#<>".contains(b))
                        || word.windows(2).any(|w| w == [0xe2, 0x99])))
        })
        .collect()
}

/// How many of the last tokens to drop if the model has begun to go round: a sentence that
/// came twice, or a few tokens four times over. People do not say six tokens or more twice
/// in the same way.
fn repeated(tokens: &[u32]) -> Option<usize> {
    let n = tokens.len();
    (1..=n / 2).find_map(|size| {
        let times = if size < 6 { 4 } else { 2 };
        let tail = tokens.get(n.checked_sub(times * size)?..)?;
        tail.chunks(size)
            .all(|c| c == &tail[..size])
            .then_some((times - 1) * size)
    })
}

/// The best token and how likely the model holds it, as a logarithm.
fn best(logits: &[f32]) -> (u32, f32) {
    let (id, top) = logits
        .iter()
        .copied()
        .enumerate()
        .fold((0, f32::NEG_INFINITY), |a, b| if b.1 > a.1 { b } else { a });
    let sum: f32 = logits.iter().map(|l| (l - top).exp()).sum();
    (id as u32, -sum.ln())
}

struct Run<'a> {
    net: &'a mut model::Whisper,
    mel: &'a Mel,
    words: &'a [Vec<u8>],
    never: &'a [u32],
    marks: &'a Marks,
}

impl Run<'_> {
    fn transcribe(&mut self, audio: &[f32], short: bool) -> candle_core::Result<Heard> {
        let device = Device::Cpu;
        let marks = self.marks;
        // In the positions the model hears, of 20 ms each. Some silence follows the speech,
        // or it goes on and on, and with very little of it all it makes mistakes.
        let positions = if short {
            (audio.len() / (2 * HOP) + 128)
                .next_multiple_of(64)
                .clamp(384, WHOLE)
        } else {
            WHOLE
        };
        let frames = positions * 2;
        let mel = Tensor::from_vec(self.mel.of(audio, frames), (1, BANDS, frames), &device)?;
        let sound = self.net.encoder.forward(&mel, true)?;

        let mut prompt = vec![marks.start];
        let mut english = true;
        if let Some((en, first, last, transcribe)) = marks.languages {
            let start = Tensor::new(&prompt[..], &device)?.unsqueeze(0)?;
            let made = self.net.decoder.forward(&start, &sound, true)?;
            let logits = worth(self.net, &made, 0)?;
            let language = (first..=last)
                .max_by(|&a, &b| logits[a as usize].total_cmp(&logits[b as usize]))
                .unwrap_or(en);
            english = language == en;
            prompt.extend([language, transcribe]);
        }
        prompt.push(marks.plain);
        let given = prompt.len();

        let (mut said, mut sum, mut silence) = (prompt, 0.0f32, 0.0f32);
        let most = (audio.len() / MODEL_RATE as usize * 8 + 16).min(MOST_TOKENS);
        for step in 0..most {
            let tensor = Tensor::new(&said[..], &device)?.unsqueeze(0)?;
            let made = self.net.decoder.forward(&tensor, &sound, step == 0)?;
            if step == 0
                && let Some(mark) = marks.silence
            {
                // How likely it is that nothing was said shows right at the start.
                let logits = worth(self.net, &made, 0)?;
                let (top, likely) = best(&logits);
                silence = (logits[mark as usize] - logits[top as usize] + likely).exp();
            }
            let mut logits = worth(self.net, &made, said.len() - 1)?;
            for &id in self.never {
                if let Some(l) = logits.get_mut(id as usize) {
                    *l = f32::NEG_INFINITY;
                }
            }
            if step == 0 {
                logits[marks.end as usize] = f32::NEG_INFINITY;
            }
            let (token, likely) = best(&logits);
            sum += likely;
            if token == marks.end {
                break;
            }
            said.push(token);
            if let Some(again) = repeated(&said[given..]) {
                said.truncate(said.len() - again);
                break;
            }
        }

        let tokens = &said[given..];
        let likely = sum / (tokens.len() + 1) as f32;
        let bytes: Vec<u8> = tokens
            .iter()
            .filter_map(|&t| self.words.get(t as usize))
            .flatten()
            .copied()
            .collect();
        // On noise it makes up words, but is far from sure of them, or finds it probably
        // silence. Made speech is above -1 and below 0.3, noise mostly is not.
        let nothing = likely < -1.4 || (silence > 0.6 && likely < -0.7);
        Ok(Heard {
            text: if nothing {
                String::new()
            } else {
                String::from_utf8_lossy(&bytes).trim().to_string()
            },
            doubtful: silence > 0.4 || likely < -0.8,
            english,
        })
    }
}

impl Speech for Model {
    fn transcribe(&mut self, audio: &[f32]) -> Result<Heard, Error> {
        let short = self.short;
        let mut run = Run {
            net: &mut self.net,
            mel: &self.mel,
            words: &self.words,
            never: &self.never,
            marks: &self.marks,
        };
        self.pool
            .install(|| run.transcribe(audio, short))
            .map_err(|e| Error(format!("the model failed: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loops_are_seen() {
        assert_eq!(repeated(&[9, 1, 2, 1, 2, 1, 2, 1, 2]), Some(6));
        assert_eq!(repeated(&[9, 1, 2, 3, 4, 5, 6, 1, 2, 3, 4, 5, 6]), Some(6));
        assert_eq!(repeated(&[1, 2, 1, 2, 1, 2]), None);
    }

    #[test]
    fn the_text_can_end() {
        let words: Vec<Vec<u8>> = ["a", "[", "<|endoftext|>", "<|x|>"]
            .iter()
            .map(|w| w.as_bytes().to_vec())
            .collect();
        assert_eq!(never_words(&words, 2), [1, 3]);
    }

    #[test]
    fn tokens_are_bytes() {
        let letters = byte_letters();
        assert_eq!(letters.len(), 256);
        // A space is written as Ġ.
        assert_eq!(letters[&'Ġ'], b' ');
        assert_eq!(letters[&'a'], b'a');
    }
}
