//! A way in for friends elsewhere when the router will not forward a port.
//!
//! Most routers let an answer in to whatever was sent out. So the room and the friend send to
//! each other at the same time, and to both routers the other looks like an answer. For that
//! each needs to know the address that its router gives it, which public STUN servers
//! (RFC 5389) tell, and to learn that of the other: the room's is in the invite, the friend's
//! in a short code that the host pastes.
//!
//! The door is a socket of its own that passes datagrams on between the outside and the room
//! on loopback. It reads none of them, they stay encrypted from end to end.
use crate::{chat::Failure, session::Until};
use std::{
    collections::{HashMap, VecDeque},
    fmt,
    future::Future,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::{UdpSocket, lookup_host},
    sync::mpsc,
    time::{MissedTickBehavior, interval, sleep, timeout},
};
use velark_kit::Identity;
use velark_portmap::is_public;

/// Asked for our public address. Of different companies, since two have to agree.
const SERVERS: [&str; 3] = [
    "stun.l.google.com:19302",
    "stun.cloudflare.com:3478",
    "stun.nextcloud.com:3478",
];
/// How long to look for the servers, and how long to wait for their answers.
const PATIENCE: Duration = Duration::from_secs(3);
const ASK_AGAIN: Duration = Duration::from_millis(500);
/// A router forgets an address that is not used for a while, often after 30 s.
const KEEP: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_millis(250);
/// How long the room sends to a friend whose code was pasted.
const KNOCKING: Duration = Duration::from_secs(120);
/// The most friends it sends to at a time, and the most that have come in.
const MOST_KNOCKING: usize = 16;
const MOST_INSIDE: usize = 64;
/// Who is silent for this long is gone, since the room itself gives up on them earlier.
const GONE: Duration = Duration::from_secs(60);
/// And this long if the place is needed.
const QUIET: Duration = Duration::from_secs(5);
/// Longer than any datagram of the engine.
const LONGEST: usize = 2048;
/// What the engine sends first, and how long that is at least. A stranger who sends anything
/// else gets no place.
const FIRST: u8 = 1;
const FIRST_LONG: usize = 1200;
/// Opens the way for the answer. The engine takes no notice of it.
const KNOCK: [u8; 1] = [0];

/// The outside. In tests it is a made-up network with routers.
pub trait Wire: Send + Sync + 'static {
    /// What cannot be sent is lost, as on any network.
    fn put(&self, data: &[u8], to: SocketAddr) -> impl Future<Output = ()> + Send;
    /// Cancelling it loses nothing.
    fn take(&self, into: &mut [u8]) -> impl Future<Output = (usize, SocketAddr)> + Send;
}
impl Wire for UdpSocket {
    async fn put(&self, data: &[u8], to: SocketAddr) {
        let _ = self.send_to(data, to).await;
    }
    async fn take(&self, into: &mut [u8]) -> (usize, SocketAddr) {
        loop {
            match self.recv_from(into).await {
                Ok(got) => return got,
                // Windows reports here that an earlier datagram did not arrive.
                Err(_) => sleep(Duration::from_millis(1)).await,
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum NoDoor {
    /// No server answered.
    Silent,
    /// The router shows another address to everybody, so nobody can be told where we are.
    Shifting,
}
impl fmt::Display for NoDoor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Silent => "no server on the internet told us our address",
            Self::Shifting => "your router uses another port for everybody you talk to",
        })
    }
}

/// A socket that knows how it looks from outside.
pub struct Door<W = UdpSocket> {
    wire: Arc<W>,
    asked: Asked,
    pub public: SocketAddr,
}
impl Door {
    /// Uses `port` if it is free: many routers then show the same port outside, and
    /// yesterday's invite still leads here.
    pub async fn open(port: u16) -> Result<Self, NoDoor> {
        let any = |port| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port));
        let socket = match any(port).await {
            Ok(socket) => socket,
            Err(_) => any(0).await.map_err(|_| NoDoor::Silent)?,
        };
        Self::over(socket, servers().await).await
    }
}
impl<W: Wire> Door<W> {
    async fn over(wire: W, servers: Vec<SocketAddr>) -> Result<Self, NoDoor> {
        let asked = Asked::new(servers).ok_or(NoDoor::Silent)?;
        let mut told: Vec<(SocketAddr, SocketAddr)> = vec![];
        let listen = async {
            let (mut again, mut buf) = (interval(ASK_AGAIN), [0; LONGEST]);
            while told.len() < 2 {
                tokio::select! {
                    _ = again.tick() => asked.ask(&wire).await,
                    (n, from) = wire.take(&mut buf) => {
                        if let Some(at) = asked.answer(&buf[..n], from)
                            && told.iter().all(|(who, _)| *who != from)
                        {
                            told.push((from, at));
                        }
                    }
                }
            }
        };
        let _ = timeout(PATIENCE, listen).await;
        match told[..] {
            [] => Err(NoDoor::Silent),
            [(_, one), (_, other), ..] if one != other => Err(NoDoor::Shifting),
            // One alone cannot tell whether others see the same. It is worth the try.
            [(_, public), ..] => Ok(Self {
                wire: Arc::new(wire),
                asked,
                public,
            }),
        }
    }

