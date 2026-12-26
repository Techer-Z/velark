//! A guest with a good invite and a bad program: whatever it sends ends its own session
//! and nothing else.
use crate::{
    BROKEN, Guest, Host, HostConfig, JoinConfig,
    wire::{self, CHUNK, CONTROL, DATAGRAMS, WINDOW},
};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use velark_native::{CloseReason, Config, ConnId, Event, Identity, net::AsyncSocket};

const LOCAL: &str = "127.0.0.1:0";

async fn host(tcp: Option<SocketAddr>, udp: Option<SocketAddr>) -> Host {
    let mut config = HostConfig::new(Identity::generate().unwrap());
    config.listen = LOCAL.parse().unwrap();
    (config.tcp, config.udp) = (tcp.into_iter().collect(), udp.into_iter().collect());
    Host::start(config).await.unwrap()
}

async fn raw(host: &Host) -> (AsyncSocket, ConnId) {
    let invite = host.invite().await.unwrap();
    let config = Config::new(Identity::from_private(invite.secret), wire::channels());
    let local = LOCAL.parse().unwrap();
    AsyncSocket::connect(local, host.local_addr(), invite.host, config)
        .await
        .unwrap()
}

/// How the host ended the session, if it did within `wait`.
async fn ended(engine: &mut AsyncSocket, wait: Duration) -> Option<CloseReason> {
    let mut reason = None;
    let _ = timeout(wait, async {
        while reason.is_none() {
            let got = engine.recv(|e| {
                if let Event::Closed { reason: r, .. } = e {
                    reason = Some(r);
                }
            });
            got.await.unwrap();
        }
    })
    .await;
    reason
}

/// Send the messages and expect to be thrown out.
async fn refused(host: &Host, messages: &[(u8, &[u8])]) {
    let (mut engine, conn) = raw(host).await;
    for &(channel, message) in messages {
        engine.send(conn, channel, message).await.unwrap();
    }
    let reason = ended(&mut engine, Duration::from_secs(5)).await;
    let what: Vec<_> = messages.iter().map(|(c, m)| (c, m.len())).collect();
    assert_eq!(reason, Some(CloseReason::Peer(BROKEN)), "{what:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_no_guest_sends_ends_its_session_only() {
    let target = TcpListener::bind(LOCAL).await.unwrap();
    let at = target.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            let (mut stream, _) = target.accept().await.unwrap();
            // The first one echoes. The others are left alone.
            let mut byte = [0];
            if matches!(
                timeout(Duration::from_millis(200), stream.read(&mut byte)).await,
                Ok(Ok(1))
            ) && byte[0] == b'!'
            {
                stream.write_all(&byte).await.unwrap();
            }
            held.push(stream);
        }
    });
    let mut shared = host(Some(at), None).await;

    let lane = wire::lane(0);
    let (open, fin) = (wire::open(0), wire::fin(0));
    let mut data = wire::data(0).to_vec();
    data.resize(data.len() + CHUNK, 7);
    refused(&shared, &[(lane, &open), (lane, &open)]).await;
    refused(&shared, &[(lane, &open), (lane, &fin), (lane, &fin)]).await;
    refused(&shared, &[(lane, &open), (lane, &fin), (lane, &data)]).await;
    let more = wire::credit(0, 1);
    refused(&shared, &[(lane, &open), (CONTROL, &more)]).await;
    // Nothing of TCP names a target, and nothing but TCP is shared.
    refused(&shared, &[(DATAGRAMS, b"\0\0\0\0hello")]).await;
    refused(&shared, &[(DATAGRAMS, b"ab")]).await;
    refused(&shared, &[(lane, b"open 10.0.0.1:22")]).await;
    refused(&shared, &[(CONTROL, &open)]).await;

    let udp_only = host(None, Some(at)).await;
    refused(&udp_only, &[(lane, &open)]).await;

    // Random messages, well formed ones among them.
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..30 {
        let (mut engine, conn) = raw(&shared).await;
        for _ in 0..100 {
            let mut next = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as usize
            };
            let channel = (next() % usize::from(DATAGRAMS + 1)) as u8;
            let flow = (next() % 4) as u32;
            let mut message = match next() % 6 {
                0 => wire::open(flow).to_vec(),
                1 => wire::data(flow).to_vec(),
                2 => wire::fin(flow).to_vec(),
                3 => wire::reset(flow).to_vec(),
                4 => wire::credit(flow, next() as u32).to_vec(),
                _ => Vec::new(),
            };
            let extra = next() % 4 * (next() % 40);
            message.extend((0..extra).map(|_| next() as u8));
            let channel = match next() % 4 {
                0 => channel,
                _ => wire::lane(flow),
            };
            if engine.send(conn, channel, &message).await.is_err() {
                break;
            }
        }
        let _ = ended(&mut engine, Duration::from_millis(20)).await;
        let _ = engine.close(conn, 0).await;
    }

    // And a good guest is served as before.
    let invite = shared.invite().await.unwrap();
    let config = JoinConfig {
        tcp_port: Some(0),
        ..JoinConfig::default()
    };
    let guest = Guest::join(invite, config).await.unwrap();
    let mut stream = TcpStream::connect(guest.tcp_addrs()[0]).await.unwrap();
    stream.write_all(b"!").await.unwrap();
    let mut byte = [0];
    timeout(Duration::from_secs(5), stream.read_exact(&mut byte))
        .await
        .unwrap()
        .unwrap();
    while let Ok(Some(_)) = timeout(Duration::from_millis(10), shared.next_event()).await {}
}

/// A guest that sends more than it was given credit for.
#[tokio::test(flavor = "multi_thread")]
async fn a_guest_cannot_send_beyond_its_credit() {
    // The service takes connections and never reads, so no credit comes back.
    let target = TcpListener::bind(LOCAL).await.unwrap();
    let shared = host(Some(target.local_addr().unwrap()), None).await;
    let (mut engine, conn) = raw(&shared).await;
    let lane = wire::lane(0);
    engine.send(conn, lane, &wire::open(0)).await.unwrap();
    let mut data = wire::data(0).to_vec();
    data.resize(data.len() + CHUNK, 7);
    // Far more than the window and what the kernel takes off the host's hands.
    let mut left = 64 * WINDOW / CHUNK;
    let reason = timeout(Duration::from_secs(20), async {
        loop {
            while left > 0 && engine.queue(conn, lane, &data).is_ok() {
                left -= 1;
            }
            engine.flush().await.unwrap();
            if let Some(reason) = ended(&mut engine, Duration::from_millis(5)).await {
                return reason;
            }
        }
    })
    .await;
    assert_eq!(reason.ok(), Some(CloseReason::Peer(BROKEN)));
}
