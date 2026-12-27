//! The transports with a UDP socket of their own: velark-native, ENet, KCP and bare UDP.
use crate::{
    ANY, Error, Task,
    load::{CHUNK, Kind, Log, SETUP_EVERY, Schedule, Sender, Start, file_part},
    quic::RECEIVE_BUFFER,
};
use kcp::Kcp;
use rusty_enet as enet;
use std::{
    io::{self, Write},
    net::SocketAddr,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    time::{MissedTickBehavior, interval, sleep_until, timeout, timeout_at},
};
use velark_native::{ChannelConfig, Config, Event, Identity, net::AsyncSocket};

fn socket(at: SocketAddr) -> io::Result<UdpSocket> {
    let socket = std::net::UdpSocket::bind(at)?;
    velark_sys::udp::set_receive_buffer(&socket, RECEIVE_BUFFER)?;
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket)
}

/// Each message in a datagram: what the line itself does.
pub async fn udp_server(task: &Task, log: Arc<Mutex<Log>>) -> Result<(), Error> {
    let socket = socket(task.address)?;
    task.ready(&[])?;
    let mut buf = [0; 2048];
    loop {
        let n = socket.recv(&mut buf).await?;
        log.lock().unwrap().arrived(&buf[..n]);
    }
}
pub async fn udp_client(task: &Task) -> Result<(), Error> {
    if task.program != crate::load::Program::Game {
        return Err("bare UDP only carries the game".into());
    }
    task.wait_ready().await?;
    let socket = socket(ANY)?;
    socket.connect(task.address).await?;
    let start = Start::now(task.length);
    let mut sender = Sender::new(&task.dir, start)?;
    let mut plan = Schedule::new(start, task.program.timed());
    while let Some(next) = plan.next() {
        sleep_until(next.into()).await;
        while let Some((_, m)) = plan.take() {
            socket.send(&m).await?;
        }
    }
    sleep_until((start.end + task.drain).into()).await;
    sender.add(plan);
    Ok(sender.finish()?)
}

/// Positions replace each other and leave first. Voice is dropped when old. The file gets what
/// is left, with the largest window there is.
fn channels() -> Vec<ChannelConfig> {
    vec![
        ChannelConfig::latest(Kind::Position as u8)
            .priority(0)
            .max_age(Kind::Position.deadline()),
        ChannelConfig::unordered(Kind::Voice as u8)
            .priority(1)
            .max_age(Kind::Voice.deadline()),
        ChannelConfig::reliable(Kind::Event as u8)
            .priority(1)
            .early(true),
        ChannelConfig::reliable(Kind::File as u8)
            .priority(3)
            .window(2048)
            .queue_bytes(4 << 20),
    ]
}
/// Fixed keys, so that neither end has to tell the other.
fn server_identity() -> Identity {
    Identity::from_private([0x77; 32])
}
fn client_identity(number: u32) -> Identity {
    let mut key = [0x55; 32];
    key[..4].copy_from_slice(&number.to_be_bytes());
    Identity::from_private(key)
}

