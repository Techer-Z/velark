//! The side that has the service.
use crate::{
    BROKEN, EVENTS, Event, Invite, MAX_GUESTS, MAX_PORTS, PathStats, REMOVED, STOPPED, Stats,
    closed,
    invite::MOST,
    mux::{Mux, Scratch, Side, Totals},
    wire,
};
use std::{
    future::poll_fn,
    io::{self, ErrorKind},
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::{Mutex, MutexGuard, PoisonError},
    task::Poll,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use velark_native::{Config, ConnId, Identity, PublicKey, net::AsyncSocket};

#[derive(Clone)]
pub struct HostConfig {
    /// The TCP services that guests reach, at most `MAX_PORTS`. They cannot name another.
    pub tcp: Vec<SocketAddr>,
    pub udp: Vec<SocketAddr>,
    /// Where friends reach this program. Port 0 takes any, a fixed one can be forwarded.
    pub listen: SocketAddr,
    /// Further addresses for invites, such as the one of the router.
    pub advertise: Vec<SocketAddr>,
    /// Kept, it lets the invites of an earlier run work again.
    pub identity: Identity,
    /// Secrets of invites that were given out before.
    pub invites: Vec<[u8; 32]>,
    /// A UDP source address that is silent for this long is forgotten.
    pub udp_idle: Duration,
}
impl HostConfig {
    pub fn new(identity: Identity) -> Self {
        Self {
            tcp: Vec::new(),
            udp: Vec::new(),
            listen: ([0; 4], 0).into(),
            advertise: Vec::new(),
            identity,
            invites: Vec::new(),
            udp_idle: Duration::from_secs(60),
        }
    }
}

enum Command {
    Allow(PublicKey, oneshot::Sender<()>),
    Remove(u32, oneshot::Sender<bool>),
    Revoke(PublicKey, oneshot::Sender<()>),
    Stats(oneshot::Sender<Stats>),
    Stop(oneshot::Sender<()>),
}

/// A running share. Dropping it stops it.
pub struct Host {
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    local: SocketAddr,
    template: Invite,
    /// The addresses of the invites without the one of the router.
    own: Vec<SocketAddr>,
}
impl Host {
    /// Start to share. It runs as a task of the current Tokio runtime.
    pub async fn start(config: HostConfig) -> io::Result<Self> {
        let tcp = config.tcp;
        let udp = config.udp;
        let invalid = |what| Err(io::Error::new(ErrorKind::InvalidInput, what));
        if tcp.is_empty() && udp.is_empty() {
            return invalid("there is no port to share");
        }
        if tcp.len().max(udp.len()) > MAX_PORTS {
            return invalid("a share holds at most 4 ports of each kind");
        }
        let mut engine_config = Config::new(config.identity.clone(), wire::channels());
        engine_config.max_sessions = 4 * MAX_GUESTS;
        for secret in &config.invites {
            engine_config = engine_config.allow(Identity::from_private(*secret).public());
        }
        let engine = AsyncSocket::listen(config.listen, engine_config).await?;
        let local = engine.local_addr()?;
        let mut addrs = own_address(local).into_iter().collect::<Vec<_>>();
        addrs.extend(config.advertise.iter().copied());
        addrs.truncate(MOST);
        if addrs.is_empty() {
            addrs.push((IpAddr::from([127, 0, 0, 1]), local.port()).into());
        }
        let own = addrs.clone();
        let template = Invite {
            addrs,
            host: config.identity.public(),
            secret: [0; 32],
            tcp: tcp.iter().map(|a| a.port()).collect(),
            udp: udp.iter().map(|a| a.port()).collect(),
        };
        let (commands, inbox) = mpsc::channel(16);
        let (events, outbox) = mpsc::channel(EVENTS);
        let hub = Hub {
            tcp,
            udp,
            muxes: Vec::new(),
            events,
            joined: Vec::new(),
            broken: Vec::new(),
            next: 0,
            gone: Totals::default(),
        };
        tokio::spawn(run(engine, hub, inbox, config.udp_idle));
        Ok(Self {
            commands,
            events: outbox,
            local,
            template,
            own,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }
    async fn ask<T>(&self, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> io::Result<T> {
        let (answer, answered) = oneshot::channel();
        let sent = self.commands.send(command(answer)).await;
        sent.map_err(|_| closed())?;
        answered.await.map_err(|_| closed())
    }
    /// A new invite, for one friend. Removing that friend ends it.
    pub async fn invite(&self) -> io::Result<Invite> {
        let secret = Identity::generate().map_err(|e| io::Error::other(e.to_string()))?;
        self.allow(*secret.private()).await?;
        Ok(self.invite_for(*secret.private()))
    }
    /// Let in who has this secret, such as a friend added after the start.
    pub async fn allow(&self, secret: [u8; 32]) -> io::Result<()> {
        let key = Identity::from_private(secret).public();
        self.ask(|a| Command::Allow(key, a)).await
    }
    /// The text for a secret that `HostConfig::invites` let in.
    pub fn invite_for(&self, secret: [u8; 32]) -> Invite {
        Invite {
            secret,
            ..self.template.clone()
        }
    }
    /// Invites made from now on also name this address, such as the one of the router.
    pub fn set_public(&mut self, addr: SocketAddr) {
        let mut addrs = self.own.clone();
        addrs.truncate(MOST - 1);
        addrs.push(addr);
        self.template.addrs = addrs;
    }
    /// No longer let this invite in, and close what came in with it.
    pub async fn revoke(&self, secret: [u8; 32]) -> io::Result<()> {
        let key = Identity::from_private(secret).public();
        self.ask(|a| Command::Revoke(key, a)).await
    }
    /// Close a guest's flows and no longer let their invite in. False if there is none.
    pub async fn remove(&self, guest: u32) -> io::Result<bool> {
        self.ask(|a| Command::Remove(guest, a)).await
    }
    pub async fn stats(&self) -> io::Result<Stats> {
        self.ask(Command::Stats).await
    }
    /// Close all flows, tell the guests and free the port.
    pub async fn stop(self) {
        let _ = self.ask(Command::Stop).await;
    }
    pub async fn next_event(&mut self) -> Option<Event> {
        self.events.recv().await
    }
}

/// The address under which others on this network reach us. Sends nothing: it only asks the
/// system which way a packet to the documentation network would leave.
fn own_address(local: SocketAddr) -> Option<SocketAddr> {
    if !local.ip().is_unspecified() {
        return Some(local);
    }
    let to = if local.is_ipv4() {
        "192.0.2.1:9"
    } else {
        "[2001:db8::1]:9"
    };
    let socket = UdpSocket::bind((local.ip(), 0)).ok()?;
    socket.connect(to).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    Some((ip, local.port()).into())
}

struct Hub {
    tcp: Vec<SocketAddr>,
    udp: Vec<SocketAddr>,
    muxes: Vec<Mux>,
    events: mpsc::Sender<Event>,
    /// Sessions to announce, and to close, once the engine is free again.
    joined: Vec<(ConnId, u32)>,
    broken: Vec<(ConnId, u16)>,
    next: u32,
    gone: Totals,
}
impl Hub {
    fn tell(&self, event: Event) {
        // An application that does not listen misses events, and nothing else.
        let _ = self.events.try_send(event);
    }
    fn drop_session(&mut self, conn: ConnId) {
        let Some(at) = self.muxes.iter().position(|m| m.conn == conn) else {
            return;
        };
        let mux = self.muxes.swap_remove(at);
        let all = mux.count();
        self.gone.sent += all.sent;
        self.gone.received += all.received;
        self.gone.dropped += all.dropped;
        self.tell(Event::Left { guest: mux.guest });
    }
    fn fail(&mut self, conn: ConnId) {
        self.drop_session(conn);
        self.broken.push((conn, BROKEN));
    }
    fn engine_event(&mut self, event: velark_native::Event<'_>) {
        use velark_native::Event as E;
        match event {
            // Only a key of an invite gets this far.
            E::Connected { conn, peer } => {
                if self.muxes.len() >= MAX_GUESTS {
                    return self.broken.push((conn, STOPPED));
                }
                let guest = self.next;
                self.next += 1;
                let side = Side::Host {
                    tcp: self.tcp.clone(),
                    udp: self.udp.clone(),
                };
                self.muxes.push(Mux::new(conn, peer, guest, side));
                self.joined.push((conn, guest));
            }
            E::Message {
                conn,
                channel,
                payload,
            } => {
                let mux = self.muxes.iter_mut().find(|m| m.conn == conn);
                if mux.is_some_and(|m| m.message(channel, payload).is_err()) {
                    self.fail(conn);
                }
            }
            E::Closed { conn, .. } => self.drop_session(conn),
        }
    }
    fn stats(&self, engine: &mut AsyncSocket) -> Stats {
        let mut all = Stats {
            sent: self.gone.sent,
            received: self.gone.received,
            dropped: self.gone.dropped,
            ..Stats::default()
        };
        for mux in &self.muxes {
            add(&mut all, mux, engine);
        }
        all
    }
}

/// Add one session to the statistics.
pub(crate) fn add(all: &mut Stats, mux: &Mux, engine: &mut AsyncSocket) {
    let count = mux.count();
    all.sent += count.sent;
    all.received += count.received;
    all.dropped += count.dropped;
    all.flows.extend(mux.flow_stats());
    if let Some(s) = engine.endpoint().stats(mux.conn) {
        all.dropped += s.messages_dropped;
        all.paths.push(PathStats {
            guest: mux.guest,
            invite: mux.peer,
            rtt: s.smoothed_rtt,
            loss_ppm: s.loss_ppm,
            packets_lost: s.packets_lost,
        });
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn run(
    mut engine: AsyncSocket,
    hub: Hub,
    mut commands: mpsc::Receiver<Command>,
    udp_idle: Duration,
) {
    // Both the engine's events and the local sockets change it, never at the same time.
    let hub = Mutex::new(hub);
    let mut scratch = Scratch::new();
    let mut tick = tokio::time::interval((udp_idle / 4).max(Duration::from_millis(1)));
    let mut stopped = None;
    loop {
        let expiring = lock(&hub).muxes.iter().any(Mux::has_datagram_flows);
        let local = poll_fn(|cx| {
            let mut any = false;
            for mux in &mut lock(&hub).muxes {
                any |= mux.poll(cx);
            }
            if any { Poll::Ready(()) } else { Poll::Pending }
        });
        tokio::select! {
            got = engine.recv(|e| lock(&hub).engine_event(e)) => {
                if got.is_err() {
                    break;
                }
            }
            () = local => {}
            command = commands.recv() => match command {
                None => break,
                Some(Command::Stop(answer)) => {
                    stopped = Some(answer);
                    break;
                }
                Some(Command::Allow(key, answer)) => {
                    engine.endpoint().allow(key);
                    let _ = answer.send(());
                }
                Some(Command::Stats(answer)) => {
                    let _ = answer.send(lock(&hub).stats(&mut engine));
                }
                Some(Command::Remove(guest, answer)) => {
                    let key = lock(&hub).muxes.iter().find(|m| m.guest == guest).map(|m| m.peer);
                    if let Some(key) = key {
                        revoke(&mut engine, &hub, key).await;
                    }
                    let _ = answer.send(key.is_some());
                }
                Some(Command::Revoke(key, answer)) => {
                    revoke(&mut engine, &hub, key).await;
                    let _ = answer.send(());
                }
            },
            _ = tick.tick(), if expiring => {
                for mux in &mut lock(&hub).muxes {
                    mux.expire(udp_idle);
                }
            }
        }
        {
            let mut hub = lock(&hub);
            for (conn, guest) in std::mem::take(&mut hub.joined) {
                let invite = hub.muxes.iter().find(|m| m.conn == conn).map(|m| m.peer);
                if let (Some(addr), Some(invite)) = (engine.endpoint().address(conn), invite) {
                    hub.tell(Event::Joined {
                        guest,
                        addr,
                        invite,
                    });
                }
            }
            let mut failed = Vec::new();
            for mux in &mut hub.muxes {
                if mux.pump(&mut engine, &mut scratch).is_err() {
                    failed.push(mux.conn);
                }
            }
            failed.into_iter().for_each(|conn| hub.fail(conn));
        }
        let broken = std::mem::take(&mut lock(&hub).broken);
        for (conn, code) in broken {
            let _ = engine.close(conn, code).await;
        }
        if engine.flush().await.is_err() {
            break;
        }
    }
    let conns: Vec<_> = lock(&hub).muxes.iter().map(|m| m.conn).collect();
    for conn in conns {
        let _ = engine.close(conn, STOPPED).await;
    }
    drop(engine);
    drop(hub);
    if let Some(answer) = stopped {
        let _ = answer.send(());
    }
}

/// The invite is good no longer, and every session that came with it ends.
async fn revoke(engine: &mut AsyncSocket, hub: &Mutex<Hub>, key: PublicKey) {
    let theirs: Vec<_> = {
        let hub = lock(hub);
        let theirs = hub.muxes.iter().filter(|m| m.peer == key);
        theirs.map(|m| m.conn).collect()
    };
    for conn in theirs {
        // The goodbye tells their program not to come back.
        let _ = engine.close(conn, REMOVED).await;
        lock(hub).drop_session(conn);
    }
    engine.endpoint().revoke(&key);
}
