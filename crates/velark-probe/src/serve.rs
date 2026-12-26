//! The server. It talks only to the keys it was given, and what each may ask of it is
//! bounded: a few sessions, limited durations, and echoes no larger and no more
//! frequent than a probe needs.
use crate::{
    measure::{Gaps, Transfer, Voice},
    proto::{self, *},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, time::MissedTickBehavior};
use velark_native::{Config, ConnId, Identity, PublicKey, net::AsyncSocket};

const MAX_SESSIONS: usize = 8;
/// A whole run, with room for outages. Longer sessions are closed.
const MAX_SESSION: Duration = Duration::from_secs(900);
/// Plain UDP echoes per second and session. A client sends 10.
const ECHOES: u32 = 50;
/// Bulk messages queued before looking at the network again.
const PER_TURN: usize = 32;
/// Close codes.
const VIOLATION: u16 = 1;
const EXPIRED: u16 = 2;

/// One client.
struct Peer {
    since: Instant,
    token: Option<Token>,
    /// When to stop sending voice.
    voice_until: Option<Instant>,
    sent: u32,
    voice: Voice,
    gaps: Gaps,
    upload: Transfer,
    /// A session gets one download.
    downloaded: bool,
    /// When to stop sending bulk data.
    download_until: Option<Instant>,
    echoes: u32,
    echo_second: Instant,
}
impl Peer {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            token: None,
            voice_until: None,
            sent: 0,
            voice: Voice::default(),
            gaps: Gaps::default(),
            upload: Transfer::default(),
            downloaded: false,
            download_until: None,
            echoes: 0,
            echo_second: now,
        }
    }
    fn report(&self) -> Report {
        Report {
            sent: self.sent,
            received: self.voice.received,
            late: self.voice.late,
            jitter_us: self.voice.jitter().as_micros() as u32,
            longest_gap_ms: self.gaps.longest.as_millis() as u32,
        }
    }
    /// Whether one more plain echo is within the rate.
    fn may_echo(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.echo_second) >= Duration::from_secs(1) {
            (self.echo_second, self.echoes) = (now, 0);
        }
        self.echoes = self.echoes.saturating_add(1);
        self.echoes <= ECHOES
    }
    /// Act on one message and return the answers. `None` ends the session.
    fn handle(
        &mut self,
        channel: u8,
        data: &[u8],
        now: Instant,
        echo_port: u16,
    ) -> Option<Vec<(u8, Vec<u8>)>> {
        let control = |c: Control| vec![(CONTROL, c.encode())];
        Some(match channel {
            PING | EVENTS => vec![(channel, data.to_vec())],
            VOICE => {
                self.voice.arrived(now, Stamp::read(data)?.micros);
                self.gaps.arrived(now);
                vec![]
            }
            BULK => match data.first()? {
                0 => {
                    self.upload.arrived(now, data.len());
                    vec![]
                }
                _ => {
                    let (bytes, micros) = std::mem::take(&mut self.upload).result();
                    control(Control::Uploaded { bytes, micros })
                }
            },
            CONTROL => match Control::decode(data)? {
                // Once per session, so that it cannot be stretched.
                Control::Start { seconds } if self.token.is_none() => {
                    let seconds = u64::from(seconds.min(MAX_SECONDS));
                    // Some slack, since the client says when to finish.
                    self.voice_until = Some(now + Duration::from_secs(seconds + 30));
                    let token = random_token()?;
                    self.token = Some(token);
                    control(Control::Welcome { echo_port, token })
                }
                Control::Download { ms } if !self.downloaded => {
                    self.downloaded = true;
                    let ms = u64::from(ms.min(MAX_BULK_MS));
                    self.download_until = Some(now + Duration::from_millis(ms));
                    vec![]
                }
                Control::Finish => {
                    self.voice_until = None;
                    control(Control::Voice(self.report()))
                }
                _ => return None,
            },
            _ => return None,
        })
    }
}

/// 16 bytes from the system's random source.
fn random_token() -> Option<Token> {
    let identity = Identity::generate().ok()?;
    identity.public()[..TOKEN_LEN].try_into().ok()
}

/// Whether a plain datagram may be sent back to `from`. It must name a session and
/// come from the address that session proved, so that a forged source can only aim
/// it at the client itself.
fn may_reflect(
    peers: &mut HashMap<ConnId, Peer>,
    address: impl Fn(ConnId) -> Option<IpAddr>,
    data: &[u8],
    from: IpAddr,
    now: Instant,
) -> bool {
    if data.len() != PING_LEN {
        return false;
    }
    let token = &data[..TOKEN_LEN];
    let Some((&id, peer)) = peers
        .iter_mut()
        .find(|(_, p)| p.token.is_some_and(|t| t == token))
    else {
        return false;
    };
    address(id).is_some_and(|a| a.to_canonical() == from.to_canonical()) && peer.may_echo(now)
}

