//! The task that moves packets between the socket, the sessions and the device.
use crate::{
    Command, Counters, Event, HostSettings, Member, Network, Options, Route, Status,
    device::{BATCH, Device, Packets},
    invite::{self, Invite},
    path::{self, Path, Probe, member_of, stand_in},
    pins::Pins,
    reach::{Look, PortNews, Seen},
    registry::{self, Decision, Registry, hex, unhex, write_private},
    saved::Joined,
    several::{Claim, Subnets},
    switch::{self, MTU, Outbound, Switch},
    wire::{self, Message, Refusal, tidy},
};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, ErrorKind},
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};
use velark_native::{
    ChannelConfig, Config, ConnId, Endpoint, Event as Wired, Identity, MAX_DATAGRAM, PublicKey,
    Sent,
};
use velark_sys::FineTimer;

const CONTROL: u8 = 1;
const DATA: u8 = 2;
const TICK: Duration = Duration::from_millis(50);
const IDLE: Duration = Duration::from_secs(8);
const KEEPALIVE: Duration = Duration::from_secs(1);
const REDIAL: Duration = Duration::from_secs(1);
/// How long a stranger has to say what it wants.
const SPEAK: Duration = Duration::from_secs(10);
/// How long a removed member's session stays, so that it hears why.
const FAREWELL: Duration = Duration::from_millis(500);
const MOST_PENDING: usize = 16;
/// How long to try to reach a host before giving up on joining.
const REACH: Duration = Duration::from_secs(20);
/// The same where the host may first have to be given a code.
const REACH_DOOR: Duration = Duration::from_secs(10 * 60);
/// How often and how long the host sends to who is at the door.
const KNOCK_EVERY: Duration = Duration::from_millis(250);
const KNOCKING: Duration = Duration::from_secs(120);
/// And to friends of earlier times after a restart.
const RETURNING: Duration = Duration::from_secs(5 * 60);
const MOST_KNOCKING: usize = 32;
/// How long a member waits for the host to take note that it leaves.
const LEAVING: Duration = Duration::from_secs(5);

fn config(identity: Identity, host: bool) -> Config {
    let channels = vec![
        ChannelConfig::reliable(CONTROL)
            .priority(0)
            .max_message(wire::LONGEST)
            .window(512)
            .queue_bytes(256 * 1024),
        // What the programs send is theirs to repair. Old packets are of no use to them.
        ChannelConfig::unordered(DATA)
            .max_message(MTU)
            .queue_bytes(1 << 20)
            .max_age(Duration::from_millis(250))
            .repair(false),
    ];
    let mut config = Config::new(identity, channels);
    config.idle_timeout = IDLE;
    config.keepalive = Some(KEEPALIVE);
    config.max_sessions = 1024;
    if host {
        config.max_strangers = 32;
        config.max_strangers_per_host = 16;
    }
    config
}

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| io::Error::other("no random numbers from the system"))?;
    Ok(bytes)
}

/// The key of this computer, kept in the state directory if there is one.
fn identity(state: Option<&std::path::Path>) -> io::Result<Identity> {
    let Some(state) = state else {
        return Ok(Identity::from_private(random()?));
    };
    std::fs::create_dir_all(state)?;
    let file = state.join("key");
    match std::fs::read_to_string(&file) {
        Ok(text) => {
            let key = unhex(text.trim()).and_then(|k| k.try_into().ok());
            let damaged = || io::Error::new(ErrorKind::InvalidData, "the key file is damaged");
            Ok(Identity::from_private(key.ok_or_else(damaged)?))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let private = random()?;
            write_private(&file, hex(&private).as_bytes())?;
            Ok(Identity::from_private(private))
        }
        Err(e) => Err(e),
    }
}

/// Addresses of this computer, as the system would pick them to reach a few places. Sends
/// nothing: connecting a UDP socket only looks up the way.
fn own_addresses() -> Vec<Ipv4Addr> {
    let places = [
        "192.0.2.1:9",
        "192.168.0.1:9",
        "192.168.1.1:9",
        "10.0.0.1:9",
        "172.16.0.1:9",
        "224.0.0.251:9",
    ];
    let mut all = Vec::new();
    for place in places {
        let found = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
            s.connect(place)?;
            s.local_addr()
        });
        if let Ok(SocketAddr::V4(a)) = found
            && !a.ip().is_unspecified()
            && !a.ip().is_loopback()
            && !all.contains(a.ip())
        {
            all.push(*a.ip());
        }
    }
    all.truncate(3);
    all
}

/// A /24 in 10.0.0.0/8 that follows from the key and that this computer is not in.
fn choose_subnet(key: &PublicKey, used: &[Ipv4Addr]) -> [u8; 3] {
    let tag = hmac::sign(
        &hmac::Key::new(hmac::HMAC_SHA256, b"velark-lan subnet"),
        key,
    );
    let (pairs, _) = tag.as_ref().as_chunks::<2>();
    let free = |net: &[u8; 3]| !used.iter().any(|a| a.octets()[..3] == net[..]);
    let subnets = pairs.iter().map(|&[a, b]| [10, a, b]);
    subnets.into_iter().find(free).unwrap_or([10, 213, 77])
}

/// Bind, with a port of 0 to the same port as last time if that is free: the router may
/// remember it, and a forwarded port and friends behind a door stay good.
fn bind(
    mut local: SocketAddr,
    state: Option<&std::path::Path>,
) -> io::Result<tokio::net::UdpSocket> {
    let file = state.map(|d| d.join("port"));
    let last = file
        .as_ref()
        .filter(|_| local.port() == 0)
        .and_then(|file| {
            let port = std::fs::read_to_string(file).ok()?;
            port.trim().parse::<u16>().ok()
        });
    let socket = match last {
        Some(port) => {
            local.set_port(port);
            UdpSocket::bind(local).or_else(|_| {
                local.set_port(0);
                UdpSocket::bind(local)
            })?
        }
        None => UdpSocket::bind(local)?,
    };
    if let Some(file) = file {
        write_private(&file, socket.local_addr()?.port().to_string().as_bytes())?;
    }
    // Only throughput depends on it.
    let _ = velark_sys::udp::set_receive_buffer(&socket, 1 << 22);
    socket.set_nonblocking(true)?;
    tokio::net::UdpSocket::from_std(socket)
}

/// The addresses to tell others: those given, and those that the socket is bound to.
fn advertised(options: &Options, port: u16) -> Vec<SocketAddr> {
    let mut all = options.addresses.clone();
    if options.bind.ip().is_unspecified() {
        let own = own_addresses().into_iter();
        all.extend(own.map(|ip| SocketAddr::from((ip, port))));
    } else {
        all.push(SocketAddr::new(options.bind.ip(), port));
    }
    all.truncate(wire::MOST_CANDIDATES);
    all
}

struct Peer {
    key: PublicKey,
    name: String,
    online: bool,
    conn: Option<ConnId>,
    /// Where the session was when last looked, which is where to pass datagrams to.
    at: Option<SocketAddr>,
    candidates: Vec<SocketAddr>,
    /// Between two members, not between host and member.
    path: Option<(hmac::Key, Path)>,
    redial: Instant,
    reported: Route,
    /// Told of by the host since the last joining.
    listed: bool,
}
impl Peer {
    fn new(key: PublicKey, name: String, now: Instant) -> Self {
        Self {
            key,
            name,
            online: true,
            conn: None,
            at: None,
            candidates: Vec::new(),
            path: None,
            redial: now,
            reported: Route::Offline,
            listed: true,
        }
    }
    fn route(&self) -> Route {
        match (&self.path, self.conn) {
            _ if !self.online => Route::Offline,
            (_, None) => Route::Offline,
            (Some((_, path)), _) if path.direct().is_none() => Route::Relayed,
            _ => Route::Direct,
        }
    }
}

struct Stranger {
    key: PublicKey,
    deadline: Instant,
    /// Waiting for the owner of the host to say yes, with what it asked.
    asked: Option<(String, Vec<SocketAddr>)>,
}

