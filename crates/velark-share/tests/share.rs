//! A host and guests on this computer only, with services that stand in for a game.
use std::{
    collections::HashSet,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc,
    task::JoinSet,
    time::{sleep, timeout},
};
use velark_share::{Event, Guest, Host, HostConfig, Identity, Invite, JoinConfig, MAX_TCP_FLOWS};

const LOCAL: &str = "127.0.0.1:0";

/// What happened to a connection of the service, after its mode was read.
#[derive(Debug, PartialEq, Eq)]
enum End {
    Clean,
    Broken,
}

struct Service {
    addr: SocketAddr,
    accepted: Arc<AtomicUsize>,
    /// Bytes pushed into connections of mode `p`.
    pushed: Arc<AtomicUsize>,
    ends: mpsc::UnboundedReceiver<End>,
}

/// A TCP service whose first byte says what to do: `e` echoes, `c` collects everything and
/// then sends it back, `p` pushes without end, `r` resets at once.
async fn service() -> Service {
    let listener = TcpListener::bind(LOCAL).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    let pushed = Arc::new(AtomicUsize::new(0));
    let (ended, ends) = mpsc::unbounded_channel();
    let (count, total) = (accepted.clone(), pushed.clone());
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            count.fetch_add(1, Ordering::SeqCst);
            let (ended, total) = (ended.clone(), total.clone());
            tokio::spawn(async move {
                let mut mode = [0];
                if stream.read_exact(&mut mode).await.is_err() {
                    return;
                }
                let mut buffer = vec![0; 65536];
                let mut all = Vec::new();
                let end = match mode[0] {
                    b'r' => {
                        stream.set_zero_linger().unwrap();
                        return;
                    }
                    b'p' => {
                        while let Ok(n) = stream.write(&buffer).await {
                            total.fetch_add(n, Ordering::SeqCst);
                        }
                        End::Broken
                    }
                    mode => loop {
                        match stream.read(&mut buffer).await {
                            Ok(0) => {
                                let sent = stream.write_all(&all).await;
                                break sent.map_or(End::Broken, |()| End::Clean);
                            }
                            Ok(n) if mode == b'c' => all.extend_from_slice(&buffer[..n]),
                            Ok(n) => {
                                if stream.write_all(&buffer[..n]).await.is_err() {
                                    break End::Broken;
                                }
                            }
                            Err(_) => break End::Broken,
                        }
                    },
                };
                let _ = ended.send(end);
            });
        }
    });
    Service {
        addr,
        accepted,
        pushed,
        ends,
    }
}

/// Echoes datagrams and counts the addresses they came from.
async fn datagram_service() -> (SocketAddr, Arc<std::sync::Mutex<HashSet<SocketAddr>>>) {
    let socket = UdpSocket::bind(LOCAL).await.unwrap();
    let addr = socket.local_addr().unwrap();
    let seen = Arc::new(std::sync::Mutex::new(HashSet::new()));
    let from_all = seen.clone();
    tokio::spawn(async move {
        let mut buffer = vec![0; 65536];
        loop {
            if let Ok((n, from)) = socket.recv_from(&mut buffer).await {
                from_all.lock().unwrap().insert(from);
                let _ = socket.send_to(&buffer[..n], from).await;
            }
        }
    });
    (addr, seen)
}

fn config(tcp: Option<SocketAddr>, udp: Option<SocketAddr>) -> HostConfig {
    let mut config = HostConfig::new(Identity::generate().unwrap());
    config.listen = LOCAL.parse().unwrap();
    (config.tcp, config.udp) = (tcp.into_iter().collect(), udp.into_iter().collect());
    config
}

fn any_port() -> JoinConfig {
    let mut join = JoinConfig::default();
    (join.tcp_port, join.udp_port) = (Some(0), Some(0));
    join
}

async fn join(host: &Host) -> (Guest, Invite) {
    let invite = host.invite().await.unwrap();
    let text = invite.to_text();
    let guest = Guest::join(Invite::from_text(&text).unwrap(), any_port());
    (guest.await.unwrap(), invite)
}

async fn within<T>(what: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(30), what)
        .await
        .expect("took too long")
}

async fn open(guest: &Guest, mode: u8) -> TcpStream {
    let mut stream = TcpStream::connect(guest.tcp_addrs()[0]).await.unwrap();
    stream.write_all(&[mode]).await.unwrap();
    stream
}