/// The plain echo takes the next port, or any free one.
async fn bind_echo(at: SocketAddr) -> io::Result<UdpSocket> {
    let mut next = at;
    next.set_port(at.port().checked_add(1).unwrap_or(0));
    match UdpSocket::bind(next).await {
        Ok(socket) => Ok(socket),
        Err(_) => {
            next.set_port(0);
            UdpSocket::bind(next).await
        }
    }
}

/// A server that is bound and ready.
pub struct Server {
    socket: AsyncSocket,
    echo: UdpSocket,
    echo_port: u16,
    peers: HashMap<ConnId, Peer>,
}
impl Server {
    pub async fn bind(
        at: SocketAddr,
        identity: Identity,
        allowed: HashSet<PublicKey>,
    ) -> io::Result<Self> {
        let mut config = Config::new(identity, channels());
        config.allowed_peers = allowed;
        config.max_sessions = MAX_SESSIONS;
        config.max_sessions_per_peer = 2;
        config.idle_timeout = IDLE;
        let socket = AsyncSocket::listen(at, config).await?;
        let echo = bind_echo(socket.local_addr()?).await?;
        Ok(Self {
            echo_port: echo.local_addr()?.port(),
            socket,
            echo,
            peers: HashMap::new(),
        })
    }
    /// The session's address and the plain echo's port.
    pub fn addresses(&self) -> io::Result<(SocketAddr, u16)> {
        Ok((self.socket.local_addr()?, self.echo_port))
    }

