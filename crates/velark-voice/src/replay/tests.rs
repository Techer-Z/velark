use super::*;
use crate::{codec::Coder, sound::Packer};

const T: Duration = Duration::from_secs(1);

fn who() -> (MemberId, StreamId) {
    (MemberId::from(7), StreamId::from(0))
}
/// Hears every number but these, from the first to before the second.
fn listener(numbers: std::ops::Range<u32>, lost: &[(u32, u32)], now: Instant) -> Missed {
    let mut missed = Missed::default();
    for number in numbers.filter(|n| !lost.iter().any(|(a, b)| (a..b).contains(&n))) {
        missed.played(who(), number, now);
    }
    missed
}
/// Said by us as member 7, with member 1 listening from `since` on.
fn speaker(numbers: std::ops::Range<u32>, since: u32, now: Instant) -> Spoken {
    let mut spoken = Spoken::default();
    for number in numbers {
        let hears = (number >= since).then_some(1);
        spoken.sent(0, number, &[number as u8; 9], hears.into_iter(), now);
    }
    spoken
}
/// Asks until there is nothing more to ask. Returns the numbers asked for.
fn asked(missed: &mut Missed, now: Instant) -> Vec<u32> {
    let mut all = vec![];
    while missed.is_fetching() {
        let questions = missed.questions();
        assert!(questions.len() <= ON_THE_WAY);
        for (to, question) in questions {
            let Message::Ask {
                run, first, count, ..
            } = question
            else {
                panic!("{question:?}");
            };
            assert!(to == 7 && (1..=PART).contains(&count));
            all.extend((0..count).map(|n| first.wrapping_add(n)));
            missed.came(who().0, run, first, vec![], now);
        }
        missed.ended(now);
    }
    all
}

#[test]
fn only_what_is_missing_and_worth_hearing_is_offered() {
    let now = Instant::now();
    assert!(listener(0..500, &[], now).worth(now).is_empty());
    // The mixer has bridged that.
    let mut bridged = listener(0..500, &[(100, 103)], now);
    assert!(bridged.worth(now).is_empty() && !bridged.fetch(who().0, now));
    let mut missed = listener(0..500, &[(100, 110), (130, 140)], now);
    assert_eq!(missed.worth(now)[&7], Duration::from_millis(400));
    // As long as the speaker has it.
    assert!(missed.worth(now + T * 56).is_empty());
    // Coming in the middle of a sentence is no loss.
    assert!(listener(5000..5100, &[], now).worth(now).is_empty());
}

#[test]
fn what_came_late_but_played_and_what_repeats_is_no_gap() {
    let now = Instant::now();
    let mut missed = Missed::default();
    for number in [0, 1, 1, 0, 2, 3] {
        missed.played(who(), number, now);
    }
    assert!(missed.worth(now).is_empty());
}

#[test]
fn a_gap_is_asked_for_with_the_words_around_it() {
    let now = Instant::now();
    let mut missed = listener(0..1000, &[(300, 350), (360, 400), (800, 810)], now);
    assert!(missed.fetch(who().0, now));
    assert!(!missed.fetch(who().0, now), "twice at once");
    let wanted: Vec<u32> = (275..425).chain(775..835).collect();
    assert_eq!(asked(&mut missed, now), wanted);
    assert!(missed.worth(now).is_empty(), "offered again");
}

#[test]
fn numbers_may_wrap_and_a_long_loss_gives_its_end() {
    let now = Instant::now();
    let mut missed = Missed::default();
    missed.played(who(), u32::MAX - 100, now);
    missed.played(who(), 2000, now);
    assert_eq!(missed.worth(now)[&7], Duration::from_millis(20) * 2100);
    assert!(missed.fetch(who().0, now));
    let all = asked(&mut missed, now);
    assert_eq!(all.len(), LONGEST as usize);
}

#[test]
fn nobody_gets_what_was_not_for_them() {
    let now = Instant::now();
    let mut spoken = speaker(0..200, 100, now);
    let mut give = |member, ask, now| match spoken.give(member, ask, now) {
        Message::Part { frames, .. } => frames,
        other => panic!("{other:?}"),
    };
    // From before they came, of another stream, and by somebody who was never here.
    assert!(give(1, (1, 0, 40, 40), now).is_empty());
    assert!(give(1, (1, 5, 120, 40), now).is_empty());
    assert!(give(2, (1, 0, 120, 40), now).is_empty());
    assert!(give(1, (1, 0, 120, 41), now).is_empty());
    let half = give(1, (1, 0, 80, 40), now);
    assert!(half[..20].iter().all(Vec::is_empty));
    assert!(half[20..].iter().all(|f| f.len() == 9), "{half:?}");
    // Not said yet.
    assert!(give(1, (1, 0, 500, 40), now).is_empty());
    assert!(give(1, (1, 0, u32::MAX - 5, 40), now).is_empty());
}

