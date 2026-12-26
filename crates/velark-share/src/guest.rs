//! The side that wants to reach the service: it listens on loopback for this computer only.
use crate::{
    BROKEN, BYE, EVENTS, Event, Invite, REMOVED, Stats, closed,
    host::{add, lock},
    mux::{Mux, Scratch, Side, Totals},
    wire,
};
use std::{
    future::{Future, poll_fn},
    io::{self, ErrorKind},
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{mpsc, oneshot},
    task::JoinSet,
    time::sleep,
};
use velark_native::{CloseReason, Config, ConnId, Identity, net::AsyncSocket};

/// The plain word for the usual reason why a port cannot be had.
fn taken(e: io::Error, kind: &str, at: SocketAddr) -> io::Error {
    let port = at.port();
    let why = match e.kind() {
        ErrorKind::AddrInUse => "another program on this computer uses it".into(),
        _ => e.to_string(),
    };
    io::Error::new(
        e.kind(),
        format!("cannot listen on {kind} port {port}: {why}"),
    )
}

/// How much earlier each address is tried than the one after it.
const HEAD_START: Duration = Duration::from_millis(250);
const RETRY: Duration = Duration::from_millis(500);
const TURN_DATAGRAMS: usize = 64;

#[derive(Clone, Copy, Debug)]
pub struct JoinConfig {
    /// Loopback ports to listen on. `None` takes the ports of the services, 0 any free ones,
    /// and another number that one and those after it.
    pub tcp_port: Option<u16>,
    pub udp_port: Option<u16>,
    /// A source address that is silent for this long is forgotten.
    pub udp_idle: Duration,
}
impl Default for JoinConfig {
    fn default() -> Self {
        Self {
            tcp_port: None,
            udp_port: None,
            udp_idle: Duration::from_secs(60),
        }
    }
}

enum Command {
    Stats(oneshot::Sender<Stats>),
    Leave(oneshot::Sender<()>),
}