struct HostRole {
    registry: Registry,
    file: Option<std::path::PathBuf>,
    master: hmac::Key,
    strangers: HashMap<ConnId, Stranger>,
    closing: Vec<(Instant, ConnId)>,
}
struct MemberRole {
    host: PublicKey,
    addresses: Vec<SocketAddr>,
    password: String,
    /// Tries that have not been answered yet.
    dialing: HashMap<ConnId, SocketAddr>,
    conn: Option<ConnId>,
    redial: Instant,
    welcomed: bool,
    lost: bool,
    /// What to keep in the state directory, and that directory.
    keep: Option<std::path::PathBuf>,
    invite: Invite,
    leaving: bool,
    /// The session on which the host has told us all, so that it knows us.
    known_by: Option<ConnId>,
}
enum Role {
    Host(Box<HostRole>),
    Member(Box<MemberRole>),
}

/// News from tasks beside this one.
enum Inner {
    Port(PortNews),
    /// The STUN servers have been looked up.
    Servers(Vec<SocketAddr>),
}

/// Something from the sessions that needs all of the engine.
enum Note {
    Connected(ConnId, PublicKey),
    Control(ConnId, Message),
    Closed(ConnId),
}

/// What it takes to send a datagram, apart from the sessions.
struct Ways {
    socket: tokio::net::UdpSocket,
    /// Where the host is, for datagrams it has to pass on.
    host: Option<SocketAddr>,
    wrap: Vec<u8>,
    batch: Batch,
}
impl Ways {
    fn raw(&mut self, data: &[u8], to: SocketAddr) {
        self.batch.add(&self.socket, data, to);
    }
    /// Send what [`Ways::raw`] still holds. Called before the engine waits.
    fn flush(&mut self) {
        self.batch.flush(&self.socket);
    }
}

/// What the system does not take is lost, as on any network.
fn send_one(socket: &tokio::net::UdpSocket, data: &[u8], to: SocketAddr) {
    let _ = socket.try_send_to(data, to);
}

/// Datagrams of one size to one place, which Windows takes in one call. Elsewhere each is
/// sent at once: Linux would also join those that arrive, which needs another way of reading.
#[cfg(windows)]
struct Batch {
    system: velark_sys::udp::Batch,
    data: Vec<u8>,
    size: usize,
    to: SocketAddr,
    /// A shorter one was added, which has to be the last.
    ended: bool,
}
#[cfg(windows)]
impl Batch {
    /// The most bytes and datagrams in one call, well within what Windows takes.
    const BYTES: usize = 60_000;
    const DATAGRAMS: usize = 48;

    fn new(socket: &tokio::net::UdpSocket) -> Self {
        Self {
            system: velark_sys::udp::Batch::new(socket),
            data: Vec::with_capacity(Self::BYTES),
            size: 0,
            to: SocketAddr::from(([0; 4], 0)),
            ended: false,
        }
    }
    fn add(&mut self, socket: &tokio::net::UdpSocket, data: &[u8], to: SocketAddr) {
        if self.system.segments() < 2 || data.is_empty() {
            send_one(socket, data, to);
            return;
        }
        let most = Self::DATAGRAMS.min(self.system.segments());
        let fits = to == self.to
            && !self.ended
            && data.len() <= self.size
            && self.data.len() + data.len() <= Self::BYTES
            && self.data.len() < most * self.size;
        if !fits {
            self.flush(socket);
            self.size = data.len();
            self.to = to;
        }
        self.ended = data.len() < self.size;
        self.data.extend_from_slice(data);
    }
    fn flush(&mut self, socket: &tokio::net::UdpSocket) {
        if self.data.is_empty() {
            return;
        }
        if self.data.len() <= self.size {
            send_one(socket, &self.data, self.to);
        } else {
            let _ = self.system.send(socket, &self.data, self.size, self.to);
        }
        self.data.clear();
        self.ended = false;
    }
}

#[cfg(not(windows))]
struct Batch;
#[cfg(not(windows))]
impl Batch {
    fn new(_: &tokio::net::UdpSocket) -> Self {
        Self
    }
    fn add(&mut self, socket: &tokio::net::UdpSocket, data: &[u8], to: SocketAddr) {
        send_one(socket, data, to);
    }
    fn flush(&mut self, _: &tokio::net::UdpSocket) {}
}

struct Engine {
    ways: Ways,
    endpoint: Endpoint,
    role: Role,
    name: String,
    network: String,
    me: u8,
    subnet: [u8; 3],
    hub: bool,
    peers: BTreeMap<u8, Peer>,
    subnets: Subnets,
    /// Our /24, kept from the other networks of this program.
    claim: Option<Claim>,
    pins: Pins,
    /// What the host said of members whose keys are not the ones we know.
    distrusted: BTreeMap<u8, wire::Member>,
    conns: HashMap<ConnId, u8>,
    /// Real addresses of members, to know whose datagram one is.
    by_address: HashMap<SocketAddr, u8>,
    switch: Option<Switch>,
    device: Option<Arc<dyn Device>>,
    delivered: Packets,
    advertised: Vec<SocketAddr>,
    /// The addresses that need no router's help, and the one that the router forwards.
    local: Vec<SocketAddr>,
    forwarded: Option<SocketAddr>,
    look: Option<Look>,
    /// Who the host sends to so that the way in opens, and until when.
    knocking: Vec<(SocketAddr, Instant)>,
    knocked: Instant,
    inner: Option<mpsc::Receiver<Inner>>,
    /// To tell the task that forwards the port to take the forward away.
    unmap: Option<(oneshot::Sender<()>, tokio::task::JoinHandle<()>)>,
    /// Bound to more than this computer's loopback, as anything but a test is.
    real: bool,
    direct: bool,
    cut: bool,
    /// Of a hundred datagrams to members, how many to lose, and what decides which.
    lose: (u8, u32),
    online: bool,
    counters: Counters,
    events: mpsc::Sender<Event>,
    status: Arc<Mutex<Status>>,
    joined: Option<oneshot::Sender<io::Result<Ipv4Addr>>>,
    /// Set to end the task.
    done: bool,
    /// Who waits for the goodbyes to have been sent, and what to tell.
    finished: Option<(oneshot::Sender<bool>, bool)>,
    /// Who waits for the host to hear that we leave, and until when.
    leaver: Option<(oneshot::Sender<bool>, Instant)>,
    tx: Box<[u8; MAX_DATAGRAM]>,
    started: Instant,
}

pub(crate) async fn create(options: Options, settings: HostSettings) -> io::Result<Network> {
    let identity = identity(options.state.as_deref())?;
    let key = identity.public();
    let file = options.state.as_deref().map(|d| d.join("network"));
    let registry = match &file {
        Some(file) => Registry::load(file)?,
        None => None,
    };
    let registry = match registry {
        Some(registry) => registry,
        None => {
            let password = match settings.password {
                Some(password) => password,
                None => invite::base32(&random::<8>()?),
            };
            if password.len() > invite::MOST_PASSWORD {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "the password is too long",
                ));
            }
            let subnet = settings.subnet.unwrap_or_else(|| {
                let mut used = if options.bind.ip().is_loopback() {
                    Vec::new()
                } else {
                    own_addresses()
                };
                let taken = options.subnets.taken().into_iter();
                used.extend(taken.map(|[a, b, c]| Ipv4Addr::new(a, b, c, 1)));
                choose_subnet(&key, &used)
            });
            // Before anything is written down.
            drop(options.subnets.claim(subnet)?);
            let mut registry = Registry::new(&settings.network, password, subnet);
            registry.approve = settings.approve;
            registry.hub = settings.hub;
            if let Some(file) = &file {
                registry.save(file)?;
            }
            registry
        }
    };
    let master = hmac::Key::new(hmac::HMAC_SHA256, identity.private());
    let master = hmac::sign(&master, b"velark-lan probe");
    let master = hmac::Key::new(hmac::HMAC_SHA256, master.as_ref());
    let mut registry = registry;
    registry.host = tidy(&options.name);
    let mut config = config(identity, true);
    for record in registry.members.values() {
        config = config.allow(record.key);
    }
    let socket = bind(options.bind, options.state.as_deref())?;
    let port = socket.local_addr()?.port();
    let now = Instant::now();
    let subnet = registry.subnet;
    let hub = registry.hub;
    let network = registry.network.clone();
    let mut peers = BTreeMap::new();
    for (&id, record) in &registry.members {
        let mut peer = Peer::new(record.key, record.name.clone(), now);
        peer.online = false;
        peers.insert(id, peer);
    }
    let role = Role::Host(Box::new(HostRole {
        registry,
        file,
        master,
        strangers: HashMap::new(),
        closing: Vec::new(),
    }));
    let (mut engine, mut net, commands) = Engine::new(config, socket, role, &options)?;
    engine.network = network;
    if let Role::Host(host) = &engine.role {
        engine.online = host.registry.online;
    }
    engine.claim = Some(options.subnets.claim(subnet)?);
    engine.subnet = subnet;
    engine.hub = hub;
    engine.peers = peers;
    let address = engine.address(0);
    let mut switch = Switch::new(address, now);
    for &id in engine.peers.keys() {
        let [a, b, c] = subnet;
        switch.set_member(u16::from(id), Ipv4Addr::new(a, b, c, id + 1), now);
    }
    engine.switch = Some(switch);
    if engine.look.is_some()
        && let Role::Host(host) = &engine.role
    {
        let friends = host.registry.seen.values().take(MOST_KNOCKING);
        engine.knocking = friends.map(|&at| (at, now + RETURNING)).collect();
    }
    engine.start(&options, port);
    engine.publish();
    net.address = address;
    net.port = port;
    tokio::spawn(engine.run(commands));
    Ok(net)
}

