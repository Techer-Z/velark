//! The flows of one session: local sockets on one side, engine messages on the other.
//! One task owns all of it. It waits in `poll`, does the work in `pump`, and `message`
//! takes what the engine received.
use crate::{
    FlowStats, MAX_PORTS, MAX_TCP_FLOWS, MAX_UDP_FLOWS,
    wire::{self, CHUNK, CONTROL, DATAGRAMS, HEADER, PREFIX, Tcp, WINDOW, port_of},
};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    io::{self, ErrorKind},
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWrite,
    net::{TcpStream, UdpSocket},
};
use velark_native::{ConnId, PublicKey, net::AsyncSocket};

/// Reads of one TCP flow, and datagrams of one socket, before the next one has its turn.
const TURN_CHUNKS: usize = 4;
const TURN_DATAGRAMS: usize = 64;
/// Messages that may wait for room in the engine. More means that the peer takes nothing.
const MOST_WAITING: usize = 1024;
/// Longer than any datagram, so that none is ever cut.
const LARGEST: usize = 65_536;

/// The peer did what no correct one does.
#[derive(Debug)]
pub struct Violation;

/// Buffers that all sessions of the task share.
pub struct Scratch {
    tcp: Box<[u8]>,
    udp: Box<[u8]>,
}
impl Scratch {
    pub fn new() -> Self {
        Self {
            tcp: vec![0; HEADER + CHUNK].into(),
            udp: vec![0; PREFIX + LARGEST].into(),
        }
    }
}

type Connecting = Pin<Box<dyn Future<Output = io::Result<TcpStream>> + Send>>;
enum Stream {
    Connecting(Connecting),
    Open(TcpStream),
}

struct Flow {
    id: u32,
    stream: Stream,
    /// Bytes that the peer still lets us send.
    credit: usize,
    /// A message that the engine had no room for. Nothing more is read until it is gone.
    held: Option<Vec<u8>>,
    read_done: bool,
    /// Bytes from the peer that the local socket has not taken yet, from `at` on.
    out: Vec<u8>,
    at: usize,
    /// Bytes written since the peer was last given credit.
    ungranted: usize,
    fin: bool,
    write_done: bool,
    /// It ends now, with a reset for the local program.
    broken: bool,
    /// Whether to say so to the peer, which it does not need if the reset came from there.
    tell: bool,
    readable: bool,
    writable: bool,
    sent: u64,
    received: u64,
}
impl Flow {
    fn new(id: u32, stream: Stream) -> Self {
        Self {
            id,
            stream,
            credit: WINDOW,
            held: None,
            read_done: false,
            out: Vec::new(),
            at: 0,
            ungranted: 0,
            fin: false,
            write_done: false,
            broken: false,
            tell: false,
            readable: false,
            writable: false,
            sent: 0,
            received: 0,
        }
    }
    fn fail(&mut self) {
        (self.broken, self.tell) = (true, true);
    }
    fn over(&self) -> bool {
        self.broken || self.read_done && self.write_done && self.held.is_none()
    }
    fn waiting_out(&self) -> bool {
        self.at < self.out.len() || self.fin && !self.write_done
    }

