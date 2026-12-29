//! The entry point for a fuzzer that is guided by coverage, see `fuzz/README.md`. Its peers have
//! passed the handshake and send whatever the input says. Not part of the crate otherwise.
use super::*;
use crate::{Hear, Limits, StreamKind, hub::Hub, part::Role};
use std::{collections::VecDeque, sync::OnceLock, time::Duration};
use velark_native::{CloseReason, Config, ConnId, Endpoint, Identity};

const NAMES: [&str; 2] = ["a", "b"];

/// Two sessions. Only the engine can make their names, which takes far longer than the rest.
fn sessions(now: Instant) -> [ConnId; 2] {
    static MADE: OnceLock<[ConnId; 2]> = OnceLock::new();
    *MADE.get_or_init(|| {
        let config = Config::new(Identity::from_private([1; 32]), vec![]);
        let mut engine = Endpoint::new(now, config).expect("a valid configuration");
        [2, 3].map(|n| {
            let key = Identity::from_private([n; 32]).public();
            let to = ([192, 0, 2, n], 5).into();
            engine.connect(now, to, key).expect("room for a session")
        })
    })
}

/// Messages of two clients to a server, or of a server to a client, between things that the
/// application does.
///
/// The first byte of the input says who we are. The rest is a list of steps, and each begins with
/// a byte that says what to do.
pub fn messages(data: &[u8]) {
    let Some((&role, mut data)) = data.split_first() else {
        return;
    };
    let role = match role % 2 {
        0 => Role::Server,
        _ => Role::Client,
    };
    let mut now = Instant::now();
    let limits = Limits::default();
    let mut hub = Hub::new(role, &limits);
    let peers = &sessions(now)[..if role == Role::Server { 2 } else { 1 }];
    // Both agree on everything, since no input would get past that often.
    let hello = crate::hello::Hello::new(&limits).write();
    let meet = |hub: &mut Hub, now, i: usize| {
        hub.connected(now, peers[i], [i as u8; 32]);
        hub.message(now, peers[i], 0, &hello);
        hub.message(now, peers[i], 0, &[crate::hello::WELCOME]);
    };
    (0..peers.len()).for_each(|i| meet(&mut hub, now, i));
    let mut asked = VecDeque::new();
    let mut answers = VecDeque::new();
    while let Some((&step, rest)) = data.split_first() {
        data = rest;
        let more = usize::from(step >> 3);
        let room = RoomId(more as u16 % 4);
        let key = more as u32 % 5;
        match step & 7 {
            0..=3 => {
                let Some((len, rest)) = data.split_first_chunk() else {
                    return;
                };
                let len = u16::from_be_bytes(*len);
                let peer = peers[usize::from(len >> 15) % peers.len()];
                let len = usize::from(len & 0x7fff).min(rest.len());
                let (message, rest) = rest.split_at(len);
                data = rest;
                hub.message(now, peer, more as u8 % 10, message);
            }
            4 => {
                now += Duration::from_millis((more * more * more) as u64);
                hub.tick(now);
            }
            5 if role == Role::Client => hub.with(now, |p, _, out| match more % 4 {
                0 | 1 => answers.extend(p.rooms.join(NAMES[more % 2].into(), b"", out)),
                2 => drop(p.rooms.send(room, &[step; 100], out)),
                _ => drop(p.rooms.leave(room, None, out)),
            }),
            5 => hub.with(now, |p, now, out| match more % 8 {
                0 => drop(p.rooms.send(room, &[step; 100], out)),
                1 | 2 => drop(p.state.set(room, key, &vec![step; more * 100])),
                3 => drop(p.state.remove(room, key)),
                4 => drop(p.rooms.kick(room, MemberId(key), 1, out)),
                5 => drop(p.streams.hear(room, StreamKind::Voice, Hear::Too)),
                6 => drop(p.streams.hear(room, StreamKind::Data, Hear::Alone)),
                _ => drop(p.streams.start(now, room, None, StreamKind::Data, out)),
            }),
            6 => {
                if let Some(JoinRequest(ask)) = asked.pop_front() {
                    hub.with(now, |p, _, out| match more % 4 {
                        0 => p.rooms.drop_request(ask.peer, ask.serial, out),
                        _ => drop(p.rooms.accept(ask.peer, ask.serial, out)),
                    });
                }
            }
            // One goes and another comes.
            _ => {
                let i = more % peers.len();
                hub.closed(now, peers[i], CloseReason::Idle);
                meet(&mut hub, now, i);
            }
        }
        while hub.action().is_some() {}
        for (_, event) in hub.take_caused() {
            if let Event::JoinRequest(ask) = event {
                asked.push_back(ask);
            }
        }
        // As an application that keeps the newest only.
        asked.truncate(16);
        while answers.len() > 4 {
            answers.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    /// Keeps the entry point alive between runs of the fuzzer, and searches a little.
    #[test]
    fn random_messages_do_no_harm() {
        let mut dice = 5_u64;
        let mut roll = || {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            (dice >> 16) as usize
        };
        for _ in 0..3000 {
            let mut data = vec![roll() as u8];
            for _ in 0..roll() % 40 {
                let len = roll() % 30;
                data.push(roll() as u8);
                data.extend([(roll() % 2 * 128) as u8, len as u8]);
                // Kinds of messages are small numbers, and so is most of what they hold.
                data.push((roll() % 0x51) as u8);
                data.extend((1..len.max(1)).map(|_| (roll() % 8) as u8));
            }
            super::messages(&data);
        }
    }
}