    /// Serve until the socket fails.
    pub async fn run(mut self) -> io::Result<()> {
        let mut tick = tokio::time::interval(FRAME);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let start = Instant::now();
        let mut ticks = 0u32;
        // One byte more than a probe, to notice longer ones.
        let mut plain = [0; PING_LEN + 1];
        loop {
            let mut inbox = vec![];
            tokio::select! {
                r = self.socket.recv(|e| inbox.push(In::from(e))) => r?,
                // An error here is the echo of some earlier send, which a stranger can cause.
                Ok((n, from)) = self.echo.recv_from(&mut plain) => {
                    self.reflect(&plain[..n], from).await;
                }
                _ = tick.tick() => {
                    ticks = ticks.wrapping_add(1);
                    self.tick(start, ticks).await;
                }
            }
            for event in inbox {
                self.event(event).await;
            }
            self.pump().await;
        }
    }
    async fn reflect(&mut self, data: &[u8], from: SocketAddr) {
        let endpoint = self.socket.endpoint();
        let address = |id| endpoint.address(id).map(|a| a.ip());
        if may_reflect(&mut self.peers, address, data, from.ip(), Instant::now()) {
            let _ = self.echo.send_to(data, from).await;
        }
    }
    async fn event(&mut self, event: In) {
        match event {
            In::Connected(id) => {
                eprintln!("a client connected");
                self.peers.insert(id, Peer::new(Instant::now()));
            }
            In::Closed(id, reason) => {
                if self.peers.remove(&id).is_some() {
                    eprintln!("a client left: {reason:?}");
                }
            }
            In::Message(id, channel, data, at) => {
                let Some(peer) = self.peers.get_mut(&id) else {
                    return;
                };
                match peer.handle(channel, &data, at, self.echo_port) {
                    Some(answers) => {
                        for (channel, answer) in answers {
                            // A client that does not read its answers loses them.
                            let _ = self.socket.send(id, channel, &answer).await;
                        }
                    }
                    None => self.drop_peer(id, VIOLATION).await,
                }
            }
        }
    }
    async fn drop_peer(&mut self, id: ConnId, code: u16) {
        self.peers.remove(&id);
        let _ = self.socket.close(id, code).await;
    }
    /// Send voice, and once a second a status.
    async fn tick(&mut self, start: Instant, ticks: u32) {
        let now = Instant::now();
        let ids: Vec<_> = self.peers.keys().copied().collect();
        for id in ids {
            let Some(peer) = self.peers.get_mut(&id) else {
                continue;
            };
            if now.saturating_duration_since(peer.since) > MAX_SESSION {
                self.drop_peer(id, EXPIRED).await;
                continue;
            }
            if peer.voice_until.is_some_and(|end| now < end) {
                let mut frame = [0; VOICE_LEN];
                proto::Stamp {
                    seq: peer.sent,
                    micros: start.elapsed().as_micros() as u64,
                    phase: 0,
                }
                .write(&mut frame);
                if self.socket.send(id, VOICE, &frame).await.is_ok() {
                    peer.sent = peer.sent.saturating_add(1);
                }
            }
            if ticks.is_multiple_of(50)
                && let Some(stats) = self.socket.endpoint().stats(id)
            {
                let status = Control::Status {
                    migrations: stats.migrations.try_into().unwrap_or(u32::MAX),
                    datagram: stats.datagram_size as u16,
                };
                let _ = self.socket.send(id, CONTROL, &status.encode()).await;
            }
        }
    }
    /// Keep the queues of downloading clients filled.
    async fn pump(&mut self) {
        let now = Instant::now();
        let mut chunk = [0; CHUNK];
        for (&id, peer) in &mut self.peers {
            let Some(end) = peer.download_until else {
                continue;
            };
            chunk[0] = u8::from(now >= end);
            let count = if now >= end { 1 } else { PER_TURN };
            for _ in 0..count {
                // The end mark is a lone byte.
                let size = if now >= end { 1 } else { CHUNK };
                if self.socket.send(id, BULK, &chunk[..size]).await.is_err() {
                    break;
                }
                if now >= end {
                    peer.download_until = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started(now: Instant) -> (Peer, Token) {
        let mut peer = Peer::new(now);
        let start = Control::Start { seconds: u16::MAX }.encode();
        peer.handle(CONTROL, &start, now, 1).unwrap();
        let token = peer.token.unwrap();
        (peer, token)
    }
    fn probe(token: Token) -> [u8; PING_LEN] {
        let mut data = [0; PING_LEN];
        data[..TOKEN_LEN].copy_from_slice(&token);
        data
    }

    #[test]
    fn echoes_go_only_to_the_proven_address_and_not_often() {
        let now = Instant::now();
        let (peer, token) = started(now);
        let id = session_id();
        let mut peers = HashMap::from([(id, peer)]);
        let home: IpAddr = [192, 0, 2, 1].into();
        let mapped: IpAddr = "::ffff:192.0.2.1".parse().unwrap();
        let victim: IpAddr = [192, 0, 2, 2].into();
        let address = |_| Some(home);
        let mut ask = |data: &[u8], from, at| may_reflect(&mut peers, address, data, from, at);
        assert!(!ask(&probe([0; TOKEN_LEN]), home, now));
        assert!(!ask(&probe(token), victim, now));
        assert!(!ask(&probe(token)[..PING_LEN - 1], home, now));
        assert!(!ask(&[&probe(token)[..], &[0]].concat(), home, now));
        assert!(ask(&probe(token), mapped, now));
        let more = (1..1000).filter(|_| ask(&probe(token), home, now)).count();
        assert_eq!(more, ECHOES as usize - 1);
        assert!(ask(&probe(token), home, now + Duration::from_secs(1)));
    }

    #[test]
    fn requests_are_bounded() {
        let now = Instant::now();
        let (mut peer, _) = started(now);
        let longest = Duration::from_secs(u64::from(MAX_SECONDS) + 30);
        assert_eq!(peer.voice_until, Some(now + longest));
        let download = Control::Download { ms: u32::MAX }.encode();
        peer.handle(CONTROL, &download, now, 1).unwrap();
        let end = now + Duration::from_millis(MAX_BULK_MS.into());
        assert_eq!(peer.download_until, Some(end));
        // Asking again is refused.
        assert_eq!(peer.handle(CONTROL, &download, now, 1), None);
        let start = Control::Start { seconds: 1 }.encode();
        assert_eq!(peer.handle(CONTROL, &start, now, 1), None);
    }

    #[test]
    fn nonsense_ends_the_session() {
        let now = Instant::now();
        let mut peer = Peer::new(now);
        for (channel, data) in [
            (CONTROL, &[][..]),
            (CONTROL, &[1, 0][..]),
            (VOICE, &[1, 2, 3][..]),
            (BULK, &[][..]),
            (99, &[0][..]),
        ] {
            assert_eq!(peer.handle(channel, data, now, 1), None);
        }
    }

    /// Session ids cannot be made up, so dial nobody for one.
    fn session_id() -> ConnId {
        let identity = Identity::generate().unwrap();
        let key = identity.public();
        let now = Instant::now();
        let config = Config::new(identity, channels());
        let mut endpoint = velark_native::Endpoint::new(now, config).unwrap();
        endpoint
            .connect(now, ([127, 0, 0, 1], 9).into(), key)
            .unwrap()
    }
}
