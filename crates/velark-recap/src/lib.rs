//! Who is away from a call gets it back as text and a short recap, made on their own computer.
//!
//! `Recorder` takes each speaker's voice by itself, cuts it at pauses and has it written down
//! while the call goes on. `recap` picks from the transcript what was decided, what is to be
//! done and what was asked. Nothing is stored or sent, and no text of it is ever printed.
//!
//! The model is read from a folder, see `Model`. Without one there is no transcript.
#![forbid(unsafe_code)]

mod clean;
mod cut;
mod mel;
mod models;
mod recap;
mod recorder;
mod whisper;

pub use models::{MODELS, ModelFile, ModelSpec, fetch};
pub use recap::{Point, Recap, Task, recap};
pub use recorder::{Limits, Recorder};
pub use whisper::{Model, Options};

use std::{fmt, time::Duration};

/// Samples a second of what `Recorder::push` takes.
pub const RATE: u32 = 24_000;
/// Samples a second of what a model hears.
pub const MODEL_RATE: u32 = 16_000;

/// What writes speech down. `Model` is the real one.
pub trait Speech: Send {
    /// `audio` is one utterance of one speaker, at `MODEL_RATE`, at most some 20 seconds.
    fn transcribe(&mut self, audio: &[f32]) -> Result<Heard, Error>;
}

/// What a model made of an utterance.
#[derive(Clone, Default)]
pub struct Heard {
    pub text: String,
    /// The model is not sure that this was said.
    pub doubtful: bool,
    /// False if it was another language, as far as the model can tell.
    pub english: bool,
}

/// Why something with a model did not work. Never holds what was said.
#[derive(Debug)]
pub struct Error(pub String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

/// Something somebody said.
#[derive(Clone)]
pub struct Line {
    /// When it began, on the clock of `Recorder::push`.
    pub at: Duration,
    pub speaker_id: u64,
    pub speaker: String,
    pub text: String,
    pub english: bool,
}

/// Why a stretch of the call is not in the transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The computer could not keep up.
    TooSlow,
    /// The model failed.
    Failed,
    /// More speakers or lines than are kept.
    TooMuch,
}

/// A stretch of one speaker that is missing.
#[derive(Clone)]
pub struct Gap {
    pub speaker_id: u64,
    pub speaker: String,
    pub from: Duration,
    pub to: Duration,
    pub why: Why,
}

#[derive(Clone, Default)]
pub struct Transcript {
    /// In the order they began.
    pub lines: Vec<Line>,
    pub gaps: Vec<Gap>,
}

// By hand, so that what was said cannot get into a log.
impl fmt::Debug for Heard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Heard")
    }
}
impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Line at {:?}", self.at)
    }
}
impl fmt::Debug for Gap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Gap {:?}..{:?} {:?}", self.from, self.to, self.why)
    }
}
impl fmt::Debug for Transcript {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (lines, gaps) = (self.lines.len(), self.gaps.len());
        write!(f, "Transcript of {lines} lines, {gaps} gaps")
    }
}