pub(crate) async fn join(
    options: Options,
    invite: &Invite,
    password: Option<&str>,
) -> io::Result<Network> {
    let identity = identity(options.state.as_deref())?;
    if identity.public() == invite.key {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "this invite is your own",
        ));
    }
    let config = config(identity, false);
    let socket = bind(options.bind, options.state.as_deref())?;
    let port = socket.local_addr()?.port();
    let password = password.unwrap_or(&invite.password).to_owned();
    let role = Role::Member(Box::new(member_role(
        invite,
        password,
        options.state.clone(),
    )));
    let (mut engine, mut net, commands) = Engine::new(config, socket, role, &options)?;
    let (joined, answer) = oneshot::channel();
    engine.joined = Some(joined);
    engine.pins = pins(&options, &invite.key)?;
    engine.start(&options, port);
    tokio::spawn(engine.run(commands));
    let dropped = || io::Error::other("the network task ended");
    net.address = answer.await.map_err(|_| dropped())??;
    net.port = port;
    Ok(net)
}

/// The keys that names of the network of `host` had.
fn pins(options: &Options, host: &PublicKey) -> io::Result<Pins> {
    let file = options.state.as_ref();
    Pins::load(file.map(|d| d.join(format!("known-{}", hex(&host[..8])))))
}

fn member_role(invite: &Invite, password: String, keep: Option<std::path::PathBuf>) -> MemberRole {
    MemberRole {
        host: invite.key,
        addresses: invite.addresses.clone(),
        password,
        dialing: HashMap::new(),
        conn: None,
        redial: Instant::now(),
        welcomed: false,
        lost: false,
        keep,
        invite: invite.clone(),
        leaving: false,
        known_by: None,
    }
}

pub(crate) async fn resume(mut options: Options) -> io::Result<Network> {
    let nothing = || io::Error::new(ErrorKind::NotFound, "no network is kept there");
    let state = options.state.clone().ok_or_else(nothing)?;
    if state.join("network").exists() {
        return create(options, HostSettings::default()).await;
    }
    let joined = Joined::load(&state)?.ok_or_else(nothing)?;
    if options.name.is_empty() {
        options.name = joined.name.clone();
    }
    let identity = identity(Some(&state))?;
    let config = config(identity, false);
    let socket = bind(options.bind, Some(&state))?;
    let port = socket.local_addr()?.port();
    let mut member = member_role(&joined.invite, joined.password.clone(), Some(state));
    member.welcomed = true;
    member.leaving = joined.leaving;
    let (mut engine, mut net, commands) =
        Engine::new(config, socket, Role::Member(Box::new(member)), &options)?;
    engine.pins = pins(&options, &joined.invite.key)?;
    engine.me = joined.id;
    engine.claim = Some(options.subnets.claim(joined.subnet)?);
    engine.subnet = joined.subnet;
    engine.network = joined.network;
    engine.online = joined.online;
    let address = engine.address(joined.id);
    engine.switch = Some(Switch::new(address, Instant::now()));
    engine.start(&options, port);
    engine.publish();
    net.address = address;
    net.port = port;
    tokio::spawn(engine.run(commands));
    Ok(net)
}

impl Engine {
    fn new(
        config: Config,
        socket: tokio::net::UdpSocket,
        role: Role,
        options: &Options,
    ) -> io::Result<(Self, Network, mpsc::Receiver<Command>)> {
        let now = Instant::now();
        let port = socket.local_addr()?.port();
        let endpoint =
            Endpoint::new(now, config).map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
        let (commands, command_queue) = mpsc::channel(256);
        let (events, event_queue) = match &options.events {
            Some(events) => (events.clone(), mpsc::channel(1).1),
            None => mpsc::channel(256),
        };
        let status = Arc::new(Mutex::new(Status::default()));
        let engine = Self {
            ways: Ways {
                batch: Batch::new(&socket),
                socket,
                host: None,
                wrap: Vec::with_capacity(2048),
            },
            endpoint,
            role,
            name: tidy(&options.name),
            network: String::new(),
            me: 0,
            subnet: [0; 3],
            hub: false,
            peers: BTreeMap::new(),
            subnets: options.subnets.clone(),
            claim: None,
            pins: Pins::default(),
            distrusted: BTreeMap::new(),
            conns: HashMap::new(),
            by_address: HashMap::new(),
            switch: None,
            device: None,
            delivered: Packets::default(),
            advertised: advertised(options, port),
            local: advertised(options, port),
            forwarded: None,
            look: None,
            knocking: Vec::new(),
            knocked: now,
            inner: None,
            unmap: None,
            real: !options.bind.ip().is_loopback(),
            direct: options.direct,
            cut: false,
            lose: (0, 0x9e37_79b9),
            online: true,
            counters: Counters::default(),
            events,
            status: status.clone(),
            joined: None,
            done: false,
            finished: None,
            leaver: None,
            tx: Box::new([0; MAX_DATAGRAM]),
            started: now,
        };
        let net = Network {
            commands,
            events: Some(event_queue),
            status,
            address: Ipv4Addr::UNSPECIFIED,
            port: 0,
        };
        Ok((engine, net, command_queue))
    }

    /// Set off what runs beside the engine. Needs the runtime.
    fn start(&mut self, options: &Options, port: u16) {
        let (news, inner) = mpsc::channel(16);
        self.inner = Some(inner);
        if let Some(mapper) = &options.map_port {
            let (stop, stopped) = oneshot::channel();
            let (told, mut hear) = mpsc::channel(16);
            let run = mapper.run(port, told, stopped);
            let news = news.clone();
            let task = tokio::spawn(async move {
                let pass = async {
                    while let Some(told) = hear.recv().await {
                        let _ = news.send(Inner::Port(told)).await;
                    }
                };
                tokio::join!(run, pass);
            });
            self.unmap = Some((stop, task));
        }
        if let Some(servers) = &options.door
            && let Ok(number) = random()
        {
            self.look = Some(Look::new(number, Instant::now()));
            let servers = servers.clone();
            tokio::spawn(async move {
                let mut found = Vec::new();
                for name in servers {
                    let looked = tokio::time::timeout(IDLE, tokio::net::lookup_host(name));
                    if let Ok(Ok(mut all)) = looked.await
                        && let Some(at) = all.find(SocketAddr::is_ipv4)
                    {
                        found.push(at);
                    }
                }
                let _ = news.send(Inner::Servers(found)).await;
            });
        }
    }

    /// What others are told has changed, or may have.
    fn readdress(&mut self) {
        let public = self.look.as_ref().and_then(|l| l.public);
        let mut all: Vec<SocketAddr> = self.forwarded.into_iter().chain(public).collect();
        all.extend(&self.local);
        let mut seen = Vec::new();
        all.retain(|a| {
            !seen.contains(a) && {
                seen.push(*a);
                true
            }
        });
        all.truncate(wire::MOST_CANDIDATES);
        if all == self.advertised {
            return;
        }
        self.advertised = all;
        if let Role::Member(m) = &self.role
            && m.welcomed
            && let Some(conn) = m.conn
        {
            let join = Message::Join {
                password: m.password.clone(),
                name: self.name.clone(),
                candidates: self.advertised.clone(),
            };
            self.control(conn, &join);
        }
    }