async fn echoes(stream: &mut TcpStream) {
    stream.write_all(b"ping").await.unwrap();
    let mut back = [0; 4];
    within(stream.read_exact(&mut back)).await.unwrap();
    assert_eq!(&back, b"ping");
}

/// The next read ends in an error, not in a clean end.
async fn cut(stream: &mut TcpStream) {
    let mut buffer = [0; 65536];
    loop {
        match within(stream.read(&mut buffer)).await {
            Ok(0) => panic!("a clean end"),
            Ok(_) => {}
            Err(_) => return,
        }
    }
}

fn pattern(seed: usize, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 + i / 253 + seed) as u8).collect()
}

/// Send `data` and close that direction, while reading all that comes back.
async fn there_and_back(mut stream: TcpStream, data: Vec<u8>) {
    let (mut from, mut to) = stream.split();
    let sending = async {
        to.write_all(&data).await.unwrap();
        to.shutdown().await.unwrap();
    };
    let reading = async {
        let mut back = Vec::new();
        from.read_to_end(&mut back).await.unwrap();
        back
    };
    let ((), back) = within(async { tokio::join!(sending, reading) }).await;
    assert_eq!(back.len(), data.len());
    assert!(back == data, "the bytes changed");
}

/// macOS sends no larger datagrams unless told otherwise.
const LARGEST: usize = if cfg!(target_os = "macos") {
    9216
} else {
    65_000
};

const LENGTHS: [usize; 10] = [1, 2, 500, 1200, 1453, 9000, 40_000, 65_000, 0, 7];

#[tokio::test(flavor = "multi_thread")]
async fn datagrams_keep_their_boundaries_and_clients_stay_apart() {
    let (service, seen) = datagram_service().await;
    let host = Host::start(config(None, Some(service))).await.unwrap();
    let (guest, _) = join(&host).await;
    assert_eq!(guest.tcp_addrs(), []);
    let to = guest.udp_addrs()[0];
    assert!(to.ip().is_loopback());

    let mut clients = JoinSet::new();
    for client in 0..3 {
        clients.spawn(async move {
            let socket = UdpSocket::bind(LOCAL).await.unwrap();
            socket.connect(to).await.unwrap();
            let mut buffer = vec![0; 65536];
            let (mut sent, mut before) = (0, vec![]);
            for (n, len) in LENGTHS.into_iter().map(|n| n.min(LARGEST)).enumerate() {
                let data = pattern(client * 16 + n, len);
                // Datagrams may get lost, on a busy Mac even here.
                let answered = async {
                    loop {
                        sent += socket.send(&data).await.unwrap() as u64;
                        let answer = async {
                            loop {
                                let got = socket.recv(&mut buffer).await.unwrap();
                                // The one before may be answered twice.
                                if n == 0 || buffer[..got] != before {
                                    break got;
                                }
                            }
                        };
                        if let Ok(got) = timeout(Duration::from_secs(3), answer).await {
                            break got;
                        }
                    }
                };
                let got = within(answered).await;
                assert!(
                    buffer[..got] == data,
                    "client {client}, {len} bytes, got {got}"
                );
                before = data;
            }
            sent
        });
    }
    let mut most = 0;
    while let Some(done) = clients.join_next().await {
        most += done.unwrap();
    }
    assert_eq!(seen.lock().unwrap().len(), 3);
    let stats = host.stats().await.unwrap();
    assert_eq!(stats.flows.len(), 3);
    assert_eq!(stats.dropped, 0);
    let least = LENGTHS.map(|n| 3 * n.min(LARGEST) as u64);
    let counted = least.iter().sum::<u64>()..=most;
    assert!(
        counted.contains(&stats.sent) && counted.contains(&stats.received),
        "{counted:?} {stats:?}"
    );
    assert!(stats.paths[0].rtt.is_some());
}