#[test]
fn who_leaves_and_who_asks_without_end_gets_nothing() {
    let now = Instant::now();
    let mut spoken = speaker(0..200, 0, now);
    let mut given = 0;
    for _ in 0..1000 {
        if let Message::Part { frames, .. } = spoken.give(1, (1, 0, 0, PART), now) {
            given += frames.len();
        }
    }
    assert_eq!(given, KEPT as usize);
    let later = spoken.give(1, (1, 0, 0, PART), now + T);
    assert!(matches!(later, Message::Part { frames, .. } if !frames.is_empty()));
    spoken.left(1);
    let gone = spoken.give(1, (1, 0, 0, PART), now + T * 60);
    assert!(matches!(gone, Message::Part { frames, .. } if frames.is_empty()));
}

#[test]
fn a_minute_is_kept_and_no_more() {
    let now = Instant::now();
    let spoken = speaker(0..KEPT * 3, 0, now);
    assert_eq!(spoken.frames.len(), KEPT as usize);
    assert_eq!(spoken.frames[0].0, KEPT * 2);
}

#[test]
fn both_ways_of_packing_come_back_as_sound() {
    let now = Instant::now();
    let turn = std::f32::consts::TAU * 400.0 / crate::sound::RATE as f32;
    let tone = |n: usize| -> [i16; FRAME] {
        std::array::from_fn(|i| ((turn * (n * FRAME + i) as f32).sin() * 8000.0) as i16)
    };
    let (mut coder, mut packer) = (Coder::new().unwrap(), Packer::default());
    let small = |n: usize| coder.pack(&tone(n), 1).unwrap();
    let small: Vec<_> = (0..40).map(small).collect();
    let large: Vec<_> = (0..40).map(|n| packer.pack(&tone(n)).to_vec()).collect();
    for frames in [small, large] {
        let mut missed = listener(0..200, &[(100, 110)], now);
        assert!(missed.fetch(who().0, now));
        let (_, question) = missed.questions().remove(0);
        let Message::Ask { run, first, .. } = question else {
            panic!()
        };
        let part = Message::Part { run, first, frames };
        // As it goes over the wire.
        let Some(Message::Part { frames, .. }) = Message::read(&part.write()) else {
            panic!()
        };
        // Somebody else cannot answer in their place, nor to another question.
        let other = missed.came(MemberId::from(8), run, first, frames.clone(), now);
        assert_eq!(other, Came::Nothing);
        assert_eq!(
            missed.came(who().0, run, 3, frames.clone(), now),
            Came::Nothing
        );
        let Came::Sound(sound) = missed.came(who().0, run, first, frames, now) else {
            panic!("nothing");
        };
        assert_eq!(sound.len(), 40 * FRAME);
        let loud = sound[10 * FRAME..].iter().map(|s| s.unsigned_abs()).max();
        assert!((7000..9500).contains(&loud.unwrap()), "{loud:?}");
    }
}

#[test]
fn silence_and_nothing_left_end_it() {
    let now = Instant::now();
    let mut missed = listener(0..200, &[(100, 110)], now);
    assert!(missed.fetch(who().0, now));
    missed.questions();
    assert_eq!(missed.ended(now + T * 4), None);
    assert_eq!(missed.ended(now + PATIENCE), Some(Ended::Silent));
    let mut missed = listener(0..200, &[(100, 110)], now);
    assert!(missed.fetch(who().0, now));
    for (_, question) in missed.questions() {
        if let Message::Ask { run, first, .. } = question {
            missed.came(who().0, run, first, vec![], now);
        }
    }
    assert_eq!(missed.ended(now), Some(Ended::Expired));
}

#[test]
fn nonsense_is_refused_and_nothing_about_files_is_taken() {
    let ask = Message::Ask {
        run: 1,
        stream: 2,
        first: 3,
        count: 4,
    };
    let whole = ask.write();
    assert_eq!(Message::read(&whole), Some(ask));
    for n in 0..whole.len() {
        assert_eq!(Message::read(&whole[..n]), None);
    }
    for kind in 0..ASK {
        assert_eq!(Message::read(&[kind; 40]), None);
    }
    // A length beyond the end, and more frames than anybody asked for.
    let head = [&[PARTS][..], &[0; 8]].concat();
    assert_eq!(Message::read(&[&head[..], &[9, 1, 2]].concat()), None);
    assert_eq!(Message::read(&[&head[..], &[0; 41]].concat()), None);
    assert!(Message::read(&[&head[..], &[0; 40]].concat()).is_some());
}