    fn heard(&mut self, inner: Inner) {
        match inner {
            Inner::Port(PortNews::Open(at)) => {
                self.forwarded = Some(at);
                self.event(Event::PortOpen(at));
                self.readdress();
            }
            Inner::Port(PortNews::Failed(why)) => self.event(Event::PortFailed(why)),
            Inner::Servers(servers) => {
                if let Some(look) = &mut self.look {
                    look.servers = servers;
                }
            }
        }
    }

    fn stun(&mut self, data: &[u8], from: SocketAddr) {
        let real = self.real;
        let usable = |at: SocketAddr| match at {
            // Anything does on loopback, where only tests are.
            SocketAddr::V4(at) => !real || velark_portmap::is_public(*at.ip()),
            SocketAddr::V6(_) => false,
        };
        let seen = self.look.as_mut().and_then(|l| l.heard(data, from, usable));
        match seen {
            Some(Seen::Shifting) => self.event(Event::DoorUseless),
            Some(Seen::Public(at)) => {
                self.event(Event::Public(at));
                if matches!(&self.role, Role::Member(m) if !m.welcomed) {
                    self.event(Event::Code(invite::code(at)));
                }
                self.readdress();
            }
            None => {}
        }
    }

    fn address(&self, id: u8) -> Ipv4Addr {
        let [a, b, c] = self.subnet;
        Ipv4Addr::new(a, b, c, id.saturating_add(1))
    }
    /// Write down what it takes to be a member again.
    fn keep(&self) {
        let Role::Member(m) = &self.role else { return };
        let Some(state) = m.keep.as_ref().filter(|_| m.welcomed) else {
            return;
        };
        let joined = Joined {
            invite: m.invite.clone(),
            password: m.password.clone(),
            online: self.online,
            leaving: m.leaving,
            id: self.me,
            subnet: self.subnet,
            network: self.network.clone(),
            name: self.name.clone(),
        };
        if let Err(e) = joined.save(state) {
            eprintln!("could not keep the network: {e}");
        }
    }
    /// We are in the network no longer, so keep nothing of it.
    fn gone(&mut self) {
        if let Role::Member(m) = &self.role
            && let Some(state) = &m.keep
        {
            Joined::delete(state);
        }
        if let Some((leaver, _)) = self.leaver.take() {
            self.finished = Some((leaver, true));
        }
        self.done = true;
    }

    fn event(&self, event: Event) {
        let _ = self.events.try_send(event);
    }

    async fn run(mut self, mut commands: mpsc::Receiver<Command>) {
        // Sessions need timers finer than the usual tick of Windows.
        let _timer = FineTimer::request();
        let (full, mut from_device) = mpsc::channel::<Packets>(4);
        let (recycle, spent) = std::sync::mpsc::channel::<Packets>();
        let mut reader = Some((full, spent));
        let mut inner = self.inner.take().unwrap_or_else(|| mpsc::channel(1).1);
        let mut rx = vec![0; MAX_DATAGRAM + 1];
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let timer = tokio::time::sleep(TICK);
        tokio::pin!(timer);
        self.tick(Instant::now());
        self.flush(Instant::now());
        self.ways.flush();
        while !self.done {
            let due = self.endpoint.next_timeout();
            if let Some(due) = due {
                timer.as_mut().reset(due.into());
            }
            tokio::select! {
                readable = self.ways.socket.readable() => {
                    if readable.is_ok() {
                        self.receive(&mut rx);
                    }
                }
                Some(packets) = from_device.recv() => {
                    self.outbound(packets, &recycle);
                }
                command = commands.recv() => match command {
                    Some(Command::Attach(device)) => {
                        if let Some((full, spent)) = reader.take() {
                            self.device = Some(device.clone());
                            std::thread::spawn(move || read_device(&*device, &full, &spent));
                        }
                    }
                    Some(command) => self.command(command),
                    // Nobody holds the network any more.
                    None => self.done = true,
                },
                Some(news) = inner.recv() => self.heard(news),
                _ = tick.tick() => self.tick(Instant::now()),
                () = &mut timer, if due.is_some() => {
                    let mut notes = Vec::new();
                    self.endpoint.on_timeout(Instant::now(), |e| note(e, &mut notes));
                    self.attend(notes);
                }
            }
            self.flush(Instant::now());
            self.ways.flush();
            self.deliver();
        }
        // Say goodbye, so that nobody has to wait for silence.
        let open: Vec<ConnId> = self.conns.keys().copied().collect();
        for conn in open {
            self.endpoint.close(conn, 0);
        }
        if let Role::Member(m) = &self.role
            && let Some(conn) = m.conn
        {
            self.endpoint.close(conn, 0);
        }
        self.flush(Instant::now());
        self.ways.flush();
        if let Some((stop, task)) = self.unmap.take() {
            let _ = stop.send(());
            // A router that does not answer must not keep the program from ending.
            let _ = tokio::time::timeout(IDLE, task).await;
        }
        // Free before anybody hears that we are done.
        self.claim = None;
        if let Some((finished, told)) = self.finished.take() {
            let _ = finished.send(told);
        }
    }

    /// Send the datagram of `n` bytes in `tx` to `to`, which may stand for a member.
    fn put(&mut self, n: usize, to: SocketAddr) {
        if self.lose.0 > 0 {
            let (percent, mut state) = self.lose;
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            self.lose.1 = state;
            if state % 100 < u32::from(percent) {
                return;
            }
        }
        let data = &self.tx[..n];
        let Some(id) = member_of(to) else {
            self.ways.raw(data, to);
            return;
        };
        let direct = self
            .peers
            .get(&id)
            .and_then(|p| p.path.as_ref()?.1.direct());
        match direct {
            Some(to) if !self.cut => self.ways.raw(data, to),
            _ => {
                if let Some(host) = self.ways.host {
                    let mut wrap = std::mem::take(&mut self.ways.wrap);
                    wrap.clear();
                    wrap.extend([path::RELAY, id]);
                    wrap.extend_from_slice(data);
                    self.ways.raw(&wrap, host);
                    self.ways.wrap = wrap;
                }
            }
        }
    }
    fn flush(&mut self, now: Instant) {
        while let Some((n, to)) = self.endpoint.poll_transmit(now, &mut self.tx) {
            self.put(n, to);
        }
    }
    fn deliver(&mut self) {
        if self.delivered.is_empty() {
            return;
        }
        if let Some(device) = &self.device {
            device.write(&self.delivered);
        }
        self.delivered.clear();
    }

    fn receive(&mut self, rx: &mut [u8]) {
        // Not for ever, so that the device and the timers get their turn.
        for _ in 0..BATCH * 2 {
            match self.ways.socket.try_recv_from(rx) {
                Ok((n, from)) => self.datagram(&mut rx[..n], from),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                // Windows reports here that an earlier datagram did not arrive.
                Err(_) => {}
            }
        }
    }

    fn datagram(&mut self, data: &mut [u8], from: SocketAddr) {
        // Their answers look like the start of a session, so who sent them decides.
        if self
            .look
            .as_ref()
            .is_some_and(|l| l.servers.contains(&from))
        {
            self.stun(data, from);
            return;
        }
        match data.first() {
            Some(&path::PROBE) => self.probe(data, from),
            Some(&path::RELAY) => self.pass_on(data, from),
            Some(&path::RELAYED) => {
                if self.ways.host == Some(from) && data.len() > 2 {
                    let id = data[1];
                    if self.peers.get(&id).is_some_and(|p| p.path.is_some()) {
                        self.session_datagram(&mut data[2..], stand_in(id));
                    }
                }
            }
            Some(_) => {
                let from = match &self.role {
                    Role::Host(_) => from,
                    Role::Member(m) => {
                        match self.by_address.get(&from) {
                            Some(&id) if !self.cut => stand_in(id),
                            Some(_) => return,
                            // Only the host is heard from without a probe before.
                            None if self.ways.host == Some(from) || m.addresses.contains(&from) => {
                                from
                            }
                            None => return,
                        }
                    }
                };
                self.session_datagram(data, from);
            }
            None => {}
        }
    }

