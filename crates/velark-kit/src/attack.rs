//! Failing proofs of the attack review. Each is ignored; run with `--ignored`.
use crate::{
    Event, Identity, JoinError, Limits, MemberId, Node, Reason, Room, RoomError, StreamKind,
};
use std::{collections::BTreeMap, net::Ipv4Addr, task::Poll, time::Duration};
use tokio::time::{sleep, timeout};

async fn soon<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(20), f).await.expect("stuck")
}
/// A server and one client for each of `limits`.
async fn nodes(server: Limits, limits: &[Limits]) -> (Node, Vec<Node>) {
    let ids: Vec<_> = limits
        .iter()
        .map(|_| Identity::generate().unwrap())
        .collect();
    let keys: Vec<_> = ids.iter().map(Identity::public).collect();
    let id = Identity::generate().unwrap();
    let key = id.public();
    let local = (Ipv4Addr::LOCALHOST, 0).into();
    let server = Node::listen(local, id, keys, server).await.unwrap();
    let mut clients = vec![];
    for (id, limits) in ids.into_iter().zip(limits) {
        let c = Node::connect(server.local_addr(), key, id, *limits);
        clients.push(soon(c).await.unwrap());
    }
    (server, clients)
}
/// The room as the server and as the client has it, and the member id.
async fn enter(server: &mut Node, client: &Node) -> (Room, Room, MemberId) {
    let (mine, theirs) = tokio::join!(soon(client.join("a", b"")), async {
        loop {
            if let Event::JoinRequest(ask) = soon(server.next()).await.unwrap() {
                return ask.accept().await.unwrap();
            }
        }
    });
    let mine = mine.unwrap();
    let me = mine.me().await.unwrap();
    (theirs, mine, me)
}
/// What a node hears until it is quiet for a while.
async fn drain(node: &mut Node) -> Vec<Event> {
    let mut all = vec![];
    while let Ok(Ok(e)) = timeout(Duration::from_millis(700), node.next()).await {
        all.push(e);
    }
    all
}
fn lost(events: &[Event]) -> Option<Reason> {
    events.iter().find_map(|e| match e {
        Event::Disconnected { reason, .. } => Some(*reason),
        _ => None,
    })
}
fn messages(events: &[Event]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, Event::Message { .. }))
        .count()
}

#[tokio::test]
#[ignore = "attack: a burst of five broadcasts ends every member's session as Slow"]
async fn a_burst_from_the_server_app_does_not_drop_members() {
    let (mut server, mut c) = nodes(Limits::default(), &[Limits::default()]).await;
    let (room, ..) = enter(&mut server, &c[0]).await;
    for _ in 0..8 {
        let _ = room.send(&[1; 60_000]).await;
    }
    let heard = drain(&mut c[0]).await;
    assert_eq!((lost(&heard), messages(&heard)), (None, 8));
}

#[tokio::test]
#[ignore = "attack: one member's talk, relayed as documented, gets another disconnected"]
async fn what_one_member_says_does_not_drop_another() {
    let l = Limits::default();
    let (mut server, mut c) = nodes(l, &[l, l]).await;
    let (_, talker, _) = enter(&mut server, &c[0]).await;
    enter(&mut server, &c[1]).await;
    drain(&mut server).await;
    // The server application is busy for a moment.
    for _ in 0..3 {
        for _ in 0..4 {
            talker.send(&[1; 60_000]).await.unwrap();
        }
        sleep(Duration::from_millis(300)).await;
    }
    // Now it catches up, with the loop of the design.
    while let Ok(Ok(e)) = timeout(Duration::from_millis(500), server.next()).await {
        if let Event::Message { room, from, body } = e {
            room.send_to_others(from, &body).await.unwrap();
        }
    }
    let heard = drain(&mut c[1]).await;
    assert_eq!(lost(&heard), None, "{} of 12 arrived", messages(&heard));
}

#[tokio::test]
#[ignore = "attack: send returns Ok and then the honest client is disconnected as Slow"]
async fn a_client_that_sends_ten_large_messages_stays() {
    let (mut server, mut c) = nodes(Limits::default(), &[Limits::default()]).await;
    let (_, room, _) = enter(&mut server, &c[0]).await;
    for _ in 0..10 {
        let _ = room.send(&[1; 60_000]).await;
    }
    let at_server = drain(&mut server).await;
    let at_client = drain(&mut c[0]).await;
    assert_eq!((lost(&at_client), messages(&at_server)), (None, 10));
}

#[tokio::test]
async fn a_member_that_takes_little_does_not_silence_the_others() {
    let l = Limits::default();
    let mut small = l;
    small.message = 10;
    let (mut server, mut c) = nodes(l, &[l, l, small]).await;
    let (room, _, speaker) = enter(&mut server, &c[0]).await;
    enter(&mut server, &c[1]).await;
    let kept_out = soon(c[2].join("a", b"")).await.map(|_| ());
    assert_eq!(kept_out, Err(JoinError::LimitsTooSmall));
    let sent = room.send_to_others(speaker, &[1; 100]).await;
    let heard = messages(&drain(&mut c[1]).await);
    assert_eq!((sent, heard), (Ok::<_, RoomError>(()), 1));
}

