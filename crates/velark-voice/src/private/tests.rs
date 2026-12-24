use super::*;
use std::collections::VecDeque;

const ROOM: PublicKey = [7; 32];
const SECRET: Secret = Secret([9; 16]);

fn person(me: u32, name: &str) -> Private {
    Private::new(SECRET, ROOM, name, me).unwrap()
}

/// A room that passes everything on and keeps a copy.
#[derive(Default)]
struct Room {
    here: BTreeMap<u32, Private>,
    seen: Vec<(u32, Vec<u8>)>,
    said: Vec<(u32, String, String)>,
}
impl Room {
    fn enter(&mut self, new: Private) {
        let me = new.me;
        self.here.insert(me, new);
        let all: Vec<u32> = self.here.keys().copied().collect();
        let mut out = VecDeque::new();
        for &other in all.iter().filter(|m| **m != me) {
            for (at, who) in [(other, me), (me, other)] {
                let hello = self.here.get_mut(&at).unwrap().joined(who);
                out.extend(hello.map(|body| (at, body)));
            }
        }
        self.pass_on(out);
    }
    fn leave(&mut self, gone: u32) -> Private {
        let gone_one = self.here.remove(&gone).unwrap();
        let mut out = VecDeque::new();
        for (&me, person) in &mut self.here {
            out.extend(person.left(gone).map(|body| (me, body)));
        }
        self.pass_on(out);
        gone_one
    }
    fn pass_on(&mut self, mut out: VecDeque<(u32, Vec<u8>)>) {
        while let Some((from, body)) = out.pop_front() {
            for (&me, person) in self.here.iter_mut().filter(|(m, _)| **m != from) {
                match person.receive(from, &body) {
                    Got::Handshake(reply) => out.extend(reply.map(|r| (me, r))),
                    Got::Said { name, body, missed } => {
                        assert_eq!(missed, 0);
                        self.said.push((me, name, String::from_utf8(body).unwrap()));
                    }
                    Got::Refused => {}
                }
            }
            self.seen.push((from, body));
        }
    }
    fn say(&mut self, from: u32, text: &str) -> Vec<(u32, String, String)> {
        let body = self.here.get_mut(&from).unwrap().say(text.as_bytes());
        self.pass_on([(from, body.unwrap())].into());
        std::mem::take(&mut self.said)
    }
}
fn pair() -> Room {
    let mut room = Room::default();
    room.enter(person(1, "ann"));
    room.enter(person(2, "ben"));
    room
}

#[test]
fn everybody_understands_everybody_whoever_came_first() {
    let mut room = Room::default();
    // A number can be given again, so the newcomer is not always the highest.
    let people = [(5, "ann"), (2, "ben"), (9, "mia"), (1, "leo"), (7, "kim")];
    for (n, (id, name)) in people.into_iter().enumerate() {
        room.enter(person(id, name));
        assert!(room.here.values().all(|p| p.strangers().next().is_none()));
        for (from, name) in &people[..=n] {
            let heard = room.say(*from, "hello");
            assert_eq!(heard.len(), n);
            assert!(heard.iter().all(|h| h.1 == *name && h.2 == "hello"));
            let frame = room.here.get_mut(from).unwrap().talk(&[3; 483]).unwrap();
            assert_eq!(frame.len(), 483 + EXTRA);
            for (_, other) in room.here.iter_mut().filter(|(m, _)| *m != from) {
                assert_eq!(other.hear(*from, &frame).unwrap(), [3; 483]);
                assert_eq!(other.hear(*from, &frame), None, "again");
            }
        }
    }
}

#[test]
fn the_room_finds_nothing_readable() {
    let mut room = pair();
    room.say(1, "the treasure is under the oak");
    let all: Vec<u8> = room.seen.iter().flat_map(|(_, b)| b.clone()).collect();
    let has = |what: &[u8]| all.windows(what.len()).any(|w| w == what);
    assert!(!has(b"treasure") && !has(b"ann") && !has(b"ben"));
    assert!(!has(&SECRET.0));
    let ann = &room.here[&1].ours;
    assert!(!has(&*ann.chat.root) && !has(&*ann.voice.root));
}