/// Each port of the guest leads to its own service of the host.
#[tokio::test(flavor = "multi_thread")]
async fn several_ports_stay_apart() {
    let (mut tcp, mut udp) = (Vec::new(), Vec::new());
    for name in 0..4u8 {
        let listener = TcpListener::bind(LOCAL).await.unwrap();
        tcp.push(listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = stream.write_all(&[name]).await;
            }
        });
        let socket = UdpSocket::bind(LOCAL).await.unwrap();
        udp.push(socket.local_addr().unwrap());
        tokio::spawn(async move {
            let mut buffer = [0; 64];
            loop {
                let (_, from) = socket.recv_from(&mut buffer).await.unwrap();
                socket.send_to(&[name], from).await.unwrap();
            }
        });
    }
    let mut shared = config(None, None);
    (shared.tcp, shared.udp) = (tcp, udp);
    let host = Host::start(shared.clone()).await.unwrap();
    let (guest, _) = join(&host).await;
    // One socket for all, so that only the port tells the flows apart.
    let socket = UdpSocket::bind(LOCAL).await.unwrap();
    for port in [3, 0, 2, 1, 3] {
        let mut stream = TcpStream::connect(guest.tcp_addrs()[port]).await.unwrap();
        assert_eq!(within(stream.read_u8()).await.unwrap(), port as u8);
        let to = guest.udp_addrs()[port];
        socket.send_to(b"who", to).await.unwrap();
        let mut answer = [0; 8];
        let (_, from) = within(socket.recv_from(&mut answer)).await.unwrap();
        assert_eq!((answer[0], from), (port as u8, to));
    }
    shared.tcp.push(shared.tcp[0]);
    assert!(Host::start(shared).await.is_err(), "five ports");
}