    fn session_datagram(&mut self, data: &mut [u8], from: SocketAddr) {
        let now = Instant::now();
        let mut notes = Vec::new();
        let Self {
            endpoint,
            conns,
            switch,
            delivered,
            counters,
            tx,
            online,
            ..
        } = self;
        let reply = endpoint.receive(now, from, data, tx, |event| match event {
            Wired::Message {
                conn,
                channel: DATA,
                payload,
            } => {
                let (Some(&id), Some(switch), true) = (conns.get(&conn), switch.as_mut(), *online)
                else {
                    return;
                };
                delivered.push(payload);
                match switch.inbound(u16::from(id), delivered.last_mut(), now) {
                    Ok(()) => counters.received += 1,
                    Err(why) => {
                        delivered.pop();
                        count(counters, why);
                    }
                }
            }
            event => note(event, &mut notes),
        });
        if let Some(n) = reply {
            self.put(n, from);
        }
        self.attend(notes);
        if self.delivered.len() >= BATCH {
            self.deliver();
        }
    }

    /// As the host: hand a datagram of one member to another. It is sealed between the two.
    fn pass_on(&mut self, data: &mut [u8], from: SocketAddr) {
        if !matches!(self.role, Role::Host(_)) || self.hub || data.len() < 3 {
            return;
        }
        // Only from where a member's own session is, so that strangers cannot use us.
        let Some(&sender) = self.by_address.get(&from) else {
            return;
        };
        let Some(to) = self.peers.get(&data[1]).and_then(|p| p.at) else {
            return;
        };
        data[0] = path::RELAYED;
        data[1] = sender;
        self.ways.raw(data, to);
        self.counters.relayed += 1;
    }

    fn probe(&mut self, data: &[u8], from: SocketAddr) {
        if self.cut || !self.direct {
            return;
        }
        let me = self.me;
        let Some(sender) = path::probe_sender(data) else {
            return;
        };
        let Some((key, way)) = self.peers.get_mut(&sender).and_then(|p| p.path.as_mut()) else {
            return;
        };
        let Some(probe) = path::read_probe(key, data, me) else {
            return;
        };
        let now = Instant::now();
        if probe.pong {
            way.answered(probe.number, from, now);
        } else {
            let pong = Probe {
                pong: true,
                from: me,
                number: probe.number,
            };
            self.ways.raw(&path::write_probe(key, &pong, sender), from);
            // It may be seen from a port that nobody announced.
            way.add(from);
        }
        // Somebody who forges where a probe comes from must not take the host's place.
        let host = match &self.role {
            Role::Member(m) => self.ways.host == Some(from) || m.addresses.contains(&from),
            Role::Host(_) => false,
        };
        if !host && self.by_address.len() < 4096 {
            self.by_address.insert(from, sender);
        }
    }

    fn outbound(&mut self, mut packets: Packets, recycle: &std::sync::mpsc::Sender<Packets>) {
        let now = Instant::now();
        for i in 0..packets.len() {
            let Some(switch) = self.switch.as_mut().filter(|_| self.online) else {
                break;
            };
            let packet = packets.get_mut(i);
            match switch.outbound(packet, now) {
                Ok(Outbound::One(id)) => self.send_data(now, id as u8, packet),
                Ok(Outbound::All) => {
                    let ids: Vec<u8> = self.peers.keys().copied().collect();
                    for id in ids {
                        self.send_data(now, id, packet);
                    }
                }
                Err(why) => count(&mut self.counters, why),
            }
        }
        packets.clear();
        let _ = recycle.send(packets);
    }

    fn send_data(&mut self, now: Instant, id: u8, packet: &[u8]) {
        let Some(conn) = self.peers.get(&id).and_then(|p| p.conn) else {
            self.counters.unsent += 1;
            return;
        };
        match self.endpoint.send(now, conn, DATA, packet, &mut self.tx) {
            Ok((sent, to)) => {
                self.counters.sent += 1;
                if let Sent::Datagram(n) = sent {
                    self.put(n, to);
                }
            }
            Err(_) => self.counters.unsent += 1,
        }
    }

    fn control(&mut self, conn: ConnId, message: &Message) {
        // Full only if the peer stopped reading, and then it times out.
        let _ = self.send_control(conn, message);
    }
    fn send_control(&mut self, conn: ConnId, message: &Message) -> bool {
        let now = Instant::now();
        let bytes = message.to_bytes();
        match self.endpoint.send(now, conn, CONTROL, &bytes, &mut self.tx) {
            Ok((Sent::Datagram(n), to)) => {
                self.put(n, to);
                true
            }
            Ok(_) => true,
            Err(_) => false,
        }
    }

    fn attend(&mut self, notes: Vec<Note>) {
        for note in notes {
            match note {
                Note::Connected(conn, key) => self.connected(conn, key),
                Note::Closed(conn) => self.closed(conn),
                Note::Control(conn, message) => match self.role {
                    Role::Host(_) => self.asked(conn, message),
                    Role::Member(_) => self.told(conn, message),
                },
            }
        }
    }

    fn connected(&mut self, conn: ConnId, key: PublicKey) {
        let now = Instant::now();
        match &mut self.role {
            Role::Host(host) => {
                let stranger = Stranger {
                    key,
                    deadline: now + SPEAK,
                    asked: None,
                };
                host.strangers.insert(conn, stranger);
            }
            Role::Member(m) if key == m.host => {
                // The first address to answer wins.
                m.dialing.remove(&conn);
                if m.conn.is_some() {
                    self.endpoint.close(conn, 0);
                    return;
                }
                m.conn = Some(conn);
                self.ways.host = self.endpoint.address(conn);
                let join = Message::Join {
                    password: m.password.clone(),
                    name: self.name.clone(),
                    candidates: self.advertised.clone(),
                };
                for other in m.dialing.drain() {
                    self.endpoint.close(other.0, 0);
                }
                self.control(conn, &join);
            }
            Role::Member(_) => {
                let found = self.peers.iter_mut().find(|(_, p)| p.key == key);
                let Some((&id, peer)) = found else {
                    self.endpoint.close(conn, 0);
                    return;
                };
                if let Some(old) = peer.conn.replace(conn)
                    && old != conn
                {
                    self.conns.remove(&old);
                    self.endpoint.close(old, 0);
                }
                self.conns.insert(conn, id);
            }
        }
    }

    fn closed(&mut self, conn: ConnId) {
        let now = Instant::now();
        if let Some(id) = self.conns.remove(&conn)
            && let Some(peer) = self.peers.get_mut(&id)
            && peer.conn == Some(conn)
        {
            peer.conn = None;
            peer.redial = now + REDIAL;
            if matches!(self.role, Role::Host(_)) {
                self.went_offline(id);
            }
        }
        match &mut self.role {
            Role::Host(host) => {
                host.strangers.remove(&conn);
            }
            Role::Member(m) => {
                m.dialing.remove(&conn);
                if m.conn == Some(conn) {
                    m.conn = None;
                    m.redial = now + REDIAL;
                    if m.welcomed && !m.lost {
                        m.lost = true;
                        self.event(Event::HostLost);
                    }
                    // The host is a member too, and gone with the session to it.
                    if let Some(host) = self.peers.get_mut(&0) {
                        host.conn = None;
                    }
                }
            }
        }
    }

    // ---- The host ----

    fn member_message(&self, to: u8, id: u8) -> Option<Message> {
        let Role::Host(host) = &self.role else {
            return None;
        };
        let (key, name, online, candidates) = if id == 0 {
            let key = self.endpoint.public_key();
            (key, self.name.clone(), self.online, Vec::new())
        } else {
            let p = self.peers.get(&id)?;
            (p.key, p.name.clone(), p.online, p.candidates.clone())
        };
        let pair = [to.min(id), to.max(id)];
        let mut signed = pair.to_vec();
        for end in pair {
            if let Some(p) = self.peers.get(&end) {
                signed.extend(p.key);
            }
        }
        let tag = hmac::sign(&host.master, &signed);
        let mut probe_key = [0; 16];
        probe_key.copy_from_slice(&tag.as_ref()[..16]);
        Some(Message::Member(wire::Member {
            id,
            key,
            online,
            name,
            probe_key,
            candidates,
        }))
    }