pub async fn native_server(task: &Task, log: Arc<Mutex<Log>>) -> Result<(), Error> {
    let mut config = Config::new(server_identity(), channels());
    for n in 0..=task.length.div_duration_f64(SETUP_EVERY) as u32 {
        config = config.allow(client_identity(n).public());
    }
    let mut socket = AsyncSocket::listen(task.address, config).await?;
    task.ready(&[])?;
    loop {
        let on_event = |e: Event<'_>| {
            if let Event::Message { payload, .. } = e {
                log.lock().unwrap().arrived(payload);
            }
        };
        socket.recv(on_event).await?;
    }
}
pub async fn native_client(task: &Task) -> Result<(), Error> {
    task.wait_ready().await?;
    let config = Config::new(client_identity(0), channels());
    let server = server_identity().public();
    let (mut socket, id) = AsyncSocket::connect(ANY, task.address, server, config).await?;
    let start = Start::now(task.length);
    let mut sender = Sender::new(&task.dir, start)?;
    let mut plan = Schedule::new(start, task.program.timed());
    let part = file_part(CHUNK);
    let mut closed = None;
    loop {
        while let Some((kind, m)) = plan.take() {
            socket.send(id, kind as u8, &m).await?;
        }
        let now = Instant::now();
        if task.program.file() && now < start.end {
            // Keep the file's queue full.
            loop {
                match socket.send(id, Kind::File as u8, &part).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        let next = plan.next().unwrap_or(start.end + task.drain);
        if now >= start.end + task.drain {
            break;
        }
        tokio::select! {
            () = sleep_until(next.into()) => {}
            r = socket.recv(|e| if let Event::Closed { reason, .. } = e { closed = Some(reason) }) => r?,
        }
        if let Some(reason) = closed {
            return Err(format!("closed: {reason:?}").into());
        }
    }
    sender.add(plan);
    Ok(sender.finish()?)
}
/// Connections one after the other, each with one message. The early ones come back with a token.
pub async fn native_setup(task: &Task, early: bool) -> Result<(), Error> {
    task.wait_ready().await?;
    let server = server_identity().public();
    let tokens = Arc::new(Mutex::new(Vec::new()));
    let count = task.length.div_duration_f64(SETUP_EVERY) as u32;
    if early {
        // Each token works once. A client would have one from its last visit.
        for n in 0..count {
            let config = Config::new(client_identity(n), channels());
            let (mut socket, id) =
                AsyncSocket::connect_early(ANY, task.address, server, config, None, None).await?;
            let token = socket.endpoint().resume_token(id);
            tokens.lock().unwrap().push(token);
            socket.close(id, 0).await?;
        }
    }
    crate::connect_often(task, |task, n, m| {
        let tokens = tokens.clone();
        async move {
            let config = Config::new(client_identity(n), channels());
            let channel = Kind::Event as u8;
            let (mut socket, _) = if early {
                let token = tokens.lock().unwrap().get(n as usize).copied().flatten();
                let first = Some((channel, &m[..]));
                AsyncSocket::connect_early(ANY, task.address, server, config, token, first).await?
            } else {
                let (mut socket, id) =
                    AsyncSocket::connect(ANY, task.address, server, config).await?;
                socket.send(id, channel, &m).await?;
                (socket, id)
            };
            loop {
                socket.recv(|_| {}).await?;
            }
        }
    })
    .await
}

/// Lets ENet use a socket that Tokio can wait for.
struct EnetSocket(Arc<UdpSocket>);
impl enet::Socket for EnetSocket {
    type Address = SocketAddr;
    type Error = io::Error;
    fn send(&mut self, to: SocketAddr, data: &[u8]) -> io::Result<usize> {
        match self.0.try_send_to(data, to) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
            r => r,
        }
    }
    fn receive(
        &mut self,
        buf: &mut [u8; enet::MTU_MAX],
    ) -> io::Result<Option<(SocketAddr, enet::PacketReceived)>> {
        match self.0.try_recv_from(buf) {
            Ok((n, from)) => Ok(Some((from, enet::PacketReceived::Complete(n)))),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
}
type EnetHost = enet::Host<EnetSocket>;
fn enet_host(at: SocketAddr, peers: usize) -> Result<(EnetHost, Arc<UdpSocket>), Error> {
    let socket = Arc::new(socket(at)?);
    let settings = enet::HostSettings {
        peer_limit: peers,
        channel_limit: 5,
        ..Default::default()
    };
    let host = enet::Host::new(EnetSocket(socket.clone()), settings)
        .map_err(|e| format!("ENet host: {e:?}"))?;
    Ok((host, socket))
}
/// ENet does not say when its next timer is due, so look every millisecond.
async fn enet_wait(socket: &UdpSocket) -> io::Result<()> {
    timeout(Duration::from_millis(1), socket.readable())
        .await
        .unwrap_or(Ok(()))
}
/// The server tells how much of the file it has, since ENet does not say what has arrived.
/// ENet lets no more than this be under way.
const ENET_WINDOW: u64 = 64 * 1024;

pub async fn enet_server(task: &Task, log: Arc<Mutex<Log>>) -> Result<(), Error> {
    let (mut host, socket) = enet_host(task.address, 1024)?;
    task.ready(&[])?;
    let (mut file, mut told) = (0u64, 0);
    loop {
        let mut from = None;
        while let Some(event) = host.service()? {
            if let enet::Event::Receive { packet, peer, .. } = event {
                log.lock().unwrap().arrived(packet.data());
                if packet.data().first() == Some(&(Kind::File as u8)) {
                    file += packet.data().len() as u64;
                }
                from = Some(peer.id());
            }
        }
        if let Some(peer) = from
            && file != told
        {
            told = file;
            let news = enet::Packet::unreliable(&file.to_be_bytes()[..]);
            let _ = host.peer_mut(peer).send(0, &news);
            host.flush();
        }
        enet_wait(&socket).await?;
    }
}
async fn enet_connect(task: &Task) -> Result<(EnetHost, Arc<UdpSocket>, enet::PeerID), Error> {
    let (mut host, socket) = enet_host(ANY, 1)?;
    // Tokio calls a new socket full until it has looked, and ENet would wait 500 ms to try again.
    socket.writable().await?;
    let peer = host
        .connect(task.address, 5, 0)
        .map_err(|e| format!("ENet connect: {e:?}"))?
        .id();
    while !matches!(host.service()?, Some(enet::Event::Connect { .. })) {
        enet_wait(&socket).await?;
    }
    // By default ENet drops unreliable packets when the round trip varies, and gives up after a
    // few losses in a row. Interactive applications turn both off.
    host.peer_mut(peer).set_throttle(5000, 32, 0);
    host.peer_mut(peer).set_timeout(1 << 30, 60_000, 60_000);
    Ok((host, socket, peer))
}
pub async fn enet_client(task: &Task, reliable: bool) -> Result<(), Error> {
    task.wait_ready().await?;
    let (mut host, socket, peer) = enet_connect(task).await?;
    let start = Start::now(task.length);
    let mut sender = Sender::new(&task.dir, start)?;
    let mut plan = Schedule::new(start, task.program.timed());
    let part = file_part(CHUNK);
    let (mut sent, mut arrived) = (0, 0);
    let end = start.end + task.drain;
    while Instant::now() < end {
        while let Some(event) = host.service()? {
            match event {
                enet::Event::Receive { packet, .. } => {
                    if let Ok(news) = packet.data().try_into() {
                        arrived = u64::from_be_bytes(news).max(arrived);
                    }
                }
                enet::Event::Disconnect { .. } => return Err("ENet disconnected".into()),
                enet::Event::Connect { .. } => {}
            }
        }
        while let Some((kind, m)) = plan.take() {
            let packet = match kind {
                Kind::Event => enet::Packet::reliable(&m[..]),
                _ if reliable => enet::Packet::reliable(&m[..]),
                // In order, the old ones dropped, as suits a position. Voice in any order.
                Kind::Position => enet::Packet::unreliable(&m[..]),
                _ => enet::Packet::unreliable_unsequenced(&m[..]),
            };
            let r = host.peer_mut(peer).send(kind as u8, &packet);
            r.map_err(|e| format!("ENet send: {e:?}"))?;
        }
        while task.program.file() && Instant::now() < start.end && sent < arrived + ENET_WINDOW {
            let r = host
                .peer_mut(peer)
                .send(Kind::File as u8, &enet::Packet::reliable(&part[..]));
            r.map_err(|e| format!("ENet send: {e:?}"))?;
            sent += CHUNK as u64;
        }
        host.flush();
        let next = plan.next().unwrap_or(end);
        let _ = timeout_at(next.into(), enet_wait(&socket)).await;
    }
    sender.add(plan);
    Ok(sender.finish()?)
}
/// Connections one after the other, each with one message. Its hosts cannot change threads, so
/// all of them run here.
pub async fn enet_setup(task: &Task) -> Result<(), Error> {
    task.wait_ready().await?;
    let start = Start::now(task.length);
    let mut sender = Sender::new(&task.dir, start)?;
    let local = tokio::task::LocalSet::new();
    let work = async {
        let mut n = 0;
        while SETUP_EVERY * n < task.length {
            sleep_until((start.at + SETUP_EVERY * n).into()).await;
            let (task, m) = (task.clone(), crate::first_message(n));
            tokio::task::spawn_local(async move {
                let run = async {
                    let (mut host, socket, peer) = enet_connect(&task).await?;
                    let packet = enet::Packet::reliable(&m[..]);
                    let r = host.peer_mut(peer).send(Kind::Event as u8, &packet);
                    r.map_err(|e| format!("ENet send: {e:?}"))?;
                    loop {
                        host.service()?;
                        enet_wait(&socket).await?;
                    }
                    #[expect(unreachable_code)]
                    Ok::<_, Error>(())
                };
                if let Err(e) = run.await {
                    eprintln!("a connection failed: {e}");
                }
            });
            n += 1;
        }
        sleep_until((start.end + task.drain).into()).await;
    };
    local.run_until(work).await;
    sender.add(Schedule::new(start, &[]));
    Ok(sender.finish()?)
}

/// Whole datagrams from KCP, kept until Tokio can send them.
struct Output(mpsc::Sender<Vec<u8>>);
impl Write for Output {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.send(data.to_vec()).map_err(io::Error::other)?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// Segments of 1376 bytes. As many as velark-native has at most.
const KCP_WINDOW: u16 = 2048;
const KCP_INTERVAL: i32 = 10;

/// The client leaves without a word, and the kernel tells the server so.
fn unless_gone<T>(r: io::Result<T>) -> io::Result<Option<T>> {
    match r {
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => Ok(None),
        r => r.map(Some),
    }
}

/// One KCP conversation per kind on one socket. KCP has no handshake and no encryption.
struct Talks {
    talks: [Kcp<Output>; 4],
    packets: mpsc::Receiver<Vec<u8>>,
    start: Instant,
}
impl Talks {
    /// `told` is a window for the file, which then has no congestion control. Without it KCP's own
    /// congestion window decides.
    fn new(told: Option<u16>) -> Self {
        let (out, packets) = mpsc::channel();
        let talks = [Kind::Position, Kind::Voice, Kind::Event, Kind::File].map(|kind| {
            let mut kcp = Kcp::new(kind as u32, Output(out.clone()));
            // Its fast settings.
            let free = kind != Kind::File || told.is_some();
            kcp.set_nodelay(true, KCP_INTERVAL, 2, free);
            if kind == Kind::File {
                kcp.set_wndsize(told.unwrap_or(KCP_WINDOW), KCP_WINDOW);
            }
            kcp
        });
        Self {
            talks,
            packets,
            start: Instant::now(),
        }
    }
    fn of(&mut self, kind: Kind) -> &mut Kcp<Output> {
        &mut self.talks[kind as usize - 1]
    }
    /// Timers, and whatever the windows let through.
    fn tick(&mut self) -> Result<(), Error> {
        let now = self.start.elapsed().as_millis() as u32;
        for kcp in &mut self.talks {
            kcp.update(now)?;
        }
        Ok(())
    }
    fn input(&mut self, packet: &[u8]) -> Result<Option<Kind>, Error> {
        if packet.len() < kcp::KCP_OVERHEAD {
            return Ok(None);
        }
        let Some(kind) = Kind::of(kcp::get_conv(packet) as u8) else {
            return Ok(None);
        };
        let now = self.start.elapsed().as_millis() as u32;
        let kcp = self.of(kind);
        kcp.update(now)?;
        kcp.input(packet)?;
        Ok(Some(kind))
    }
    async fn transmit(&mut self, socket: &UdpSocket) -> io::Result<()> {
        while let Ok(packet) = self.packets.try_recv() {
            unless_gone(socket.send(&packet).await)?;
        }
        Ok(())
    }
}
pub async fn kcp_server(task: &Task, log: Arc<Mutex<Log>>) -> Result<(), Error> {
    let socket = socket(task.address)?;
    task.ready(&[])?;
    let mut talks = Talks::new(None);
    let mut packet = [0; 2048];
    let mut message = vec![0; CHUNK];
    let mut connected = false;
    let mut timer = interval(Duration::from_millis(KCP_INTERVAL as u64));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            r = socket.recv_from(&mut packet) => {
                let Some((n, from)) = unless_gone(r)? else {
                    continue;
                };
                if !connected {
                    socket.connect(from).await?;
                    connected = true;
                }
                if let Some(kind) = talks.input(&packet[..n])? {
                    let kcp = talks.of(kind);
                    // Acknowledge small messages at once, the file with the timer.
                    if kind != Kind::File {
                        kcp.flush()?;
                    }
                    loop {
                        match kcp.recv(&mut message) {
                            Ok(n) => log.lock().unwrap().arrived(&message[..n]),
                            Err(kcp::Error::RecvQueueEmpty | kcp::Error::ExpectingFragment) => break,
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
            }
            _ = timer.tick() => talks.tick()?,
        }
        if connected {
            talks.transmit(&socket).await?;
        }
    }
}
pub async fn kcp_client(task: &Task, told: bool) -> Result<(), Error> {
    let told = match told {
        true => Some(std::env::var("LINES_WINDOW")?.parse()?),
        false => None,
    };
    task.wait_ready().await?;
    let socket = socket(ANY)?;
    socket.connect(task.address).await?;
    let mut talks = Talks::new(told);
    talks.tick()?;
    let start = Start::now(task.length);
    let mut sender = Sender::new(&task.dir, start)?;
    let mut plan = Schedule::new(start, task.program.timed());
    let part = file_part(CHUNK);
    let mut packet = [0; 2048];
    let mut timer = interval(Duration::from_millis(KCP_INTERVAL as u64));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let end = start.end + task.drain;
    while Instant::now() < end {
        while let Some((kind, m)) = plan.take() {
            let kcp = talks.of(kind);
            kcp.send(&m)?;
            kcp.flush()?;
        }
        let file = talks.of(Kind::File);
        while task.program.file()
            && Instant::now() < start.end
            && file.wait_snd() < 2 * KCP_WINDOW as usize
        {
            file.send(&part)?;
        }
        talks.transmit(&socket).await?;
        tokio::select! {
            () = sleep_until(plan.next().unwrap_or(end).into()) => {}
            r = socket.recv(&mut packet) => {
                talks.input(&packet[..r?])?;
                // Take the other acknowledgements that are here already.
                while let Ok(n) = socket.try_recv(&mut packet) {
                    talks.input(&packet[..n])?;
                }
            }
            _ = timer.tick() => talks.tick()?,
        }
    }
    sender.add(plan);
    Ok(sender.finish()?)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::TIMED;

    #[test]
    fn every_kind_has_its_own_channel_and_conversation() {
        let mut talks = Talks::new(None);
        for kind in TIMED.into_iter().chain([Kind::File]) {
            assert_eq!(talks.of(kind).conv(), kind as u32);
            assert!(channels().iter().any(|c| c.id == kind as u8));
        }
    }
}