#[test]
fn without_the_secret_nobody_takes_part() {
    for (secret, room_key) in [(Secret([8; 16]), ROOM), (SECRET, [6; 32])] {
        for id in [1, 3] {
            let mut room = Room::default();
            room.enter(person(2, "ann"));
            room.enter(Private::new(secret, room_key, "eve", id).unwrap());
            assert_eq!(room.here[&2].strangers().collect::<Vec<_>>(), [id]);
            assert_eq!(room.here[&id].name(2), None);
            assert_eq!(room.say(2, "secret"), []);
            assert_eq!(room.say(id, "it is me, ann"), []);
        }
    }
    // Nor who just writes, or speaks, as in a room that is not private.
    let mut room = pair();
    let ann = room.here.get_mut(&1).unwrap();
    for body in [
        &b"hello"[..],
        b"",
        &[MARK],
        &[MARK, SAID],
        &[MARK, 99, 0, 0, 0, 1],
    ] {
        assert_eq!(ann.receive(2, body), Got::Refused);
        assert_eq!(ann.receive(3, body), Got::Refused);
    }
    assert_eq!(ann.hear(2, &[0; 483]), None);
}

#[test]
fn who_comes_later_cannot_read_what_was_said_before() {
    let mut room = pair();
    room.say(1, "before mia");
    let voice = room.here.get_mut(&1).unwrap().talk(b"voice").unwrap();
    let before = room.seen.clone();
    room.enter(person(3, "mia"));
    let mia = room.here.get_mut(&3).unwrap();
    // Even if she had not looked at the counts.
    let Some(Peer::Met(ann)) = mia.peers.get_mut(&1) else {
        panic!()
    };
    let chat = std::mem::take(&mut ann.chains.chat.count);
    let voices = std::mem::take(&mut ann.chains.voice.count);
    for (from, body) in before {
        assert!(!matches!(mia.receive(from, &body), Got::Said { .. }));
    }
    assert_eq!(mia.hear(1, &voice), None);
    let Some(Peer::Met(ann)) = mia.peers.get_mut(&1) else {
        panic!()
    };
    (ann.chains.chat.count, ann.chains.voice.count) = (chat, voices);
    assert_eq!(room.say(1, "after").len(), 2);
}

#[test]
fn who_left_cannot_read_on_not_even_with_the_room() {
    let mut room = pair();
    room.enter(person(3, "mia"));
    let start = room.seen.len();
    let mut mia = room.leave(3);
    assert!(room.seen.len() > start, "nobody gave out new keys");
    for round in ["after", "and later"] {
        assert_eq!(room.say(1, round), [(2, "ann".into(), round.into())]);
        assert_eq!(room.say(2, round), [(1, "ben".into(), round.into())]);
    }
    let voice = room.here.get_mut(&1).unwrap().talk(b"voice").unwrap();
    for (from, body) in room.seen[start..].iter().cloned() {
        assert!(!matches!(mia.receive(from, &body), Got::Said { .. }));
    }
    assert_eq!(mia.hear(1, &voice), None);
    assert_eq!(
        room.here.get_mut(&2).unwrap().hear(1, &voice).unwrap(),
        b"voice"
    );
    // Nor speak for those whose keys they had.
    let Some(Peer::Met(ann)) = mia.peers.get_mut(&1) else {
        panic!()
    };
    let mut forged = vec![MARK, SAID];
    ann.chains.chat.count += 9;
    ann.chains.chat.seal(&mut forged, b"send money").unwrap();
    let ben = room.here.get_mut(&2).unwrap();
    assert_eq!(ben.receive(1, &forged), Got::Refused);
    // Whoever comes then understands all.
    room.enter(person(4, "leo"));
    for from in [1, 2, 4] {
        assert_eq!(room.say(from, "hello").len(), 2);
    }
}

#[test]
fn many_coming_and_going_still_understand_each_other() {
    let mut room = Room::default();
    for id in 1..=12 {
        room.enter(person(id, &format!("p{id}")));
        if id % 3 == 0 {
            room.leave(id - 1);
        }
    }
    let here: Vec<u32> = room.here.keys().copied().collect();
    assert_eq!(here.len(), 8);
    for from in here {
        assert_eq!(room.say(from, "hello").len(), 7);
    }
}

#[test]
fn new_keys_cost_no_word_that_was_on_its_way() {
    let mut room = pair();
    room.enter(person(3, "mia"));
    let talk = |room: &mut Room, what: &[u8]| {
        let ann = room.here.get_mut(&1).unwrap();
        ann.talk(what).unwrap()
    };
    let (first, second) = (talk(&mut room, b"1"), talk(&mut room, b"2"));
    let held_back = room.here.get_mut(&1).unwrap().say(b"lost");
    assert!(held_back.is_some());
    room.leave(3);
    let third = talk(&mut room, b"3");
    let next = room.here.get_mut(&1).unwrap().say(b"next").unwrap();
    let ben = room.here.get_mut(&2).unwrap();
    assert_eq!(ben.hear(1, &first).unwrap(), b"1");
    assert_eq!(ben.hear(1, &first), None, "again");
    assert_eq!(ben.hear(1, &third).unwrap(), b"3");
    assert_eq!(ben.hear(1, &second), None, "the old key is gone by now");
    // And it still shows that the room kept something.
    let Got::Said { missed, .. } = ben.receive(1, &next) else {
        panic!()
    };
    assert_eq!(missed, 1);
}