    /// Tell all other members about `id`.
    fn announce(&mut self, id: u8) {
        if self.hub {
            return;
        }
        let others: Vec<(u8, ConnId)> = self
            .peers
            .iter()
            .filter(|&(&other, _)| other != id)
            .filter_map(|(&other, p)| Some((other, p.conn?)))
            .collect();
        for (other, conn) in others {
            if let Some(message) = self.member_message(other, id) {
                self.control(conn, &message);
            }
        }
    }

    fn went_offline(&mut self, id: u8) {
        if let Some(peer) = self.peers.get_mut(&id) {
            peer.online = false;
            peer.at = None;
        }
        self.by_address.retain(|_, m| *m != id);
        self.event(Event::MemberOffline(self.address(id)));
        self.announce(id);
    }

    fn save(&mut self) {
        if let Role::Host(host) = &self.role
            && let Some(file) = &host.file
            && let Err(e) = host.registry.save(file)
        {
            eprintln!("could not save the network: {e}");
        }
    }

    fn asked(&mut self, conn: ConnId, message: Message) {
        match message {
            Message::Join {
                password,
                name,
                candidates,
            } => {
                let now = Instant::now();
                let from = self.endpoint.address(conn);
                let Role::Host(host) = &mut self.role else {
                    return;
                };
                let Some(from) = from else { return };
                // Members that say it again keep their session.
                let again = self.conns.get(&conn).copied();
                let key = match (host.strangers.get(&conn), again) {
                    (Some(s), _) => s.key,
                    (None, Some(id)) => match self.peers.get(&id) {
                        Some(p) => p.key,
                        None => return,
                    },
                    (None, None) => return,
                };
                // One question to the owner is enough.
                if host.strangers.get(&conn).is_some_and(|s| s.asked.is_some()) {
                    return;
                }
                let name = tidy(&name);
                match host.registry.decide(&key, &password, from.ip(), now) {
                    Decision::Admit(_) => self.admit(conn, key, name, candidates),
                    Decision::Ask => {
                        let pending = host.strangers.values().filter(|s| s.asked.is_some());
                        if pending.count() >= MOST_PENDING {
                            self.refuse(conn, Refusal::Full);
                        } else if let Some(s) = host.strangers.get_mut(&conn) {
                            s.asked = Some((name.clone(), candidates));
                            self.event(Event::JoinRequest { key, name });
                            self.control(conn, &Message::Pending);
                        }
                    }
                    Decision::Refuse(why) => self.refuse(conn, why),
                }
            }
            Message::Leave => {
                if let Some(&id) = self.conns.get(&conn) {
                    self.control(conn, &Message::Left);
                    self.remove(id, None);
                }
            }
            _ => {}
        }
    }

    fn refuse(&mut self, conn: ConnId, why: Refusal) {
        self.control(conn, &Message::Refused(why));
        if let Role::Host(host) = &mut self.role {
            host.strangers.remove(&conn);
            host.closing.push((Instant::now() + FAREWELL, conn));
        }
    }

    fn admit(&mut self, conn: ConnId, key: PublicKey, name: String, candidates: Vec<SocketAddr>) {
        let now = Instant::now();
        let at = self.endpoint.address(conn);
        let Role::Host(host) = &mut self.role else {
            return;
        };
        host.strangers.remove(&conn);
        let Some(id) = host.registry.admit(key, &name) else {
            self.refuse(conn, Refusal::Full);
            return;
        };
        if let Some(at) = at.filter(|_| self.look.is_some()) {
            host.registry.seen.insert(id, at);
        }
        self.endpoint.allow(key);
        self.save();
        let address = self.address(id);
        let mut peer = Peer::new(key, name, now);
        peer.conn = Some(conn);
        peer.at = at;
        // Where the host sees it from first: behind a router only that one may work.
        peer.candidates = at.into_iter().chain(candidates).collect();
        peer.candidates.dedup();
        peer.candidates.truncate(wire::MOST_CANDIDATES);
        if let Some(old) = self.peers.insert(id, peer).and_then(|p| p.conn)
            && old != conn
        {
            self.conns.remove(&old);
            self.endpoint.close(old, 0);
        }
        self.conns.insert(conn, id);
        if let Some(at) = at {
            self.by_address.retain(|_, m| *m != id);
            self.by_address.insert(at, id);
        }
        if let Some(switch) = &mut self.switch {
            switch.set_member(u16::from(id), address, now);
        }
        let welcome = Message::Welcome {
            id,
            subnet: self.subnet,
            hub: self.hub,
            network: self.network.clone(),
        };
        self.control(conn, &welcome);
        let others: Vec<u8> = std::iter::once(0)
            .chain(self.peers.keys().copied())
            .filter(|&other| other != id && (other == 0 || !self.hub))
            .collect();
        for other in others {
            if let Some(message) = self.member_message(id, other) {
                self.control(conn, &message);
            }
        }
        self.control(conn, &Message::Listed);
        self.announce(id);
        self.event(Event::MemberOnline(address));
    }

    /// Take a member out, and tell it why unless it left by itself.
    fn remove(&mut self, id: u8, banned: Option<bool>) {
        let Some(peer) = self.peers.remove(&id) else {
            return;
        };
        let Role::Host(host) = &mut self.role else {
            return;
        };
        host.registry.remove(&peer.key);
        if let Some(conn) = peer.conn {
            host.closing.push((Instant::now() + FAREWELL, conn));
            self.conns.remove(&conn);
            if let Some(banned) = banned {
                self.control(conn, &Message::Removed { banned });
            }
        }
        self.by_address.retain(|_, m| *m != id);
        if let Some(switch) = &mut self.switch {
            switch.remove_member(u16::from(id));
        }
        self.save();
        if !self.hub {
            let conns: Vec<ConnId> = self.peers.values().filter_map(|p| p.conn).collect();
            for conn in conns {
                self.control(conn, &Message::Gone(id));
            }
        }
        self.event(Event::MemberOffline(self.address(id)));
    }

    // ---- A member ----

    fn told(&mut self, conn: ConnId, message: Message) {
        let now = Instant::now();
        let Role::Member(m) = &mut self.role else {
            return;
        };
        // Only the host says how things are.
        if m.conn != Some(conn) {
            return;
        }
        match message {
            Message::Pending => self.event(Event::Waiting),
            // Not a member any more, which is what leaving was for.
            Message::Refused(_) if m.leaving => self.gone(),
            Message::Refused(why) => {
                if m.welcomed {
                    self.gone();
                }
                self.event(Event::Refused(why));
                if let Some(joined) = self.joined.take() {
                    let text = match why {
                        Refusal::Password => "wrong password",
                        Refusal::Banned => "you are banned from this network",
                        Refusal::Locked => "the network is locked against new members",
                        Refusal::Full => "the network is full",
                        Refusal::Denied => "the host said no",
                    };
                    let error = io::Error::new(ErrorKind::PermissionDenied, text);
                    let _ = joined.send(Err(error));
                }
                self.done = true;
            }
            Message::Welcome {
                id,
                subnet,
                hub,
                network,
            } => {
                // A host must not get to say where addresses of others lead.
                let ours = id > 0 && usize::from(id) <= registry::MOST_MEMBERS;
                let [a, b, c] = subnet;
                let private = Ipv4Addr::new(a, b, c, 0).is_private();
                let taken = self.real
                    && own_addresses()
                        .iter()
                        .any(|own| own.octets()[..3] == subnet);
                let again = m.welcomed;
                if !ours || !private || (taken && !again) {
                    if let Some(joined) = self.joined.take() {
                        let text = format!(
                            "the network uses {a}.{b}.{c}.0, which is not private or which \
                             this computer already uses"
                        );
                        let _ = joined.send(Err(io::Error::new(ErrorKind::AddrInUse, text)));
                    }
                    // Not to stay behind in the list of the host.
                    self.control(conn, &Message::Leave);
                    self.done = true;
                    return;
                }
                if !again {
                    match self.subnets.claim(subnet) {
                        Ok(claim) => self.claim = Some(claim),
                        Err(e) => {
                            if let Some(joined) = self.joined.take() {
                                let _ = joined.send(Err(e));
                            }
                            self.control(conn, &Message::Leave);
                            self.done = true;
                            return;
                        }
                    }
                }
                if again && (self.me != id || self.subnet != subnet) {
                    // The adapter has the old address. Better to stop than to look alive.
                    // Kept, so that the next start has an adapter with the new one.
                    self.me = id;
                    self.subnet = subnet;
                    self.keep();
                    self.event(Event::Removed { banned: false });
                    self.done = true;
                    return;
                }
                m.welcomed = true;
                if std::mem::take(&mut m.lost) {
                    self.event(Event::HostBack);
                }
                self.me = id;
                self.subnet = subnet;
                self.hub = hub;
                self.network = tidy(&network);
                for peer in self.peers.values_mut() {
                    peer.listed = false;
                }
                self.distrusted.clear();
                let address = self.address(id);
                if !again {
                    self.switch = Some(Switch::new(address, now));
                }
                self.keep();
            }
            Message::Member(member) => self.learn(conn, member, now),
            Message::Listed => {
                let gone: Vec<u8> = self
                    .peers
                    .iter()
                    .filter(|(_, p)| !p.listed)
                    .map(|(&id, _)| id)
                    .collect();
                for id in gone {
                    self.forget(id);
                }
                let Role::Member(m) = &mut self.role else {
                    return;
                };
                m.known_by = Some(conn);
                if m.leaving {
                    self.control(conn, &Message::Leave);
                }
                let address = self.address(self.me);
                if let Some(joined) = self.joined.take() {
                    self.publish();
                    let _ = joined.send(Ok(address));
                }
            }
            Message::Gone(id) => {
                self.distrusted.remove(&id);
                self.forget(id);
            }
            Message::Removed { banned } => {
                self.event(Event::Removed { banned });
                self.gone();
            }
            Message::Left => self.gone(),
            _ => {}
        }
    }

