//! The recorder with a model that only counts, fed whole calls.
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use velark_recap::{Error, Heard, Limits, Recorder, Speech, Why, recap};

struct Fake {
    calls: Arc<AtomicUsize>,
    /// Says when it has an utterance, then waits to be let on.
    gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    fails: bool,
}
impl Speech for Fake {
    fn transcribe(&mut self, audio: &[f32]) -> Result<Heard, Error> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some((here, on)) = &self.gate {
            let _ = here.send(());
            let _ = on.recv();
        }
        if self.fails {
            return Err(Error("no".into()));
        }
        Ok(Heard {
            text: format!("We decided that item {n} takes {} samples.", audio.len()),
            doubtful: false,
            english: true,
        })
    }
}

fn fake() -> (Fake, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let fake = Fake {
        calls: calls.clone(),
        gate: None,
        fails: false,
    };
    (fake, calls)
}

fn loud() -> Vec<i16> {
    (0..480)
        .map(|i| if i % 40 < 20 { 4000 } else { -4000 })
        .collect()
}

/// `frames` of speech of `id` from `at`, then nothing.
fn say(recorder: &mut Recorder, id: u64, at: Duration, frames: u32) {
    for i in 0..frames {
        let at = at + Duration::from_millis(20) * i;
        recorder.push(id, &format!("p{id}"), at, &loud());
    }
}

#[test]
fn three_hours() {
    let (model, calls) = fake();
    let limits = Limits {
        lines: 500,
        ..Limits::default()
    };
    let mut recorder = Recorder::new(limits, model);
    let start = Instant::now();
    let mut most = Duration::ZERO;
    // Somebody speaks 4 s of every 6, so 2 hours of speech, faster than any call.
    for turn in 0..1800u32 {
        say(
            &mut recorder,
            u64::from(turn % 3),
            Duration::from_secs(6) * turn,
            200,
        );
        most = most.max(recorder.backlog());
        // Still much faster than a call, but not so fast that the thread of low priority
        // gets no turn.
        while recorder.backlog() > Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let t = recorder.finish();
    assert!(most <= Limits::default().backlog);
    assert_eq!(t.lines.len(), 500);
    assert!(t.lines.is_sorted_by_key(|l| l.at));
    // Only the oldest lines are missing, which is said.
    assert!(!t.gaps.is_empty() && t.gaps.iter().all(|g| g.why == Why::TooMuch));
    assert!(t.gaps.len() <= 100);
    assert_eq!(calls.load(Ordering::SeqCst), 1800);
    let r = recap(&t, "p1");
    assert!(r.decisions.len() <= 30);
    println!("3 h in {:?}, most waiting {most:?}", start.elapsed());
}

#[test]
fn too_slow_is_said_and_forgotten_is_gone() {
    let (mut model, _) = fake();
    let (here, has_it) = mpsc::channel();
    let (go, on) = mpsc::channel();
    model.gate = Some((here, on));
    let limits = Limits {
        backlog: Duration::from_secs(10),
        ..Limits::default()
    };
    let mut recorder = Recorder::new(limits, model);
    let at = |s| Duration::from_secs(s);
    say(&mut recorder, 1, at(0), 100);
    say(&mut recorder, 2, at(3), 100);
    // The model has the first utterance of 1 and stays at it.
    has_it.recv().unwrap();
    say(&mut recorder, 1, at(6), 100);
    let pushing = Instant::now();
    for i in 0..10 {
        say(&mut recorder, 2, at(9 + 3 * i), 100);
    }
    assert!(pushing.elapsed() < at(1), "push waited for the model");
    assert!(recorder.backlog() <= at(10));
    recorder.forget(1);
    drop(go);
    let t = recorder.finish();
    assert!(!t.lines.is_empty());
    assert!(t.lines.iter().all(|l| l.speaker_id == 2));
    assert!(
        t.gaps
            .iter()
            .all(|g| g.speaker_id == 2 && g.why == Why::TooSlow)
    );
    assert!(!t.gaps.is_empty());
}

#[test]
fn forget_removes_lines_already_written() {
    let (model, calls) = fake();
    let mut recorder = Recorder::new(Limits::default(), model);
    say(&mut recorder, 1, Duration::ZERO, 100);
    say(&mut recorder, 2, Duration::from_secs(5), 100);
    say(&mut recorder, 1, Duration::from_secs(10), 100);
    while calls.load(Ordering::SeqCst) < 2 {
        std::thread::yield_now();
    }
    recorder.forget(1);
    let t = recorder.finish();
    assert_eq!(t.lines.len(), 1);
    assert_eq!(t.lines[0].speaker, "p2");
}

#[test]
fn a_failing_model_leaves_a_gap() {
    let (mut model, _) = fake();
    model.fails = true;
    let mut recorder = Recorder::new(Limits::default(), model);
    say(&mut recorder, 1, Duration::ZERO, 100);
    let t = recorder.finish();
    assert!(t.lines.is_empty());
    assert_eq!(t.gaps.len(), 1);
    assert_eq!(t.gaps[0].why, Why::Failed);
}

#[test]
fn nothing_said_is_printed() {
    let (model, _) = fake();
    let mut recorder = Recorder::new(Limits::default(), model);
    say(&mut recorder, 1, Duration::ZERO, 100);
    let t = recorder.finish();
    let r = recap(&t, "Sam");
    let printed = format!("{t:?} {:?} {:?} {r:?} {:?}", t.lines, t.gaps, r.decisions);
    assert!(!printed.contains("samples") && !printed.contains("p1"));
}

#[test]
fn people_come_and_go() {
    let (model, _) = fake();
    let limits = Limits {
        speakers: 2,
        ..Limits::default()
    };
    let mut recorder = Recorder::new(limits, model);
    for id in 0..5 {
        say(&mut recorder, id, Duration::from_secs(5 * id), 100);
    }
    let t = recorder.finish();
    assert_eq!(t.lines.len(), 5);
    assert!(t.gaps.is_empty());
}