#[test]
fn forged_new_keys_change_nothing() {
    let mut room = pair();
    room.enter(person(3, "mia"));
    let start = room.seen.len();
    let ann = room.here.get_mut(&1).unwrap();
    let genuine = ann.left(3).unwrap();
    let ben = room.here.get_mut(&2).unwrap();
    for at in [6, 40, genuine.len() - 1] {
        let mut bad = genuine.clone();
        bad[at] ^= 1;
        assert_eq!(ben.receive(1, &bad), Got::Refused);
    }
    for length in 0..genuine.len() {
        assert_eq!(ben.receive(1, &genuine[..length]), Got::Refused);
    }
    assert_eq!(ben.receive(3, &genuine), Got::Refused, "of another");
    assert_eq!(ben.receive(1, &genuine), Got::Handshake(None));
    assert_eq!(ben.receive(1, &genuine), Got::Refused, "again");
    assert_eq!(room.seen.len(), start);
}

#[test]
fn a_stranger_who_leaves_changes_no_keys() {
    let mut room = pair();
    let ann = room.here.get_mut(&1).unwrap();
    ann.joined(9);
    assert_eq!(ann.left(9), None);
    assert_eq!(ann.left(8), None);
}

#[test]
fn the_room_cannot_repeat_change_or_swap_anything() {
    let mut room = pair();
    room.say(1, "yes");
    let (_, yes) = room.seen.pop().unwrap();
    let ben = room.here.get_mut(&2).unwrap();
    assert_eq!(ben.receive(1, &yes), Got::Refused, "said once only");
    let ann = room.here.get_mut(&1).unwrap();
    let no = ann.say(b"no").unwrap();
    let frame = ann.talk(b"frame").unwrap();
    assert_eq!(
        ann.receive(2, &no),
        Got::Refused,
        "not as if ben had said it"
    );
    let ben = room.here.get_mut(&2).unwrap();
    for at in 0..no.len() {
        let mut wrong = no.clone();
        wrong[at] ^= 1;
        assert!(!matches!(ben.receive(1, &wrong), Got::Said { .. }), "{at}");
    }
    for end in 0..no.len() {
        assert_eq!(ben.receive(1, &no[..end]), Got::Refused);
    }
    // Voice is no text and text is no voice.
    let as_text = [&[MARK, SAID][..], &frame].concat();
    assert_eq!(ben.receive(1, &as_text), Got::Refused);
    assert_eq!(ben.hear(1, &no[2..]), None);
    // None of that has harmed the genuine ones.
    assert!(matches!(ben.receive(1, &no), Got::Said { missed: 0, .. }));
    assert_eq!(ben.hear(1, &frame).unwrap(), b"frame");
}

#[test]
fn a_message_held_back_is_noticed() {
    let mut room = pair();
    let ann = room.here.get_mut(&1).unwrap();
    let all = ["do", "not", "go"].map(|text| ann.say(text.as_bytes()).unwrap());
    let ben = room.here.get_mut(&2).unwrap();
    assert!(matches!(
        ben.receive(1, &all[0]),
        Got::Said { missed: 0, .. }
    ));
    assert!(matches!(
        ben.receive(1, &all[2]),
        Got::Said { missed: 1, .. }
    ));
    assert_eq!(ben.receive(1, &all[1]), Got::Refused, "too late");
}

#[test]
fn an_old_visit_cannot_be_played_again() {
    let mut old = pair();
    old.say(1, "come at once");
    let seen = old.seen;
    // Ben is new, under the same number, and the room plays ann from its recording.
    let mut ben = person(2, "ben");
    assert_eq!(ben.joined(1), None);
    for (from, body) in &seen {
        if *from == 1 {
            assert!(!matches!(ben.receive(1, body), Got::Said { .. }));
        }
    }
    assert_eq!(ben.name(1), None);
    // Nor ben to a new ann.
    let mut ann = person(1, "ann");
    ann.joined(2).unwrap();
    for (from, body) in &seen {
        if *from == 2 {
            assert_eq!(ann.receive(2, body), Got::Refused);
        }
    }
    // The genuine answer still works after all that.
    let hello = {
        let mut fresh = person(1, "ann");
        fresh.joined(2).unwrap()
    };
    let mut ben = person(2, "ben");
    assert!(matches!(ben.receive(1, &hello), Got::Handshake(Some(_))));
    assert_eq!(ben.receive(1, &hello), Got::Refused, "once for each member");
}