    fn learn(&mut self, host: ConnId, member: wire::Member, now: Instant) {
        let id = member.id;
        if id == self.me || id > registry::MOST_MEMBERS as u8 || self.switch.is_none() {
            return;
        }
        // The host's own key is the one of the invite, whatever it says now.
        if matches!(&self.role, Role::Member(m) if id == 0 && member.key != m.host) {
            return;
        }
        if !self.pins.check(&member.name, &member.key) {
            self.forget(id);
            let told = crate::Distrusted {
                name: member.name.clone(),
                address: self.address(id),
                key: member.key,
            };
            let news = self.distrusted.insert(id, member).map(|m| m.key) != Some(told.key);
            if news {
                self.event(Event::KeyChanged(told));
            }
            return;
        }
        self.distrusted.remove(&id);
        if self.peers.get(&id).is_some_and(|p| p.key != member.key) {
            self.forget(id);
        }
        let address = self.address(id);
        let known = self.peers.contains_key(&id);
        let number = now.duration_since(self.started).as_nanos() as u64;
        let peer = self
            .peers
            .entry(id)
            .or_insert_with(|| Peer::new(member.key, String::new(), now));
        let was = known && peer.online;
        peer.name = member.name;
        peer.online = member.online;
        peer.listed = true;
        if id == 0 {
            peer.conn = Some(host);
            self.conns.insert(host, 0);
        } else {
            let key = hmac::Key::new(hmac::HMAC_SHA256, &member.probe_key);
            let (probe_key, way) = peer
                .path
                .get_or_insert_with(|| (key.clone(), Path::new(number, now)));
            *probe_key = key;
            if self.direct {
                way.set_candidates(&member.candidates, now);
            }
            self.endpoint.allow(member.key);
        }
        // A member that went away without a word would otherwise look alive for a while.
        if !member.online
            && id != 0
            && let Some(conn) = peer.conn.take()
        {
            self.conns.remove(&conn);
            self.endpoint.close(conn, 0);
        }
        if !known && let Some(switch) = &mut self.switch {
            switch.set_member(u16::from(id), address, now);
        }
        if member.online != was {
            self.event(if member.online {
                Event::MemberOnline(address)
            } else {
                Event::MemberOffline(address)
            });
        }
    }

    fn forget(&mut self, id: u8) {
        let Some(peer) = self.peers.remove(&id) else {
            return;
        };
        if id != 0 {
            self.endpoint.revoke(&peer.key);
        }
        if let Some(conn) = peer.conn {
            self.conns.remove(&conn);
        }
        self.by_address.retain(|_, m| *m != id);
        if let Some(switch) = &mut self.switch {
            switch.remove_member(u16::from(id));
        }
        self.event(Event::MemberOffline(self.address(id)));
    }

    // ---- Time and commands ----

    fn tick(&mut self, now: Instant) {
        if let Some((leaver, _)) = self.leaver.take_if(|(_, until)| *until <= now) {
            self.finished = Some((leaver, false));
            self.done = true;
        }
        if let Some(look) = &mut self.look {
            let ways = &mut self.ways;
            look.ask(now, |data, to| ways.raw(data, to));
        }
        if now.duration_since(self.knocked) >= KNOCK_EVERY {
            self.knocked = now;
            let by_address = &self.by_address;
            self.knocking
                .retain(|(at, until)| now < *until && !by_address.contains_key(at));
            for &(at, _) in &self.knocking {
                // Opens our router for the answer. Nobody takes any notice of it.
                self.ways.raw(&[0], at);
            }
        }
        match &mut self.role {
            Role::Host(host) => {
                let late: Vec<ConnId> = host
                    .strangers
                    .iter()
                    .filter(|(_, s)| s.asked.is_none() && s.deadline <= now)
                    .map(|(&conn, _)| conn)
                    .collect();
                for conn in late {
                    host.strangers.remove(&conn);
                    self.endpoint.close(conn, 0);
                }
                let endpoint = &mut self.endpoint;
                host.closing.retain(|&(at, conn)| {
                    let stay = at > now;
                    if !stay {
                        endpoint.close(conn, 0);
                    }
                    stay
                });
                // Members may move to another network and another address.
                for (&id, peer) in &mut self.peers {
                    let at = peer.conn.and_then(|c| self.endpoint.address(c));
                    if at != peer.at {
                        peer.at = at;
                        self.by_address.retain(|_, m| *m != id);
                        if let Some(at) = at {
                            self.by_address.insert(at, id);
                        }
                    }
                }
            }
            Role::Member(m) => {
                let unreached = m.conn.is_none() && !m.welcomed;
                let reach = if self.look.is_some() {
                    REACH_DOOR
                } else {
                    REACH
                };
                if unreached && now.duration_since(self.started) >= reach {
                    let text = "no answer from the host. Is it running, and can its address \
                                be reached from here?";
                    if let Some(joined) = self.joined.take() {
                        let _ = joined.send(Err(io::Error::new(ErrorKind::TimedOut, text)));
                        self.done = true;
                    }
                }
                let wanted = self.online || m.leaving;
                if m.conn.is_none() && wanted && m.redial <= now {
                    // Tries take some seconds to give up.
                    m.redial = now + REDIAL;
                    for &address in &m.addresses {
                        if m.dialing.values().any(|&a| a == address) {
                            continue;
                        }
                        if let Some(conn) = self.endpoint.connect(now, address, m.host) {
                            m.dialing.insert(conn, address);
                        }
                    }
                }
                self.probe_and_dial(now);
            }
        }
        self.publish();
    }

    fn probe_and_dial(&mut self, now: Instant) {
        let me = self.me;
        for (&id, peer) in &mut self.peers {
            let Some((key, way)) = &mut peer.path else {
                continue;
            };
            if !peer.online || !self.online {
                continue;
            }
            if self.direct {
                let (ways, cut) = (&mut self.ways, self.cut);
                way.due(now, |to, number| {
                    let ping = Probe {
                        pong: false,
                        from: me,
                        number,
                    };
                    if !cut {
                        ways.raw(&path::write_probe(key, &ping, id), to);
                    }
                });
            }
            // One of the two starts the session: the one with the lower number.
            if me < id && peer.conn.is_none() && peer.redial <= now {
                peer.redial = now + IDLE;
                if let Some(conn) = self.endpoint.connect(now, stand_in(id), peer.key) {
                    self.conns.insert(conn, id);
                }
            }
        }
    }