    /// Let friends in to `room` until this is dropped. `knocks` are the addresses from their
    /// codes. `moved` is called when our own address has changed.
    pub async fn host(
        mut self,
        room: SocketAddr,
        mut knocks: mpsc::Receiver<SocketAddr>,
        moved: impl Fn(SocketAddr),
    ) {
        let mut inside: HashMap<SocketAddr, Inside> = HashMap::new();
        let mut knocking: VecDeque<(SocketAddr, Instant)> = VecDeque::new();
        let mut tick = steady(TICK);
        let mut keep = steady(KEEP);
        let mut buf = [0; LONGEST];
        let mut more = true;
        loop {
            tokio::select! {
                (n, from) = self.wire.take(&mut buf) => {
                    let data = &buf[..n];
                    if self.asked.is_server(from) {
                        self.heard(data, from, &moved);
                        continue;
                    }
                    let now = Instant::now();
                    if !inside.contains_key(&from) {
                        let first = data.first() == Some(&FIRST) && n >= FIRST_LONG;
                        if !first || !make_room(&mut inside, now) {
                            continue;
                        }
                        let Ok(way) = Inside::new(room, from, self.wire.clone()).await else {
                            continue;
                        };
                        inside.insert(from, way);
                    }
                    // They are through, so there is no need to knock any more.
                    knocking.retain(|(at, _)| *at != from);
                    if let Some(way) = inside.get_mut(&from) {
                        way.seen = now;
                        let _ = way.socket.send(data).await;
                    }
                }
                knock = knocks.recv(), if more => match knock {
                    Some(at) => {
                        knocking.retain(|(old, _)| *old != at);
                        knocking.truncate(MOST_KNOCKING - 1);
                        knocking.push_front((at, Instant::now()));
                    }
                    None => more = false,
                },
                _ = tick.tick() => {
                    knocking.retain(|(_, since)| since.elapsed() < KNOCKING);
                    for (at, _) in &knocking {
                        self.wire.put(&KNOCK, *at).await;
                    }
                    let now = Instant::now();
                    for (at, _) in inside.extract_if(|_, way| now - way.seen >= GONE) {
                        // They may be trying to come back, and our router has forgotten them.
                        knocking.truncate(MOST_KNOCKING - 1);
                        knocking.push_front((at, now));
                    }
                }
                _ = keep.tick() => self.asked.ask(&*self.wire).await,
            }
        }
    }

    /// Pass on between a client that dials `inner` and the door of the room at `room`, until
    /// this is dropped.
    pub async fn visit(mut self, inner: UdpSocket, room: SocketAddr, moved: impl Fn(SocketAddr)) {
        let mut keep = steady(KEEP);
        let (mut buf, mut own) = ([0; LONGEST], [0; LONGEST]);
        // The client takes another socket when it dials again.
        let mut client = None;
        loop {
            tokio::select! {
                (n, from) = self.wire.take(&mut buf) => {
                    if self.asked.is_server(from) {
                        self.heard(&buf[..n], from, &moved);
                    } else if from == room && let Some(client) = client {
                        inner.put(&buf[..n], client).await;
                    }
                }
                (n, from) = inner.take(&mut own) => {
                    client = Some(from);
                    self.wire.put(&own[..n], room).await;
                }
                _ = keep.tick() => self.asked.ask(&*self.wire).await,
            }
        }
    }

    fn heard(&mut self, data: &[u8], from: SocketAddr, moved: &impl Fn(SocketAddr)) {
        if let Some(at) = self.asked.answer(data, from)
            && at != self.public
        {
            self.public = at;
            moved(at);
        }
    }
}

fn steady(every: Duration) -> tokio::time::Interval {
    let mut ticks = interval(every);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ticks
}

/// Somebody who came in, with a socket of their own on loopback so that the room can tell
/// them apart.
struct Inside {
    socket: Arc<UdpSocket>,
    seen: Instant,
    _back: Until,
}
impl Inside {
    async fn new(
        room: SocketAddr,
        friend: SocketAddr,
        wire: Arc<impl Wire>,
    ) -> std::io::Result<Self> {
        let socket = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?);
        socket.connect(room).await?;
        let from = socket.clone();
        let back = tokio::spawn(async move {
            let mut buf = [0; LONGEST];
            loop {
                let (n, _) = from.take(&mut buf).await;
                wire.put(&buf[..n], friend).await;
            }
        });
        Ok(Self {
            socket,
            seen: Instant::now(),
            _back: Until(Some(back)),
        })
    }
}

