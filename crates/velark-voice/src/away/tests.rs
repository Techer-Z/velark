use super::*;
use std::sync::Mutex;

const T: Duration = Duration::from_secs(1);
const SOUND: [i16; crate::sound::FRAME] = [5; crate::sound::FRAME];

type Heards = Arc<Mutex<Vec<Heard>>>;
fn presence(never: bool) -> (Presence, Heards) {
    let heards = Heards::default();
    let to = heards.clone();
    let recorder = Recorder(Arc::new(move |heard| to.lock().unwrap().push(heard)));
    (Presence::new(Some(recorder), never), heards)
}
fn voices(heards: &Heards) -> Vec<String> {
    let name = |heard: &Heard| match heard {
        Heard::Voice { name, .. } => Some(name.clone()),
        _ => None,
    };
    heards.lock().unwrap().iter().filter_map(name).collect()
}

#[test]
fn nobody_is_heard_before_they_were_told_and_nobody_who_said_no() {
    let now = Instant::now();
    let (mut ours, heards) = presence(false);
    ours.heard(1, "ann", &SOUND, now);
    assert!(ours.leave(77, true, now));
    ours.heard(1, "ann", &SOUND, now);
    // An answer about another absence is none.
    ours.answered(1, "ann", 76, true);
    ours.heard(1, "ann", &SOUND, now);
    assert_eq!(voices(&heards), [""; 0]);

    ours.answered(1, "ann", 77, true);
    ours.answered(2, "ben", 77, false);
    for (member, name) in [(1, "ann"), (2, "ben"), (3, "old")] {
        ours.heard(member, name, &SOUND, now + T);
    }
    assert_eq!(voices(&heards), ["ann"]);
    ours.answered(1, "ann", 77, false);
    ours.heard(1, "ann", &SOUND, now + T);
    assert_eq!(voices(&heards), ["ann"]);
    let last = heards.lock().unwrap().last().cloned();
    assert_eq!(last, Some(Heard::Forget("ann".into())));

    ours.answered(1, "ann", 77, true);
    assert!(ours.come_back(now + T * 9).is_some());
    ours.heard(1, "ann", &SOUND, now + T * 9);
    assert_eq!(voices(&heards), ["ann"]);
    let last = heards.lock().unwrap().last().cloned();
    assert_eq!(last, Some(Heard::Over { at: T * 9 }));
    assert_eq!(ours.come_back(now), None);
}

#[test]
fn a_no_after_we_are_back_still_counts() {
    let now = Instant::now();
    let (mut ours, heards) = presence(false);
    ours.leave(1, true, now);
    ours.answered(1, "ann", 1, true);
    ours.heard(1, "ann", &SOUND, now);
    ours.come_back(now);
    ours.answered(1, "ann", 1, false);
    let last = heards.lock().unwrap().last().cloned();
    assert_eq!(last, Some(Heard::Forget("ann".into())));
}

#[test]
fn without_a_recap_nobody_is_heard_or_asked() {
    let now = Instant::now();
    let (mut ours, heards) = presence(false);
    assert!(!ours.leave(1, false, now));
    ours.answered(1, "ann", 1, true);
    ours.heard(1, "ann", &SOUND, now);
    ours.come_back(now);
    assert!(heards.lock().unwrap().is_empty());
    let mut none = Presence::new(None, false);
    assert!(
        !none.leave(1, true, now),
        "there is nothing that could make one"
    );
}

#[test]
fn who_loses_the_connection_has_to_be_told_again() {
    let now = Instant::now();
    let (mut ours, heards) = presence(false);
    ours.leave(1, true, now);
    assert!(ours.news_for(5, now).is_some());
    assert!(ours.news_for(5, now).is_none(), "told twice");
    ours.answered(5, "ann", 1, true);
    ours.lost(now + T);
    // Number 5 may be somebody else now.
    ours.heard(5, "ben", &SOUND, now + T * 3);
    ours.found_again(now + T * 3);
    ours.heard(5, "ben", &SOUND, now + T * 3);
    assert_eq!(voices(&heards), [""; 0]);
    let gap = Heard::Gap { from: T, to: T * 3 };
    assert!(heards.lock().unwrap().contains(&gap));
    let Some(Message::Away { since, away, .. }) = ours.news_for(5, now + T * 4) else {
        panic!("not told again");
    };
    assert!(away && since == T * 4);
}

#[test]
fn what_the_user_said_about_a_recap_is_kept() {
    let now = Instant::now();
    let yes = |yes| Some(Message::May { id: 9, yes });
    for (never, by_hand) in [(false, false), (true, true)] {
        let (mut mine, _) = presence(never);
        let news = (9, true, true, Duration::ZERO);
        assert_eq!(mine.told(3, news, now).2, yes(!never));
        assert_eq!(mine.take_part(3, by_hand), yes(by_hand));
        // They come back under another number, still away.
        mine.lost(now);
        let (state, live, answer) = mine.told(4, (9, true, true, T * 60), now);
        assert!(!live && answer == yes(by_hand), "{never} {answer:?}");
        assert!(matches!(state, State::Away { ours: Some(ours), .. } if ours == by_hand));
        // The next time is another time.
        assert!(matches!(
            mine.told(4, (10, true, true, Duration::ZERO), now),
            (_, true, Some(Message::May { id: 10, yes })) if yes == !never
        ));
        assert_eq!(mine.take_part(8, true), None);
    }
}

#[test]
fn messages_come_through_whole_or_not_at_all() {
    let away = Message::Away {
        id: 7,
        away: true,
        recap: false,
        since: Duration::from_millis(1234),
    };
    for message in [away, Message::May { id: 7, yes: true }] {
        let whole = message.write();
        assert_eq!(Message::read(&whole), Some(message));
        for n in 0..whole.len() {
            assert_eq!(Message::read(&whole[..n]), None);
        }
        assert_eq!(Message::read(&[&whole[..], &[0]].concat()), None);
    }
    let unclear = Message::read(&[MAY, 0, 0, 0, 7, 3]);
    assert_eq!(unclear, Some(Message::May { id: 7, yes: false }));
}