/// A joined share. Dropping it leaves.
pub struct Guest {
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    tcp: Vec<SocketAddr>,
    udp: Vec<SocketAddr>,
}
impl Guest {
    /// Listen on loopback and reach the host. Fails if a port is taken or nobody lets us in.
    pub async fn join(invite: Invite, config: JoinConfig) -> io::Result<Self> {
        let local = |wanted: Option<u16>, at: usize, service: u16| {
            let port = match wanted {
                None => service,
                Some(0) => 0,
                Some(first) => first.saturating_add(at as u16),
            };
            SocketAddr::from((Ipv4Addr::LOCALHOST, port))
        };
        let (mut tcp, mut tcp_at) = (Vec::new(), Vec::new());
        for (at, &port) in invite.tcp.iter().enumerate() {
            let want = local(config.tcp_port, at, port);
            let listener = TcpListener::bind(want)
                .await
                .map_err(|e| taken(e, "TCP", want))?;
            tcp_at.push(listener.local_addr()?);
            tcp.push(listener);
        }
        let (mut udp, mut udp_at) = (Vec::new(), Vec::new());
        for (at, &port) in invite.udp.iter().enumerate() {
            let want = local(config.udp_port, at, port);
            let socket = UdpSocket::bind(want)
                .await
                .map_err(|e| taken(e, "UDP", want))?;
            udp_at.push(socket.local_addr()?);
            udp.push(Arc::new(socket));
        }
        let session = connect(invite.clone()).await?;
        let (commands, inbox) = mpsc::channel(16);
        let (events, outbox) = mpsc::channel(EVENTS);
        let hub = Hub {
            mux: None,
            listeners: tcp,
            udp,
            accepted: Vec::new(),
            datagrams: 0,
            lost: None,
            gone: Totals::default(),
        };
        tokio::spawn(run(invite, hub, session, inbox, events, config.udp_idle));
        Ok(Self {
            commands,
            events: outbox,
            tcp: tcp_at,
            udp: udp_at,
        })
    }
    /// Where this computer's programs connect to, for TCP, in the order of the invite.
    pub fn tcp_addrs(&self) -> &[SocketAddr] {
        &self.tcp
    }
    pub fn udp_addrs(&self) -> &[SocketAddr] {
        &self.udp
    }
    async fn ask<T>(&self, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> io::Result<T> {
        let (answer, answered) = oneshot::channel();
        let sent = self.commands.send(command(answer)).await;
        sent.map_err(|_| closed())?;
        answered.await.map_err(|_| closed())
    }
    pub async fn stats(&self) -> io::Result<Stats> {
        self.ask(Command::Stats).await
    }
    pub async fn leave(self) {
        let _ = self.ask(Command::Leave).await;
    }
    /// `None` once the guest is over.
    pub async fn next_event(&mut self) -> Option<Event> {
        self.events.recv().await
    }
}

type Session = (AsyncSocket, ConnId, SocketAddr);

/// The session with whichever address of the invite answers first.
async fn connect(invite: Invite) -> io::Result<Session> {
    let mut tries = JoinSet::new();
    for (n, &to) in invite.addrs.iter().enumerate() {
        let config = Config::new(Identity::from_private(invite.secret), wire::channels());
        let host = invite.host;
        tries.spawn(async move {
            sleep(HEAD_START * n as u32).await;
            let local: SocketAddr = match to {
                _ if to.ip().is_loopback() => (to.ip(), 0).into(),
                SocketAddr::V4(_) => ([0; 4], 0).into(),
                SocketAddr::V6(_) => (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
            };
            let (engine, conn) = AsyncSocket::connect(local, to, host, config).await?;
            Ok((engine, conn, to))
        });
    }
    let mut last = io::Error::new(ErrorKind::InvalidInput, "the invite has no address");
    while let Some(done) = tries.join_next().await {
        match done.map_err(io::Error::other)? {
            Ok(session) => return Ok(session),
            Err(e) => last = e,
        }
    }
    Err(match last.kind() {
        ErrorKind::ConnectionRefused | ErrorKind::TimedOut => io::Error::new(
            last.kind(),
            "nobody answered. The host may be off or out of reach, or the invite is no longer \
             good",
        ),
        _ => last,
    })
}

struct Hub {
    mux: Option<Mux>,
    listeners: Vec<TcpListener>,
    udp: Vec<Arc<UdpSocket>>,
    accepted: Vec<(usize, TcpStream)>,
    /// Which of the sockets have datagrams, one bit each.
    datagrams: u8,
    /// Why the session ended.
    lost: Option<CloseReason>,
    gone: Totals,
}
impl Hub {
    /// Ready once a local program or socket wants something.
    fn poll(&mut self, cx: &mut Context<'_>) -> bool {
        let Some(mux) = &mut self.mux else {
            return false;
        };
        let mut any = mux.poll(cx);
        for (port, listener) in self.listeners.iter().enumerate() {
            if mux.has_room()
                && let Poll::Ready(Ok((stream, _))) = listener.poll_accept(cx)
            {
                self.accepted.push((port, stream));
                any = true;
            }
        }
        for (port, udp) in self.udp.iter().enumerate() {
            if udp.poll_recv_ready(cx).is_ready() {
                self.datagrams |= 1 << port;
            }
        }
        any || self.datagrams != 0
    }
    fn pump(&mut self, engine: &mut AsyncSocket, scratch: &mut Scratch) {
        let Some(mux) = &mut self.mux else {
            return;
        };
        for (port, stream) in self.accepted.drain(..) {
            mux.accepted(port, stream);
        }
        let ready = std::mem::take(&mut self.datagrams);
        for (port, udp) in self.udp.iter().enumerate() {
            if ready & 1 << port == 0 {
                continue;
            }
            for _ in 0..TURN_DATAGRAMS {
                match udp.try_recv_from(Mux::room(scratch)) {
                    Ok((n, from)) => mux.forward(engine, port, from, scratch, n),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    // Windows reports here that a program we answered has gone.
                    Err(_) => {}
                }
            }
        }
        if mux.pump(engine, scratch).is_err() {
            self.lost = Some(CloseReason::Protocol);
        }
    }
    fn engine_event(&mut self, event: velark_native::Event<'_>) {
        use velark_native::Event as E;
        match event {
            E::Connected { .. } => {}
            E::Message {
                channel, payload, ..
            } => {
                let broken = self.mux.as_mut().map(|m| m.message(channel, payload));
                if matches!(broken, Some(Err(_))) {
                    self.lost = Some(CloseReason::Protocol);
                }
            }
            E::Closed { reason, .. } => self.lost = Some(reason),
        }
    }
    fn begin(&mut self, conn: ConnId, host: [u8; 32]) {
        let side = Side::Guest {
            udp: self.udp.clone(),
        };
        self.mux = Some(Mux::new(conn, host, 0, side));
        self.lost = None;
    }
    /// Close all flows of the session.
    fn end(&mut self) {
        if let Some(mux) = self.mux.take() {
            let all = mux.count();
            self.gone.sent += all.sent;
            self.gone.received += all.received;
            self.gone.dropped += all.dropped;
        }
        self.accepted.clear();
    }
    fn stats(&self, engine: Option<&mut AsyncSocket>) -> Stats {
        let mut all = Stats {
            sent: self.gone.sent,
            received: self.gone.received,
            dropped: self.gone.dropped,
            ..Stats::default()
        };
        if let (Some(mux), Some(engine)) = (&self.mux, engine) {
            add(&mut all, mux, engine);
        }
        all
    }
    /// Without a session, programs are turned away at once and not left to wait.
    fn turn_away(&mut self, cx: &mut Context<'_>) {
        for listener in &self.listeners {
            while let Poll::Ready(Ok((stream, _))) = listener.poll_accept(cx) {
                let _ = stream.set_zero_linger();
            }
        }
        for udp in &self.udp {
            let mut byte = [0];
            let mut into = tokio::io::ReadBuf::new(&mut byte);
            // An error here says that a datagram was too long for it, which drops it too.
            while udp.poll_recv_from(cx, &mut into).is_ready() {
                self.gone.dropped += 1;
                into.clear();
            }
        }
    }
}

async fn run(
    invite: Invite,
    hub: Hub,
    first: Session,
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
    udp_idle: Duration,
) {
    let hub = Mutex::new(hub);
    let mut scratch = Scratch::new();
    let mut session = Some(first);
    loop {
        let (mut engine, conn, _) = match session.take() {
            Some(session) => session,
            None => {
                let mut again = Box::pin(async {
                    sleep(RETRY).await;
                    connect(invite.clone()).await
                });
                let found = loop {
                    let next = poll_fn(|cx| {
                        lock(&hub).turn_away(cx);
                        again.as_mut().poll(cx)
                    });
                    tokio::select! {
                        found = next => break found,
                        command = commands.recv() => match command {
                            Some(Command::Stats(answer)) => {
                                let _ = answer.send(lock(&hub).stats(None));
                            }
                            Some(Command::Leave(answer)) => {
                                drop(hub);
                                let _ = answer.send(());
                                return;
                            }
                            None => return,
                        },
                    }
                };
                let Ok(found) = found else { continue };
                let _ = events.try_send(Event::Connected { addr: found.2 });
                found
            }
        };
        lock(&hub).begin(conn, invite.host);
        match serve(&mut engine, &hub, &mut scratch, &mut commands, udp_idle).await {
            Served::Lost(reason) => {
                lock(&hub).end();
                if reason == CloseReason::Protocol {
                    let _ = engine.close(conn, BROKEN).await;
                }
                if reason == CloseReason::Peer(REMOVED) {
                    let _ = events.try_send(Event::Removed);
                    return;
                }
                let _ = events.try_send(Event::Disconnected);
            }
            Served::Left(answer) => {
                let _ = engine.close(conn, BYE).await;
                // Free the ports before the answer.
                drop(hub);
                if let Some(answer) = answer {
                    let _ = answer.send(());
                }
                return;
            }
        }
    }
}

enum Served {
    Lost(CloseReason),
    Left(Option<oneshot::Sender<()>>),
}

async fn serve(
    engine: &mut AsyncSocket,
    hub: &Mutex<Hub>,
    scratch: &mut Scratch,
    commands: &mut mpsc::Receiver<Command>,
    udp_idle: Duration,
) -> Served {
    let mut tick = tokio::time::interval((udp_idle / 4).max(Duration::from_millis(1)));
    loop {
        let expiring = lock(hub).mux.as_ref().is_some_and(Mux::has_datagram_flows);
        let local = poll_fn(|cx| match lock(hub).poll(cx) {
            true => Poll::Ready(()),
            false => Poll::Pending,
        });
        tokio::select! {
            got = engine.recv(|e| lock(hub).engine_event(e)) => {
                if got.is_err() {
                    return Served::Lost(CloseReason::Idle);
                }
            }
            () = local => {}
            command = commands.recv() => match command {
                None => return Served::Left(None),
                Some(Command::Leave(answer)) => return Served::Left(Some(answer)),
                Some(Command::Stats(answer)) => {
                    let _ = answer.send(lock(hub).stats(Some(engine)));
                }
            },
            _ = tick.tick(), if expiring => {
                if let Some(mux) = &mut lock(hub).mux {
                    mux.expire(udp_idle);
                }
            }
        }
        {
            let mut hub = lock(hub);
            if hub.lost.is_none() {
                hub.pump(engine, scratch);
            }
            if let Some(reason) = hub.lost {
                return Served::Lost(reason);
            }
        }
        if engine.flush().await.is_err() {
            return Served::Lost(CloseReason::Idle);
        }
    }
}
