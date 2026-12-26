//! A virtual LAN: the computers of friends see each other as if they were on one network.
//! See the README for what it does, what a host can read, and what is missing.
#![forbid(unsafe_code)]

pub mod device;
mod engine;
pub mod invite;
pub mod packet;
mod path;
mod pins;
pub mod reach;
mod registry;
mod saved;
mod several;
pub mod switch;
pub mod tun;
mod wire;

use device::Device;
use invite::Invite;
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

pub use saved::{Kept, kept};
pub use several::{Subnets, lan_games, networks, new_network, set_lan_games};
pub use switch::{MTU, Protocol};
pub use velark_native::PublicKey;
pub use velark_portmap::stun::SERVERS as STUN_SERVERS;
pub use wire::Refusal;

/// What anybody in a network chooses for themselves.
#[derive(Clone, Debug)]
pub struct Options {
    /// Where to send and receive. A port of 0 takes any.
    pub bind: SocketAddr,
    /// More addresses under which this computer can be reached, such as a public one with a
    /// forwarded port.
    pub addresses: Vec<SocketAddr>,
    pub name: String,
    /// A directory that keeps the key, so that the address stays, and for a host the network.
    /// Without one everything is forgotten at the end.
    pub state: Option<PathBuf>,
    /// Look for direct ways to the others. Without, everything goes by way of the host.
    pub direct: bool,
    /// Have the router forward the port, with [`reach::Router`]. `None`, the default, leaves
    /// the router alone.
    pub map_port: Option<Arc<dyn reach::Mapper>>,
    /// Open a door: ask these STUN servers, as `name:port`, how this computer looks from
    /// outside, such as [`STUN_SERVERS`]. Then a friend who cannot get in sends a code to
    /// the host, who [`Network::knock`]s. `None`, the default, asks nobody.
    pub door: Option<Vec<String>>,
    /// Shared by all networks of one program, so that no two have the same addresses.
    pub subnets: Subnets,
    /// Where events go, instead of [`Network::events`]. For what happens while joining.
    pub events: Option<mpsc::Sender<Event>>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0; 4], 0)),
            addresses: Vec::new(),
            name: String::new(),
            state: None,
            direct: true,
            map_port: None,
            door: None,
            subnets: Subnets::default(),
            events: None,
        }
    }
}

/// What the maker of a network chooses. Only the first time: later the saved network counts.
#[derive(Clone, Debug, Default)]
pub struct HostSettings {
    pub network: String,
    /// A random one if `None`.
    pub password: Option<String>,
    /// The first three bytes of the addresses, chosen from the key if `None`.
    pub subnet: Option<[u8; 3]>,
    /// Ask before letting anybody new in.
    pub approve: bool,
    /// Members reach only the host, not each other.
    pub hub: bool,
}

/// How packets get to a member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Offline,
    Direct,
    /// The host passes them on. It cannot read them.
    Relayed,
}

#[derive(Clone, Debug)]
pub struct Member {
    pub address: Ipv4Addr,
    pub name: String,
    pub key: PublicKey,
    pub route: Route,
    pub round_trip: Option<Duration>,
    /// Recent packets lost, out of a million.
    pub loss_ppm: u32,
}

/// Packets counted since the start.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub sent: u64,
    pub received: u64,
    /// Passed on for others, as a host.
    pub relayed: u64,
    pub malformed: u64,
    pub spoofed: u64,
    pub elsewhere: u64,
    pub firewalled: u64,
    pub flooded: u64,
    /// No session with the member, or its queue was full.
    pub unsent: u64,
}

/// A member that the host presents with another key than that name had before. Nothing is
/// sent to it or taken from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Distrusted {
    pub name: String,
    pub address: Ipv4Addr,
    pub key: PublicKey,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub network: String,
    /// All others that are known, by address.
    pub members: Vec<Member>,
    pub distrusted: Vec<Distrusted>,
    /// Whether the host is reached. Always true on the host.
    pub connected: bool,
    /// Whether we are online by choice, see [`Network::set_online`].
    pub online: bool,
    pub locked: bool,
    /// The host's, to hand to friends.
    pub invite: Option<Invite>,
    pub counters: Counters,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    MemberOnline(Ipv4Addr),
    MemberOffline(Ipv4Addr),
    Route(Ipv4Addr, Route),
    /// Somebody waits to be let in, see [`Network::approve`].
    JoinRequest {
        key: PublicKey,
        name: String,
    },
    /// The host has to let us in first.
    Waiting,
    Refused(Refusal),
    /// Kicked or banned. The network has stopped.
    Removed {
        banned: bool,
    },
    /// See [`Distrusted`] and [`Network::trust`].
    KeyChanged(Distrusted),
    HostLost,
    HostBack,
    /// The router forwards the port: others reach us here.
    PortOpen(SocketAddr),
    PortFailed(String),
    /// Public servers see us here.
    Public(SocketAddr),
    /// The router uses another port for everybody, so a door cannot work.
    DoorUseless,
    /// Send this code to the host, who opens the door with it.
    Code(String),
}

pub(crate) enum Command {
    Attach(Arc<dyn Device>),
    Kick(PublicKey),
    Ban(PublicKey),
    Unban(PublicKey),
    Lock(bool),
    Approve(PublicKey),
    Deny(PublicKey),
    Password(String),
    Port(Protocol, u16, bool),
    Name(String),
    Online(bool),
    Knock(SocketAddr),
    Trust(String),
    CutDirect(bool),
    Lose(u8),
    Unchecked(Ipv4Addr, Vec<u8>),
    Leave(oneshot::Sender<bool>),
    Shutdown(oneshot::Sender<bool>),
}