/// Whether there is room for one more, if need be instead of who has been quiet the longest.
fn make_room(inside: &mut HashMap<SocketAddr, Inside>, now: Instant) -> bool {
    if inside.len() < MOST_INSIDE {
        return true;
    }
    let oldest = inside.iter().min_by_key(|(_, way)| way.seen);
    let quiet = oldest.filter(|(_, way)| now.duration_since(way.seen) >= QUIET);
    match quiet.map(|(at, _)| *at) {
        Some(at) => inside.remove(&at).is_some(),
        None => false,
    }
}

// ---- how we look from outside ----

const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];

/// The servers, and the number that only they know.
struct Asked {
    servers: Vec<SocketAddr>,
    number: [u8; 12],
}
impl Asked {
    fn new(servers: Vec<SocketAddr>) -> Option<Self> {
        // A new public key is as random as it gets.
        let random = Identity::generate().ok()?.public();
        Some(Self {
            servers,
            number: *random.first_chunk()?,
        })
    }
    fn is_server(&self, from: SocketAddr) -> bool {
        self.servers.contains(&from)
    }
    async fn ask(&self, wire: &impl Wire) {
        // A binding request without attributes.
        let mut request = vec![0, 1, 0, 0];
        request.extend(COOKIE);
        request.extend(self.number);
        for server in &self.servers {
            wire.put(&request, *server).await;
        }
    }
    /// Our address in a server's answer. The number keeps others from making one up.
    fn answer(&self, data: &[u8], from: SocketAddr) -> Option<SocketAddr> {
        let (head, mut rest) = data.split_first_chunk::<20>()?;
        let ours = head[..2] == [1, 1] && head[4..8] == COOKIE && head[8..] == self.number;
        if !ours || !self.is_server(from) {
            return None;
        }
        let mut plain = None;
        while let Some(([a, b, c, d], after)) = rest.split_first_chunk::<4>() {
            let long = usize::from(u16::from_be_bytes([*c, *d]));
            let value = after.get(..long)?;
            // Family 1 is IPv4.
            if let [_, 1, p, q, w, x, y, z] = *value {
                match [*a, *b] {
                    // Mixed with the cookie, since some routers rewrite addresses they see.
                    [0, 0x20] => {
                        let mix = |v: [u8; 4]| std::array::from_fn(|i| v[i] ^ COOKIE[i]);
                        let ip: [u8; 4] = mix([w, x, y, z]);
                        let [p, q, ..]: [u8; 4] = mix([p, q, 0, 0]);
                        return usable(ip, [p, q]);
                    }
                    [0, 1] => plain = usable([w, x, y, z], [p, q]),
                    _ => {}
                }
            }
            rest = after.get(long.next_multiple_of(4)..).unwrap_or_default();
        }
        plain
    }
}

fn usable(ip: [u8; 4], port: [u8; 2]) -> Option<SocketAddr> {
    let at = SocketAddr::from((ip, u16::from_be_bytes(port)));
    can_be_a_friend(at).then_some(at)
}

/// Whether a room may be made to send to this address: only to what is out there, never to
/// something in our own network.
pub fn can_be_a_friend(at: SocketAddr) -> bool {
    matches!(at, SocketAddr::V4(at) if is_public(*at.ip()) && at.port() != 0)
}

async fn servers() -> Vec<SocketAddr> {
    let looks = SERVERS.map(|name| {
        tokio::spawn(timeout(PATIENCE, async move {
            let mut found = lookup_host(name).await.ok()?;
            found.find(|at| can_be_a_friend(*at))
        }))
    });
    let mut all = vec![];
    for look in looks {
        if let Ok(Ok(Some(at))) = look.await {
            all.push(at);
        }
    }
    all
}

/// The door of a friend on the way to `room`, and where the client has to dial.
pub struct Way {
    pub dial: SocketAddr,
    /// Where the room has to send to, which goes into the code.
    pub public: SocketAddr,
    _open: Until,
}
impl Way {
    pub async fn to(
        room: SocketAddr,
        moved: impl Fn(SocketAddr) + Send + 'static,
    ) -> Result<Self, Failure> {
        let door = Door::open(0).await.map_err(|e| e.to_string())?;
        Self::through(door, room, moved).await
    }
    async fn through(
        door: Door<impl Wire>,
        room: SocketAddr,
        moved: impl Fn(SocketAddr) + Send + 'static,
    ) -> Result<Self, Failure> {
        let inner = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let (dial, public) = (inner.local_addr()?, door.public);
        let open = tokio::spawn(door.visit(inner, room, moved));
        Ok(Self {
            dial,
            public,
            _open: Until(Some(open)),
        })
    }
}

#[cfg(test)]
mod tests;
