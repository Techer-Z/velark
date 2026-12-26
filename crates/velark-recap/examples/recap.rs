//! Tries the recap on recordings, without a call or a sound card.
//!
//!     recap models
//!     recap fetch NAME FOLDER
//!     recap wav FOLDER MY_NAME [--full] [--threads N] [--said SCRIPT] NN-speaker.wav ...
//!
//! The recordings are WAV files of 24 kHz, 16 bit, one voice. They are taken one after the
//! other. SCRIPT has a line `speaker|words` of each, to count the mistakes. This prints what
//! was said, which the library never does.
use std::{
    error::Error,
    fs,
    path::Path,
    time::{Duration, Instant},
};
use velark_recap::{Limits, MODELS, Model, Options, Recorder, fetch, recap};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["models"] => {
            for spec in MODELS {
                println!("{}: {}\n  {}", spec.name, spec.about, spec.licence);
                for f in &spec.files {
                    println!("  {} ({:.1} MB) {}", f.name, f.bytes as f64 / 1e6, f.url);
                }
            }
            Ok(())
        }
        ["fetch", name, folder] => {
            let spec = MODELS
                .iter()
                .find(|s| s.name == *name)
                .ok_or("no such model")?;
            Ok(fetch(spec, Path::new(folder))?)
        }
        ["wav", folder, me, rest @ ..] => wav(Path::new(folder), me, rest),
        _ => Err("see the top of examples/recap.rs".into()),
    }
}

/// The samples of a WAV file.
fn samples(path: &str) -> Result<Vec<i16>, Box<dyn Error>> {
    let bytes = fs::read(path)?;
    let mut at = 12;
    while let Some(head) = bytes.get(at..at + 8) {
        let length = u32::from_le_bytes(head[4..].try_into()?) as usize;
        let body = &bytes[at + 8..(at + 8 + length).min(bytes.len())];
        if &head[..4] == b"fmt " {
            let rate = u32::from_le_bytes(body[4..8].try_into()?);
            if rate != velark_recap::RATE || body[2] != 1 || body[14] != 16 {
                return Err("24 kHz, 16 bit, one channel".into());
            }
        }
        if &head[..4] == b"data" {
            let pairs = body.chunks_exact(2);
            return Ok(pairs.map(|b| i16::from_le_bytes([b[0], b[1]])).collect());
        }
        at += 8 + length + length % 2;
    }
    Err("no sound in it".into())
}

fn words(text: &str) -> Vec<String> {
    let text = text.replace('\'', "");
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Words put in, left out or changed.
fn mistakes(said: &[String], heard: &[String]) -> usize {
    let mut row: Vec<usize> = (0..=heard.len()).collect();
    for (i, s) in said.iter().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, h) in heard.iter().enumerate() {
            let here = (before + usize::from(s != h))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            before = std::mem::replace(&mut row[j + 1], here);
        }
    }
    row[heard.len()]
}

fn wav(folder: &Path, me: &str, mut rest: &[&str]) -> Result<(), Box<dyn Error>> {
    let mut options = Options::default();
    let mut script = None;
    loop {
        match rest {
            ["--full", more @ ..] => (options.short_context, rest) = (false, more),
            ["--threads", n, more @ ..] => (options.threads, rest) = (n.parse()?, more),
            ["--said", path, more @ ..] => (script, rest) = (Some(*path), more),
            _ => break,
        }
    }
    let loading = Instant::now();
    let model = Model::open_with(folder, options)?;
    println!("model loaded in {:.2?}", loading.elapsed());
    let limits = Limits {
        finish_within: Duration::from_secs(3600),
        ..Limits::default()
    };
    let mut recorder = Recorder::new(limits, model);
    let (mut at, mut speech) = (Duration::ZERO, 0.0);
    let mut speakers: Vec<&str> = Vec::new();
    let working = Instant::now();
    for path in rest {
        let stem = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("no name")?;
        let name = stem.split_once('-').map_or(stem, |s| s.1);
        let id = speakers.iter().position(|s| *s == name).unwrap_or_else(|| {
            speakers.push(name);
            speakers.len() - 1
        });
        let audio = samples(path)?;
        speech += audio.len() as f64 / f64::from(velark_recap::RATE);
        for frame in audio.chunks(480) {
            recorder.push(id as u64, name, at, frame);
            at += Duration::from_millis(20);
        }
        at += Duration::from_secs(1);
    }
    let transcript = recorder.finish();
    let worked = working.elapsed().as_secs_f64();
    println!(
        "{speech:.1} s of recordings written down in {worked:.2} s, {:.3} s for each",
        worked / speech
    );
    println!("\nTranscript");
    for (i, line) in transcript.lines.iter().enumerate() {
        println!(
            "{i:3} {:6.1}s {}: {}",
            line.at.as_secs_f32(),
            line.speaker,
            line.text
        );
    }
    println!("gaps: {:?}", transcript.gaps);
    let summing = Instant::now();
    let r = recap(&transcript, me);
    println!("\nRecap for {me}, made in {:.2?}", summing.elapsed());
    let show = |title: &str, points: &[velark_recap::Point]| {
        println!("{title}");
        for p in points {
            println!("  - {} {:?}", p.text, p.lines);
        }
    };
    show("Decisions", &r.decisions);
    println!("To do");
    for t in &r.to_do {
        let who = t.who.as_deref().unwrap_or("?");
        println!("  - [{who}] {} {:?}", t.what.text, t.what.lines);
    }
    show("Questions", &r.questions);
    show("About you", &r.mentions);
    show("Main points", &r.main_points);
    if let Some(script) = script {
        let script = fs::read_to_string(script)?;
        let said: Vec<String> = script
            .lines()
            .flat_map(|l| words(l.split_once('|').map_or(l, |p| p.1)))
            .collect();
        let heard: Vec<String> = transcript
            .lines
            .iter()
            .flat_map(|l| words(&l.text))
            .collect();
        let wrong = mistakes(&said, &heard);
        println!(
            "\nword error rate {:.1}% ({wrong} of {})",
            wrong as f64 * 100.0 / said.len() as f64,
            said.len()
        );
    }
    Ok(())
}