#[test]
fn a_forged_step_does_not_spoil_the_genuine_one() {
    let (mut ann, mut ben) = (person(1, "ann"), person(2, "ben"));
    let spoil = |who: &mut Private, from: u32, good: &[u8]| {
        for at in [6, 40, good.len() - 1] {
            let mut bad = good.to_vec();
            bad[at] ^= 1;
            assert_eq!(who.receive(from, &bad), Got::Refused);
        }
        assert_eq!(who.receive(from, &good[..20]), Got::Refused);
        match who.receive(from, good) {
            Got::Handshake(next) => next,
            _ => panic!("the genuine one is refused"),
        }
    };
    let hello = ann.joined(2).unwrap();
    let answer = spoil(&mut ben, 1, &hello).unwrap();
    let keys = spoil(&mut ann, 2, &answer).unwrap();
    assert_eq!(spoil(&mut ben, 1, &keys), None);
    assert_eq!((ann.name(2), ben.name(1)), (Some("ben"), Some("ann")));
}

#[test]
fn a_mirror_is_no_friend() {
    let mut ann = person(1, "ann");
    let hello = ann.joined(2).unwrap();
    let mut to_ann = hello.clone();
    to_ann[2..6].copy_from_slice(&1u32.to_be_bytes());
    for from in [0, 1, 2, 3] {
        assert!(!matches!(
            ann.receive(from, &hello),
            Got::Handshake(Some(_))
        ));
        assert_eq!(ann.receive(from, &to_ann), Got::Refused);
    }
    assert_eq!(ann.name(2), None);
}

#[test]
fn the_keys_say_who_it_is_and_not_the_room() {
    let mut room = pair();
    assert_eq!(room.here[&2].name(1), Some("ann"));
    assert_eq!(room.here[&1].name(2), Some("ben"));
    // Somebody who comes back is another member.
    room.here.remove(&2);
    room.here.get_mut(&1).unwrap().left(2);
    assert_eq!(room.here[&1].name(2), None);
    room.enter(person(3, "ben"));
    assert_eq!(room.here[&1].name(3), Some("ben"));
    // A name that could deceive is none.
    room.enter(person(4, "a\u{202e}b"));
    assert_eq!(room.here[&1].name(4), None);
}

#[test]
fn someone_silent_is_still_understood_after_many_came() {
    let mut room = pair();
    let ann = room.here.get_mut(&1).unwrap();
    for _ in 0..MOST_STEPS {
        ann.ours.next();
    }
    assert_eq!(room.say(1, "still here").len(), 1);
    // A number that the room made up costs little and changes nothing.
    let mut wrong = room.here.get_mut(&1).unwrap().say(b"x").unwrap();
    wrong[2..6].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(
        room.here.get_mut(&2).unwrap().receive(1, &wrong),
        Got::Refused
    );
    let next = room.here.get_mut(&1).unwrap().say(b"y").unwrap();
    let got = room.here.get_mut(&2).unwrap().receive(1, &next);
    assert!(matches!(got, Got::Said { missed: 1, .. }));
}

#[test]
fn a_count_is_never_used_twice() {
    let mut chain = Chain::new(Key::default(), 0, u32::MAX - 1);
    let mut out = vec![];
    assert!(chain.seal(&mut out, b"last").is_some());
    let length = out.len();
    assert!(chain.seal(&mut out, b"one too many").is_none());
    assert_eq!(out.len(), length);
}

#[test]
fn a_number_made_up_far_ahead_is_cheap_the_second_time() {
    let mut room = pair();
    let good = room.here.get_mut(&1).unwrap().say(b"x").unwrap();
    let ben = room.here.get_mut(&2).unwrap();
    let mut bad = good.clone();
    bad[2..6].copy_from_slice(&MOST_STEPS.to_be_bytes());
    let start = std::time::Instant::now();
    for _ in 0..1000 {
        assert_eq!(ben.receive(1, &bad), Got::Refused);
    }
    // Hashed anew each time, this takes many seconds in a test build.
    assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
    assert!(matches!(ben.receive(1, &good), Got::Said { missed: 0, .. }));
}