/// Being in a network. [`Network::shutdown`] goes offline and keeps our place,
/// [`Network::leave`] gives it up. Dropping it also goes offline, but a program that ends
/// right after may not get to say so.
pub struct Network {
    pub(crate) commands: mpsc::Sender<Command>,
    pub(crate) events: Option<mpsc::Receiver<Event>>,
    pub(crate) status: Arc<Mutex<Status>>,
    pub(crate) address: Ipv4Addr,
    pub(crate) port: u16,
}

impl Network {
    /// Host a network. Has to run in a Tokio runtime.
    pub async fn create(options: Options, settings: HostSettings) -> io::Result<Self> {
        engine::create(options, settings).await
    }

    /// Join the network of `invite`, waiting until the host has answered, and if it asks its
    /// owner first, until that is done. `password` replaces that of the invite.
    pub async fn join(
        options: Options,
        invite: &Invite,
        password: Option<&str>,
    ) -> io::Result<Self> {
        engine::join(options, invite, password).await
    }

    /// Be in the network again that is kept in [`Options::state`], see [`kept`]. Does not
    /// wait for the host, and stays offline if that is how it was left.
    pub async fn resume(options: Options) -> io::Result<Self> {
        engine::resume(options).await
    }

    /// Our own address in the network. The others are in the same /24.
    pub fn address(&self) -> Ipv4Addr {
        self.address
    }
    /// The UDP port in use.
    pub fn port(&self) -> u16 {
        self.port
    }
    /// What to hand to friends. Only the host has one. It changes when another address
    /// becomes known or the password does.
    pub fn invite(&self) -> Option<Invite> {
        self.status().invite
    }
    /// As the host with a door: let in the friend who sent this [`invite::code`].
    pub fn knock(&self, code: &str) -> Result<(), invite::Damaged> {
        self.command(Command::Knock(invite::read_code(code)?));
        Ok(())
    }
    /// Pass packets between the network and `device`.
    pub fn attach(&self, device: impl Device) {
        self.command(Command::Attach(Arc::new(device)));
    }
    /// What happens, once. Events that nobody takes in time are lost.
    pub fn events(&mut self) -> Option<mpsc::Receiver<Event>> {
        self.events.take()
    }
    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
    /// The member at `address`, with its round trip: what a ping tells.
    pub fn member(&self, address: Ipv4Addr) -> Option<Member> {
        self.status()
            .members
            .into_iter()
            .find(|m| m.address == address)
    }
    fn command(&self, command: Command) {
        // Only a flood of commands fills this, and then one more is no loss.
        let _ = self.commands.try_send(command);
    }
    /// Host only. They may come again with the password, unless the network is locked.
    pub fn kick(&self, key: PublicKey) {
        self.command(Command::Kick(key));
    }
    /// Host only. That key never gets in again, though whoever has the password can make a
    /// new key: lock the network or change the password too.
    pub fn ban(&self, key: PublicKey) {
        self.command(Command::Ban(key));
    }
    pub fn unban(&self, key: PublicKey) {
        self.command(Command::Unban(key));
    }
    /// Host only. Nobody new gets in.
    pub fn lock(&self, locked: bool) {
        self.command(Command::Lock(locked));
    }
    pub fn approve(&self, key: PublicKey) {
        self.command(Command::Approve(key));
    }
    pub fn deny(&self, key: PublicKey) {
        self.command(Command::Deny(key));
    }
    /// Host only. Members stay, new ones need the new password.
    pub fn set_password(&self, password: &str) {
        self.command(Command::Password(password.into()));
    }
    /// Let others reach a port of this computer that is guarded by default.
    pub fn allow_port(&self, protocol: Protocol, port: u16) {
        self.command(Command::Port(protocol, port, true));
    }
    pub fn guard_port(&self, protocol: Protocol, port: u16) {
        self.command(Command::Port(protocol, port, false));
    }
    pub fn set_name(&self, name: &str) {
        self.command(Command::Name(name.into()));
    }
    /// Offline, others do not reach us, but our address is kept, also across restarts.
    pub fn set_online(&self, online: bool) {
        self.command(Command::Online(online));
    }
    /// Accept the new key that `name` has, after asking them that it is theirs: a friend
    /// who installed anew has one.
    pub fn trust(&self, name: &str) {
        self.command(Command::Trust(name.into()));
    }
    /// For tests: lose everything that goes directly between members.
    #[doc(hidden)]
    pub fn cut_direct(&self, cut: bool) {
        self.command(Command::CutDirect(cut));
    }
    /// For tests: lose so many of a hundred datagrams to members.
    #[doc(hidden)]
    pub fn lose(&self, percent: u8) {
        self.command(Command::Lose(percent));
    }
    /// For tests: send a packet as a member without manners would, unchecked.
    #[doc(hidden)]
    pub fn send_unchecked(&self, to: Ipv4Addr, packet: Vec<u8>) {
        self.command(Command::Unchecked(to, packet));
    }
    /// Give up our place, or as a host close the network for now. False if the host has not
    /// heard it: with a state directory it is told the next time, after [`Network::resume`]
    /// and another call of this.
    pub async fn leave(self) -> bool {
        let (done, left) = oneshot::channel();
        self.commands.send(Command::Leave(done)).await.is_ok() && left.await.unwrap_or(false)
    }
    /// Go offline, telling the others, and keep our place for next time.
    pub async fn shutdown(self) {
        let (done, left) = oneshot::channel();
        if self.commands.send(Command::Shutdown(done)).await.is_ok() {
            let _ = left.await;
        }
    }
}