    fn publish(&mut self) {
        let mut members = Vec::with_capacity(self.peers.len());
        let mut changed = Vec::new();
        let [a, b, c] = self.subnet;
        for (&id, peer) in &mut self.peers {
            let address = Ipv4Addr::new(a, b, c, id + 1);
            let route = peer.route();
            if route != peer.reported {
                peer.reported = route;
                changed.push(Event::Route(address, route));
            }
            let stats = peer.conn.and_then(|conn| self.endpoint.stats(conn));
            members.push(Member {
                address,
                name: peer.name.clone(),
                key: peer.key,
                route,
                round_trip: stats.as_ref().and_then(|s| s.smoothed_rtt),
                loss_ppm: stats.map_or(0, |s| s.loss_ppm),
            });
        }
        for event in changed {
            self.event(event);
        }
        let (connected, locked, invite) = match &self.role {
            Role::Host(host) => {
                let invite = Invite {
                    addresses: self.advertised.clone(),
                    key: self.endpoint.public_key(),
                    password: host.registry.password.clone(),
                };
                (true, host.registry.locked, Some(invite))
            }
            Role::Member(m) => (m.conn.is_some(), false, None),
        };
        if let Ok(mut status) = self.status.lock() {
            *status = Status {
                network: self.network.clone(),
                members,
                distrusted: self
                    .distrusted
                    .values()
                    .map(|m| crate::Distrusted {
                        name: m.name.clone(),
                        address: Ipv4Addr::new(a, b, c, m.id + 1),
                        key: m.key,
                    })
                    .collect(),
                connected,
                online: self.online,
                locked,
                invite,
                counters: self.counters,
            };
        }
    }

    fn id_of(&self, key: &PublicKey) -> Option<u8> {
        let found = self.peers.iter().find(|(_, p)| p.key == *key);
        found.map(|(&id, _)| id)
    }

    fn command(&mut self, command: Command) {
        match command {
            // Handled where the reader is started.
            Command::Attach(_) => {}
            Command::Kick(key) => {
                if let Some(id) = self.id_of(&key) {
                    self.remove(id, Some(false));
                }
            }
            Command::Ban(key) => {
                if let Some(id) = self.id_of(&key) {
                    self.remove(id, Some(true));
                }
                if let Role::Host(host) = &mut self.role {
                    host.registry.ban(key);
                    self.endpoint.revoke(&key);
                    self.save();
                }
            }
            Command::Unban(key) => {
                if let Role::Host(host) = &mut self.role {
                    host.registry.unban(&key);
                    self.save();
                }
            }
            Command::Lock(locked) => {
                if let Role::Host(host) = &mut self.role {
                    host.registry.locked = locked;
                    self.save();
                }
            }
            Command::Approve(key) | Command::Deny(key) => {
                let approve = matches!(command, Command::Approve(_));
                let Role::Host(host) = &mut self.role else {
                    return;
                };
                let found = host
                    .strangers
                    .iter_mut()
                    .find(|(_, s)| s.key == key && s.asked.is_some());
                let Some((&conn, stranger)) = found else {
                    return;
                };
                match stranger.asked.take() {
                    Some((name, candidates)) if approve => {
                        self.admit(conn, key, name, candidates);
                    }
                    _ => self.refuse(conn, Refusal::Denied),
                }
            }
            Command::Password(password) => {
                if let Role::Host(host) = &mut self.role
                    && password.len() <= invite::MOST_PASSWORD
                {
                    host.registry.password = password;
                    self.save();
                }
            }
            Command::Port(protocol, port, allow) => {
                if let Some(switch) = &mut self.switch {
                    if allow {
                        switch.allow_port(protocol, port);
                    } else {
                        switch.guard_port(protocol, port);
                    }
                }
            }
            Command::Name(name) => {
                self.name = tidy(&name);
                self.keep();
                match &self.role {
                    Role::Host(_) => {
                        let name = self.name.clone();
                        if let Role::Host(host) = &mut self.role {
                            host.registry.host = name;
                        }
                        self.announce(0);
                    }
                    Role::Member(m) => {
                        if let Some(conn) = m.conn {
                            let join = Message::Join {
                                password: m.password.clone(),
                                name: self.name.clone(),
                                candidates: self.advertised.clone(),
                            };
                            self.control(conn, &join);
                        }
                    }
                }
            }
            Command::Online(online) => {
                self.online = online;
                self.keep();
                if let Role::Host(host) = &mut self.role {
                    host.registry.online = online;
                    self.save();
                    self.announce(0);
                }
                if let Role::Member(m) = &mut self.role {
                    if online {
                        m.redial = Instant::now();
                    } else if let Some(conn) = m.conn {
                        let open: Vec<ConnId> = self.conns.keys().copied().collect();
                        for open in open.into_iter().chain([conn]) {
                            self.endpoint.close(open, 0);
                            self.closed(open);
                        }
                    }
                }
            }
            Command::Knock(at) => {
                let outside = match at.ip() {
                    std::net::IpAddr::V4(ip) => !self.real || velark_portmap::is_public(ip),
                    std::net::IpAddr::V6(_) => false,
                };
                // Never into our own network, whatever a pasted code says.
                if matches!(self.role, Role::Host(_)) && outside && at.port() != 0 {
                    self.knocking.retain(|(old, _)| *old != at);
                    self.knocking.truncate(MOST_KNOCKING - 1);
                    self.knocking.push((at, Instant::now() + KNOCKING));
                }
            }
            Command::Trust(name) => {
                self.pins.forget(&name);
                let Role::Member(m) = &self.role else {
                    return;
                };
                let Some(conn) = m.conn else { return };
                let again: Vec<wire::Member> = self.distrusted.values().cloned().collect();
                for member in again {
                    self.learn(conn, member, Instant::now());
                }
            }
            Command::CutDirect(cut) => self.cut = cut,
            Command::Lose(percent) => self.lose.0 = percent,
            Command::Unchecked(to, packet) => {
                let id = to.octets()[3].wrapping_sub(1);
                self.send_data(Instant::now(), id, &packet);
            }
            Command::Leave(done) => {
                let Role::Member(m) = &mut self.role else {
                    self.finished = Some((done, true));
                    self.done = true;
                    return;
                };
                m.leaving = true;
                m.redial = Instant::now();
                self.leaver = Some((done, Instant::now() + LEAVING));
                if let Some(conn) = m.known_by.filter(|&c| m.conn == Some(c)) {
                    self.control(conn, &Message::Leave);
                }
                self.keep();
            }
            Command::Shutdown(done) => {
                self.done = true;
                self.finished = Some((done, true));
            }
        }
    }
}

fn note(event: Wired<'_>, notes: &mut Vec<Note>) {
    match event {
        Wired::Connected { conn, peer } => notes.push(Note::Connected(conn, peer)),
        Wired::Closed { conn, .. } => notes.push(Note::Closed(conn)),
        Wired::Message {
            conn,
            channel: CONTROL,
            payload,
        } => {
            if let Some(message) = Message::from_bytes(payload) {
                notes.push(Note::Control(conn, message));
            }
        }
        Wired::Message { .. } => {}
    }
}

fn count(counters: &mut Counters, why: switch::Drop) {
    *match why {
        switch::Drop::Malformed => &mut counters.malformed,
        switch::Drop::Spoofed => &mut counters.spoofed,
        switch::Drop::Elsewhere => &mut counters.elsewhere,
        switch::Drop::Firewall => &mut counters.firewalled,
        switch::Drop::Flood => &mut counters.flooded,
    } += 1;
}

/// Reads the device on a thread of its own, which may block.
fn read_device(
    device: &dyn Device,
    full: &mpsc::Sender<Packets>,
    spent: &std::sync::mpsc::Receiver<Packets>,
) {
    let mut packets = Packets::default();
    while !full.is_closed() {
        if let Err(e) = device.read(&mut packets) {
            // A closed memory device says so too.
            if e.kind() != ErrorKind::BrokenPipe {
                eprintln!("the network adapter stopped: {e}");
            }
            return;
        }
        if packets.is_empty() {
            continue;
        }
        let next = spent.try_recv().unwrap_or_default();
        if full
            .blocking_send(std::mem::replace(&mut packets, next))
            .is_err()
        {
            return;
        }
    }
}