#[tokio::test]
#[ignore = "attack: close() throws away what send had accepted"]
async fn closing_delivers_what_was_sent_before() {
    let (mut server, mut c) = nodes(Limits::default(), &[Limits::default()]).await;
    let (_, room, _) = enter(&mut server, &c[0]).await;
    for _ in 0..3 {
        room.send(&[1; 60_000]).await.unwrap();
    }
    soon(c.pop().unwrap().close()).await;
    assert_eq!(messages(&drain(&mut server).await), 3);
}

#[tokio::test]
#[ignore = "attack: a cancelled open_stream leaves a stream that never ends"]
async fn cancelled_opens_leave_no_stream_behind() {
    let (mut server, c) = nodes(Limits::default(), &[Limits::default()]).await;
    let (_, room, _) = enter(&mut server, &c[0]).await;
    for _ in 0..8 {
        // Polled once, so that it is asked for, and then given up.
        let mut open = Box::pin(room.open_stream(StreamKind::Voice));
        std::future::poll_fn(|cx| {
            let _ = open.as_mut().poll(cx);
            Poll::Ready(())
        })
        .await;
    }
    let heard = drain(&mut server).await;
    let opened = heard
        .iter()
        .filter(|e| matches!(e, Event::StreamOpened { .. }))
        .count();
    let closed = heard
        .iter()
        .filter(|e| matches!(e, Event::StreamClosed { .. }))
        .count();
    let ninth = room.open_stream(StreamKind::Voice).await.map(|_| ());
    assert_eq!((ninth, opened - closed), (Ok(()), 0));
}

#[tokio::test]
async fn state_larger_than_the_client_allows_does_not_end_its_session() {
    let l = Limits::default();
    let mut small = l;
    small.state_keys = 10;
    let (mut server, mut c) = nodes(l, &[l, small]).await;
    let (room, ..) = enter(&mut server, &c[0]).await;
    for key in 0..20 {
        room.set(key, b"v").await.unwrap();
    }
    let kept_out = soon(c[1].join("a", b"")).await.map(|_| ());
    assert_eq!(kept_out, Err(JoinError::LimitsTooSmall));
    assert_eq!(lost(&drain(&mut c[1]).await), None);
}

#[tokio::test]
#[ignore = "attack: state events of an earlier membership survive leave and join"]
async fn a_leave_and_join_does_not_bring_back_a_removed_key() {
    let l = Limits::default();
    let (mut server, mut c) = nodes(l, &[l, l]).await;
    let (room, mine, _) = enter(&mut server, &c[0]).await;
    enter(&mut server, &c[1]).await;
    room.set(1, b"old").await.unwrap();
    soon(async {
        while mine.get(1).await.unwrap().is_none() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    // Leave before the event was read; the application forgets the world.
    mine.leave().await.unwrap();
    let mut world = BTreeMap::new();
    room.remove(1).await.unwrap();
    let (_, mine, _) = enter(&mut server, &c[0]).await;
    for e in drain(&mut c[0]).await {
        if let Event::State { key, value, .. } = e {
            match value {
                Some(v) => world.insert(key, v),
                None => world.remove(&key),
            };
        }
    }
    assert_eq!(mine.get(1).await.unwrap(), None);
    assert!(world.is_empty(), "{world:?}");
}

#[tokio::test]
async fn the_largest_state_limit_works() {
    let l = Limits::default();
    let mut most = l;
    most.state_keys = usize::MAX;
    let (mut server, c) = nodes(l, &[most]).await;
    let (room, mine, _) = enter(&mut server, &c[0]).await;
    sleep(Duration::from_millis(500)).await;
    room.set(1, b"v").await.unwrap();
    sleep(Duration::from_millis(500)).await;
    assert_eq!(mine.get(1).await, Ok(Some(b"v".to_vec())));
}

#[tokio::test]
async fn limits_of_zero_refuse_things_and_break_nothing() {
    let none = Limits {
        message: 0,
        calls: 0,
        streams: 0,
        incoming_streams: 0,
        state_keys: 0,
        state_bytes: 0,
        state_removals: 0,
        state_rate: 0,
        ..Limits::default()
    };
    let (mut server, c) = nodes(none, &[none]).await;
    let (room, mine, _) = enter(&mut server, &c[0]).await;
    assert_eq!(room.send(b"x").await, Err(RoomError::TooLarge));
    assert_eq!(mine.send(b"x").await, Err(RoomError::TooLarge));
    assert!(room.set(1, b"v").await.is_err());
    assert!(mine.open_stream(StreamKind::Voice).await.is_err());
    let call = c[0].call(1, b"", Duration::from_secs(1));
    assert!(soon(call).await.is_err());

    let mut alone = none;
    alone.rooms = 0;
    alone.members = 0;
    let (_server, c) = nodes(alone, &[alone]).await;
    let joined = soon(c[0].join("a", b"")).await.map(|_| ());
    assert_eq!(joined, Err(JoinError::Full));
}