#[tokio::test(flavor = "multi_thread")]
async fn silent_sources_are_forgotten() {
    let (service, seen) = datagram_service().await;
    let mut shared = config(None, Some(service));
    shared.udp_idle = Duration::from_millis(200);
    let host = Host::start(shared).await.unwrap();
    let invite = host.invite().await.unwrap();
    let mut joined = any_port();
    joined.udp_idle = Duration::from_millis(200);
    let guest = Guest::join(invite, joined).await.unwrap();
    let socket = UdpSocket::bind(LOCAL).await.unwrap();
    socket.connect(guest.udp_addrs()[0]).await.unwrap();
    let mut buffer = [0; 16];
    for round in 1..=2 {
        socket.send(b"hello").await.unwrap();
        assert_eq!(within(socket.recv(&mut buffer)).await.unwrap(), 5);
        assert_eq!(host.stats().await.unwrap().flows.len(), 1);
        sleep(Duration::from_millis(600)).await;
        for stats in [host.stats().await.unwrap(), guest.stats().await.unwrap()] {
            assert_eq!(stats.flows, []);
            assert_eq!(stats.sent, 5 * round);
        }
    }
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn many_streams_at_once_keep_their_bytes_and_close_by_halves() {
    let mut service = service().await;
    let host = Host::start(config(Some(service.addr), None)).await.unwrap();
    let (guest, _) = join(&host).await;
    let mut flows = JoinSet::new();
    for n in 0..40 {
        // Half of them get an answer only once the service has seen the end.
        let mode = if n % 2 == 0 { b'e' } else { b'c' };
        let stream = open(&guest, mode).await;
        let len = if n == 0 { 30 << 20 } else { 1 + n * 9973 };
        flows.spawn(there_and_back(stream, pattern(n, len)));
    }
    while let Some(done) = flows.join_next().await {
        done.unwrap();
    }
    for _ in 0..40 {
        assert_eq!(within(service.ends.recv()).await, Some(End::Clean));
    }
    sleep(Duration::from_millis(100)).await;
    let stats = host.stats().await.unwrap();
    assert_eq!(stats.flows, [], "they are all over");
    assert!(stats.received > 30 << 20);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_more_streams_than_the_limit() {
    let service = service().await;
    let host = Host::start(config(Some(service.addr), None)).await.unwrap();
    let (guest, _) = join(&host).await;
    let mut open_ones = Vec::new();
    for _ in 0..MAX_TCP_FLOWS {
        let mut stream = open(&guest, b'e').await;
        echoes(&mut stream).await;
        open_ones.push(stream);
    }
    let mut last = open(&guest, b'e').await;
    let early = timeout(Duration::from_millis(300), last.read_u8()).await;
    assert!(early.is_err());
    assert_eq!(service.accepted.load(Ordering::SeqCst), MAX_TCP_FLOWS);
    open_ones.pop();
    echoes(&mut last).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resets_reach_the_other_end() {
    let mut service = service().await;
    let host = Host::start(config(Some(service.addr), None)).await.unwrap();
    let (guest, _) = join(&host).await;
    let mut stream = open(&guest, b'r').await;
    cut(&mut stream).await;

    let mut stream = open(&guest, b'e').await;
    echoes(&mut stream).await;
    stream.set_zero_linger().unwrap();
    drop(stream);
    assert_eq!(within(service.ends.recv()).await, Some(End::Broken));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_that_stands_still_holds_up_nobody() {
    let service = service().await;
    let host = Host::start(config(Some(service.addr), None)).await.unwrap();
    let (guest, _) = join(&host).await;
    // Several, so that some share a channel with the fast one.
    let mut stalled = Vec::new();
    for _ in 0..9 {
        stalled.push(open(&guest, b'p').await);
    }
    sleep(Duration::from_millis(500)).await;
    there_and_back(open(&guest, b'e').await, pattern(1, 20 << 20)).await;
    // What was pushed waits in bounded buffers, and the service is held back.
    // A busy computer takes a while to fill them.
    let mut before = service.pushed.load(Ordering::SeqCst);
    loop {
        sleep(Duration::from_millis(500)).await;
        let after = service.pushed.load(Ordering::SeqCst);
        assert!(after < 9 * (8 << 20), "{after} into stalled readers");
        if after == before {
            break;
        }
        before = after;
    }
    // Once read, it goes on.
    let mut buffer = vec![0; 1 << 20];
    for _ in 0..8 {
        within(stalled[0].read_exact(&mut buffer)).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_secret_reaches_nothing() {
    let service = service().await;
    let game = std::net::UdpSocket::bind(LOCAL).unwrap();
    game.set_nonblocking(true).unwrap();
    let udp = game.local_addr().unwrap();
    let mut host = Host::start(config(Some(service.addr), Some(udp)))
        .await
        .unwrap();
    let mut invite = host.invite().await.unwrap();
    invite.secret[5] ^= 1;
    assert!(Guest::join(invite, any_port()).await.is_err());
    assert_eq!(service.accepted.load(Ordering::SeqCst), 0);
    assert!(game.recv(&mut [0; 16]).is_err());
    let event = timeout(Duration::from_millis(100), host.next_event()).await;
    assert!(event.is_err(), "{event:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_guest_is_cut_off_and_stays_out() {
    let service = service().await;
    let mut host = Host::start(config(Some(service.addr), None)).await.unwrap();
    let (mut first, invite) = join(&host).await;
    let Some(Event::Joined { guest, .. }) = within(host.next_event()).await else {
        panic!("nobody joined");
    };
    let (second, _) = join(&host).await;
    let mut theirs = open(&first, b'e').await;
    let mut others = open(&second, b'e').await;
    echoes(&mut theirs).await;
    echoes(&mut others).await;

    assert!(host.remove(guest).await.unwrap());
    assert!(!host.remove(guest).await.unwrap());
    cut(&mut theirs).await;
    assert_eq!(within(first.next_event()).await, Some(Event::Removed));
    assert_eq!(within(first.next_event()).await, None);
    assert!(Guest::join(invite, any_port()).await.is_err());
    echoes(&mut others).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_host_is_found_again() {
    let service = service().await;
    let mut shared = config(Some(service.addr), None);
    let host = Host::start(shared.clone()).await.unwrap();
    let (mut guest, invite) = join(&host).await;
    let mut stream = open(&guest, b'e').await;
    echoes(&mut stream).await;

    shared.listen = host.local_addr();
    shared.invites = vec![invite.secret];
    within(host.stop()).await;
    cut(&mut stream).await;
    assert_eq!(within(guest.next_event()).await, Some(Event::Disconnected));
    // Nobody is there: a program is turned away and not left to wait.
    // That can be as early as while it connects.
    if let Ok(mut early) = within(TcpStream::connect(guest.tcp_addrs()[0])).await {
        let _ = within(early.read_u8()).await.unwrap_err();
    }

    let host = Host::start(shared).await.unwrap();
    assert_eq!(host.invite_for(invite.secret), invite);
    let back = within(guest.next_event()).await;
    assert!(matches!(back, Some(Event::Connected { .. })), "{back:?}");
    echoes(&mut open(&guest, b'e').await).await;
    within(guest.leave()).await;
}