    fn take(&mut self, mut data: &[u8]) -> Result<(), Violation> {
        if self.fin || self.out.len() - self.at + self.ungranted + data.len() > WINDOW {
            return Err(Violation);
        }
        // Straight from the engine's buffer to the socket, as long as that keeps up.
        if let Stream::Open(stream) = &self.stream
            && self.at == self.out.len()
        {
            match stream.try_write(data) {
                Ok(n) => {
                    self.wrote(n);
                    data = &data[n..];
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => self.fail(),
            }
        }
        if !data.is_empty() {
            if self.at > WINDOW / 2 {
                self.out.drain(..self.at);
                self.at = 0;
            }
            self.out.extend_from_slice(data);
        }
        Ok(())
    }
    fn wrote(&mut self, n: usize) {
        self.ungranted += n;
        self.received += n as u64;
    }
    /// Write what waits, and close our direction of the socket after the last of it.
    fn drain(&mut self) {
        let Stream::Open(stream) = &mut self.stream else {
            return;
        };
        while self.at < self.out.len() {
            match stream.try_write(&self.out[self.at..]) {
                Ok(n) => {
                    self.at += n;
                    self.ungranted += n;
                    self.received += n as u64;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(_) => return self.fail(),
            }
        }
        self.out.clear();
        self.at = 0;
        if self.fin && !self.write_done {
            // Shutting down a TCP socket does not wait.
            let mut cx = Context::from_waker(Waker::noop());
            match Pin::new(stream).poll_shutdown(&mut cx) {
                Poll::Ready(Ok(())) => self.write_done = true,
                _ => self.fail(),
            }
        }
    }
    /// Close with a reset, so that the program does not take a cut stream for a whole one.
    fn abort(self) {
        if let Stream::Open(stream) = self.stream {
            let _ = stream.set_zero_linger();
        }
    }
}

struct Datagrams {
    id: u32,
    last: Instant,
    sent: u64,
    received: u64,
    peer: Peer,
}
enum Peer {
    /// Guest: which listening socket, and the program's address there.
    Program(usize, SocketAddr),
    /// Host: a socket of its own to the service.
    Service { socket: UdpSocket, readable: bool },
}

/// What this side of the session does.
pub enum Side {
    /// The services, and nothing else can be reached.
    Host {
        tcp: Vec<SocketAddr>,
        udp: Vec<SocketAddr>,
    },
    /// The listening sockets, one for each shared UDP port.
    Guest { udp: Vec<Arc<UdpSocket>> },
}

/// Totals of flows that are gone, of this side.
#[derive(Clone, Copy, Default)]
pub struct Totals {
    pub sent: u64,
    pub received: u64,
    pub dropped: u64,
}

pub struct Mux {
    pub conn: ConnId,
    /// The key that this peer proved to have.
    pub peer: PublicKey,
    /// Which guest, as the application knows them.
    pub guest: u32,
    side: Side,
    flows: Vec<Flow>,
    udp: Vec<Datagrams>,
    /// Guest: the flow of each source address at each listening socket.
    sources: HashMap<(usize, SocketAddr), u32>,
    next: u32,
    turn: usize,
    /// Credit and resets that the engine had no room for.
    waiting: VecDeque<(u8, Vec<u8>)>,
    pub totals: Totals,
}

/// Queue a message. False if the engine has no room now.
fn queue(engine: &mut AsyncSocket, conn: ConnId, channel: u8, message: &[u8]) -> bool {
    match engine.queue(conn, channel, message) {
        Err(e) if e.kind() == ErrorKind::WouldBlock => false,
        // Otherwise the session is gone, and its end will be reported.
        _ => true,
    }
}

impl Mux {
    pub fn new(conn: ConnId, peer: PublicKey, guest: u32, side: Side) -> Self {
        Self {
            conn,
            peer,
            guest,
            side,
            flows: Vec::new(),
            udp: Vec::new(),
            sources: HashMap::new(),
            next: 0,
            turn: 0,
            waiting: VecDeque::new(),
            totals: Totals::default(),
        }
    }

    fn flow(&mut self, id: u32) -> Option<&mut Flow> {
        self.flows.iter_mut().find(|f| f.id == id)
    }
    fn say(&mut self, channel: u8, message: &[u8]) -> Result<(), Violation> {
        if self.waiting.len() >= MOST_WAITING {
            return Err(Violation);
        }
        self.waiting.push_back((channel, message.to_vec()));
        Ok(())
    }

    /// Whether another connection fits.
    pub fn has_room(&self) -> bool {
        self.flows.len() < MAX_TCP_FLOWS
    }
    fn number(&mut self, port: usize) -> u32 {
        let id = self.next * MAX_PORTS as u32 + port as u32;
        self.next += 1;
        id
    }
    /// Guest: a program has connected to the listener of this port.
    pub fn accepted(&mut self, port: usize, stream: TcpStream) {
        let id = self.number(port);
        let _ = stream.set_nodelay(true);
        let mut flow = Flow::new(id, Stream::Open(stream));
        // Sent before anything is read, so it arrives first.
        flow.held = Some(wire::open(id).to_vec());
        self.flows.push(flow);
    }

    pub fn message(&mut self, channel: u8, payload: &[u8]) -> Result<(), Violation> {
        if channel == DATAGRAMS {
            return self.datagram(payload);
        }
        let (id, said) = wire::read(channel, payload).ok_or(Violation)?;
        if said == Tcp::Open {
            // Only a guest opens, and only what is shared. The target is ours, not theirs.
            let Side::Host { tcp, .. } = &self.side else {
                return Err(Violation);
            };
            let &to = tcp.get(port_of(id)).ok_or(Violation)?;
            if self.flow(id).is_some() {
                return Err(Violation);
            }
            if !self.has_room() {
                return self.say(channel, &wire::reset(id));
            }
            let connect = Box::pin(async move {
                let stream = TcpStream::connect(to).await?;
                stream.set_nodelay(true)?;
                Ok(stream)
            });
            self.flows.push(Flow::new(id, Stream::Connecting(connect)));
            return Ok(());
        }
        // What was on the way when we ended the flow is of no interest.
        let Some(flow) = self.flow(id) else {
            return Ok(());
        };
        match said {
            Tcp::Data(data) => flow.take(data)?,
            Tcp::Fin => {
                if std::mem::replace(&mut flow.fin, true) {
                    return Err(Violation);
                }
                flow.drain();
            }
            Tcp::Reset => flow.broken = true,
            Tcp::Credit(n) => {
                flow.credit = flow.credit.saturating_add(n as usize);
                if flow.credit > WINDOW {
                    return Err(Violation);
                }
            }
            Tcp::Open => {}
        }
        Ok(())
    }

    fn datagram(&mut self, message: &[u8]) -> Result<(), Violation> {
        let (id, data) = message.split_first_chunk::<PREFIX>().ok_or(Violation)?;
        let id = u32::from_be_bytes(*id);
        let at = self.udp.iter().position(|f| f.id == id);
        let at = match (at, &self.side) {
            (Some(at), _) => at,
            (None, Side::Host { udp, .. }) => {
                let &to = udp.get(port_of(id)).ok_or(Violation)?;
                let full = self.udp.len() >= MAX_UDP_FLOWS;
                match (!full).then(|| connected(to, data)) {
                    Some(Ok(socket)) => self.udp.push(Datagrams {
                        id,
                        last: Instant::now(),
                        sent: 0,
                        received: data.len() as u64,
                        peer: Peer::Service {
                            socket,
                            readable: false,
                        },
                    }),
                    _ => self.totals.dropped += 1,
                }
                return Ok(());
            }
            // It expired here, and the answer comes too late.
            (None, Side::Guest { udp }) if port_of(id) < udp.len() => return Ok(()),
            _ => return Err(Violation),
        };
        let flow = &mut self.udp[at];
        flow.last = Instant::now();
        let sent = match (&flow.peer, &self.side) {
            (Peer::Service { socket, .. }, _) => socket.try_send(data),
            (Peer::Program(port, to), Side::Guest { udp }) => match udp.get(*port) {
                Some(socket) => socket.try_send_to(data, *to),
                None => return Ok(()),
            },
            _ => return Ok(()),
        };
        match sent {
            Ok(_) => flow.received += data.len() as u64,
            Err(_) => self.totals.dropped += 1,
        }
        Ok(())
    }

    /// Guest: send on what a program sent to the listening socket, which is in `scratch`.
    pub fn forward(
        &mut self,
        engine: &mut AsyncSocket,
        port: usize,
        from: SocketAddr,
        scratch: &mut Scratch,
        len: usize,
    ) {
        let id = match self.sources.get(&(port, from)) {
            Some(&id) => id,
            None if self.udp.len() < MAX_UDP_FLOWS => {
                let id = self.number(port);
                self.sources.insert((port, from), id);
                self.udp.push(Datagrams {
                    id,
                    last: Instant::now(),
                    sent: 0,
                    received: 0,
                    peer: Peer::Program(port, from),
                });
                id
            }
            None => {
                self.totals.dropped += 1;
                return;
            }
        };
        if let Some(flow) = self.udp.iter_mut().find(|f| f.id == id) {
            flow.last = Instant::now();
            flow.sent += len as u64;
        }
        scratch.udp[..PREFIX].copy_from_slice(&id.to_be_bytes());
        queue(engine, self.conn, DATAGRAMS, &scratch.udp[..PREFIX + len]);
    }
    /// Where the guest reads the next datagram into, before `forward`.
    pub fn room(scratch: &mut Scratch) -> &mut [u8] {
        &mut scratch.udp[PREFIX..]
    }

    /// Ready once a local socket has something for `pump`.
    pub fn poll(&mut self, cx: &mut Context<'_>) -> bool {
        let mut any = false;
        for f in &mut self.flows {
            if let Stream::Connecting(connect) = &mut f.stream {
                match connect.as_mut().poll(cx) {
                    Poll::Ready(Ok(stream)) => f.stream = Stream::Open(stream),
                    Poll::Ready(Err(_)) => f.fail(),
                    Poll::Pending => continue,
                }
                any = true;
            }
            let Stream::Open(stream) = &f.stream else {
                continue;
            };
            if !f.read_done && f.held.is_none() && f.credit > 0 {
                f.readable |= stream.poll_read_ready(cx).is_ready();
                any |= f.readable;
            }
            if f.waiting_out() {
                f.writable |= stream.poll_write_ready(cx).is_ready();
                any |= f.writable;
            }
            any |= f.over();
        }
        for f in &mut self.udp {
            if let Peer::Service { socket, readable } = &mut f.peer {
                *readable |= socket.poll_recv_ready(cx).is_ready();
                any |= *readable;
            }
        }
        any
    }

    /// Move what can be moved. The caller flushes the engine.
    pub fn pump(
        &mut self,
        engine: &mut AsyncSocket,
        scratch: &mut Scratch,
    ) -> Result<(), Violation> {
        let conn = self.conn;
        while let Some((channel, message)) = self.waiting.front() {
            if !queue(engine, conn, *channel, message) {
                break;
            }
            self.waiting.pop_front();
        }
        self.turn = self.turn.wrapping_add(1);
        let count = self.flows.len();
        for i in 0..count {
            let f = &mut self.flows[(self.turn + i) % count];
            if std::mem::take(&mut f.writable) {
                f.drain();
            }
            if f.held
                .as_ref()
                .is_some_and(|m| queue(engine, conn, wire::lane(f.id), m))
            {
                f.held = None;
            }
            if std::mem::take(&mut f.readable) {
                read_tcp(engine, conn, f, &mut scratch.tcp);
            }
        }
        let mut i = 0;
        while i < self.flows.len() {
            let f = &mut self.flows[i];
            if f.ungranted >= WINDOW / 4 && !f.broken {
                let message = wire::credit(f.id, f.ungranted as u32);
                f.ungranted = 0;
                self.say(CONTROL, &message)?;
                // The next turn sends it.
                if let Some((channel, message)) = self.waiting.front()
                    && queue(engine, conn, *channel, message)
                {
                    self.waiting.pop_front();
                }
            }
            if !self.flows[i].over() {
                i += 1;
                continue;
            }
            let f = self.flows.swap_remove(i);
            self.totals.sent += f.sent;
            self.totals.received += f.received;
            if f.broken {
                if f.tell {
                    let (lane, message) = (wire::lane(f.id), wire::reset(f.id));
                    if !queue(engine, conn, lane, &message) {
                        self.say(lane, &message)?;
                    }
                }
                f.abort();
            }
        }
        for f in &mut self.udp {
            let Peer::Service { socket, readable } = &mut f.peer else {
                continue;
            };
            if !std::mem::take(readable) {
                continue;
            }
            for _ in 0..TURN_DATAGRAMS {
                match socket.try_recv(&mut scratch.udp[PREFIX..]) {
                    Ok(n) => {
                        scratch.udp[..PREFIX].copy_from_slice(&f.id.to_be_bytes());
                        queue(engine, conn, DATAGRAMS, &scratch.udp[..PREFIX + n]);
                        f.last = Instant::now();
                        f.sent += n as u64;
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    // Such as the answer of a port where nothing listens yet.
                    Err(_) => {}
                }
            }
        }
        Ok(())
    }

    pub fn has_datagram_flows(&self) -> bool {
        !self.udp.is_empty()
    }
    /// Forget source addresses that were silent for this long.
    pub fn expire(&mut self, idle: Duration) {
        let now = Instant::now();
        let (sources, totals) = (&mut self.sources, &mut self.totals);
        self.udp.retain(|f| {
            let keep = now.duration_since(f.last) < idle;
            if !keep {
                totals.sent += f.sent;
                totals.received += f.received;
            }
            if let Peer::Program(port, from) = f.peer
                && !keep
            {
                sources.remove(&(port, from));
            }
            keep
        });
    }

    pub fn flow_stats(&self) -> impl Iterator<Item = FlowStats> + '_ {
        let guest = self.guest;
        let tcp = self.flows.iter().map(move |f| FlowStats {
            guest,
            flow: f.id,
            tcp: true,
            sent: f.sent,
            received: f.received,
        });
        let udp = self.udp.iter().map(move |f| FlowStats {
            guest,
            flow: f.id,
            tcp: false,
            sent: f.sent,
            received: f.received,
        });
        tcp.chain(udp)
    }
    /// What all flows of this session have carried.
    pub fn count(&self) -> Totals {
        let mut all = self.totals;
        for f in self.flow_stats() {
            all.sent += f.sent;
            all.received += f.received;
        }
        all
    }
}
impl Drop for Mux {
    fn drop(&mut self) {
        self.flows.drain(..).for_each(Flow::abort);
    }
}

fn read_tcp(engine: &mut AsyncSocket, conn: ConnId, f: &mut Flow, buffer: &mut [u8]) {
    let Stream::Open(stream) = &f.stream else {
        return;
    };
    let lane = wire::lane(f.id);
    for _ in 0..TURN_CHUNKS {
        if f.read_done || f.held.is_some() || f.credit == 0 {
            break;
        }
        let room = f.credit.min(CHUNK);
        let message = match stream.try_read(&mut buffer[HEADER..HEADER + room]) {
            Ok(0) => {
                f.read_done = true;
                buffer[..HEADER].copy_from_slice(&wire::fin(f.id));
                &buffer[..HEADER]
            }
            Ok(n) => {
                f.credit -= n;
                f.sent += n as u64;
                buffer[..HEADER].copy_from_slice(&wire::data(f.id));
                &buffer[..HEADER + n]
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(_) => return f.fail(),
        };
        if !queue(engine, conn, lane, message) {
            f.held = Some(message.to_vec());
        }
    }
}

/// A socket of one source address, to the service only, which gets the first datagram. That
/// is sent before tokio has the socket: it takes a new one for busy until told otherwise.
fn connected(to: SocketAddr, first: &[u8]) -> io::Result<UdpSocket> {
    let local: SocketAddr = match to {
        SocketAddr::V4(to) if to.ip().is_loopback() => ([127, 0, 0, 1], 0).into(),
        SocketAddr::V4(_) => ([0; 4], 0).into(),
        SocketAddr::V6(to) if to.ip().is_loopback() => (std::net::Ipv6Addr::LOCALHOST, 0).into(),
        SocketAddr::V6(_) => (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let socket = std::net::UdpSocket::bind(local)?;
    socket.connect(to)?;
    socket.set_nonblocking(true)?;
    socket.send(first)?;
    UdpSocket::from_std(socket)
}
