//! Whole networks on this computer: real sockets on 127.0.0.1, adapters made of memory.
use std::{
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    path::PathBuf,
    time::{Duration, Instant},
};
use velark_lan::{
    Event, HostSettings, Network, Options, Route,
    device::{Tap, memory},
    invite::Invite,
    packet::{self, Ipv4},
};

const WAIT: Duration = Duration::from_secs(15);
const SHORT: Duration = Duration::from_millis(300);

fn options(name: &str) -> Options {
    Options {
        bind: "127.0.0.1:0".parse().unwrap(),
        name: name.into(),
        ..Options::default()
    }
}
fn settings() -> HostSettings {
    HostSettings {
        network: "us".into(),
        subnet: Some([10, 77, 0]),
        ..HostSettings::default()
    }
}

struct Computer {
    net: Network,
    tap: Tap,
}
impl Computer {
    fn new(net: Network) -> Self {
        let (device, tap) = memory(1024);
        net.attach(device);
        Self { net, tap }
    }
    fn address(&self) -> Ipv4Addr {
        self.net.address()
    }
    fn send(&self, to: Ipv4Addr, text: &[u8]) {
        assert!(self.tap.send(&udp(self.address(), to, text)));
    }
    /// The text of the next packet, if one comes.
    fn read(&self, wait: Duration) -> Option<Vec<u8>> {
        let packet = self.tap.receive(wait)?;
        let ip = Ipv4::parse(&packet).unwrap();
        Some(packet[ip.header + 8..].to_vec())
    }
    fn drain(&self) {
        while self.tap.receive(SHORT).is_some() {}
    }
    fn route(&self, to: &Computer) -> Route {
        let member = self.net.member(to.address());
        member.map_or(Route::Offline, |m| m.route)
    }
    fn key(&self, of: &Computer) -> velark_lan::PublicKey {
        self.net.member(of.address()).unwrap().key
    }
}

fn udp(from: Ipv4Addr, to: Ipv4Addr, text: &[u8]) -> Vec<u8> {
    let mut payload = vec![0x80, 0, 0x1f, 0x90, 0, 0, 0, 0];
    payload.extend(text);
    packet::build(from, to, packet::UDP, &payload)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < WAIT, "waited in vain for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Send until one arrives, since a session may still be opening.
async fn reaches(from: &Computer, to: &Computer, text: &[u8]) {
    let started = Instant::now();
    loop {
        from.send(to.address(), text);
        if to.read(Duration::from_millis(100)).as_deref() == Some(text) {
            break;
        }
        assert!(started.elapsed() < WAIT, "{text:?} never arrived");
        tokio::task::yield_now().await;
    }
    to.drain();
}

async fn host(options: Options, settings: HostSettings) -> (Computer, Invite) {
    let net = Network::create(options, settings).await.unwrap();
    let invite = net.invite().unwrap().clone();
    (Computer::new(net), invite)
}
async fn join(invite: &Invite, options: Options) -> Computer {
    let joining = Network::join(options, invite, None);
    let joined = tokio::time::timeout(WAIT, joining).await;
    Computer::new(joined.expect("no answer").unwrap())
}

/// A host and two members who all see each other.
async fn three(direct: bool) -> (Computer, Computer, Computer, Invite) {
    let (h, invite) = host(options("host"), settings()).await;
    let with = |name| Options {
        direct,
        ..options(name)
    };
    let a = join(&invite, with("ann")).await;
    let b = join(&invite, with("bob")).await;
    let way = if direct {
        Route::Direct
    } else {
        Route::Relayed
    };
    until("the members to see each other", || {
        a.route(&b) == way && b.route(&a) == way && h.route(&a) == Route::Direct
    })
    .await;
    (h, a, b, invite)
}

#[tokio::test(flavor = "multi_thread")]
async fn everybody_reaches_everybody_and_broadcasts() {
    let (h, a, b, _) = three(true).await;
    assert_eq!(h.address(), Ipv4Addr::new(10, 77, 0, 1));
    assert_eq!(a.address(), Ipv4Addr::new(10, 77, 0, 2));
    for (from, to) in [(&h, &a), (&a, &h), (&a, &b), (&b, &a), (&b, &h)] {
        reaches(from, to, b"hello").await;
    }
    for all in [
        Ipv4Addr::BROADCAST,
        Ipv4Addr::new(10, 77, 0, 255),
        Ipv4Addr::new(239, 1, 2, 3),
    ] {
        b.send(all, b"anyone?");
        assert_eq!(h.read(WAIT).as_deref(), Some(&b"anyone?"[..]));
        assert_eq!(a.read(WAIT).as_deref(), Some(&b"anyone?"[..]));
    }
    // Nothing went by way of the host, and it has no name for the sender's own packets.
    assert_eq!(b.read(SHORT), None);
    let names: Vec<_> = a.net.status().members.into_iter().map(|m| m.name).collect();
    assert_eq!(names, ["host", "bob"]);
    assert!(a.net.member(b.address()).unwrap().round_trip.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_direct_way_the_host_passes_on() {
    let (h, a, b, _) = three(false).await;
    reaches(&a, &b, b"by way of the host").await;
    reaches(&b, &a, b"and back").await;
    assert!(h.net.status().counters.relayed > 0);
    // Which it cannot read, so it never reaches the host's own computer.
    assert_eq!(h.read(SHORT), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_direct_way_falls_back_and_returns() {
    let (h, a, b, _) = three(true).await;
    reaches(&a, &b, b"direct").await;
    let before = h.net.status().counters.relayed;
    a.net.cut_direct(true);
    b.net.cut_direct(true);
    until("the relay to take over", || {
        a.route(&b) == Route::Relayed && b.route(&a) == Route::Relayed
    })
    .await;
    reaches(&a, &b, b"relayed").await;
    assert!(h.net.status().counters.relayed > before);
    a.net.cut_direct(false);
    b.net.cut_direct(false);
    until("the direct way again", || a.route(&b) == Route::Direct).await;
    reaches(&a, &b, b"direct again").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_cannot_speak_for_another() {
    let (h, a, b, _) = three(true).await;
    reaches(&a, &b, b"first").await;
    let forged = udp(h.address(), b.address(), b"I am the host");
    a.net.send_unchecked(b.address(), forged);
    let elsewhere = udp(a.address(), h.address(), b"pass this on");
    a.net.send_unchecked(b.address(), elsewhere);
    until("both to be refused", || {
        let counters = b.net.status().counters;
        counters.spoofed == 1 && counters.elsewhere == 1
    })
    .await;
    assert_eq!(b.read(SHORT), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn guarded_ports_and_floods_are_stopped() {
    let (_h, a, b, _) = three(true).await;
    reaches(&a, &b, b"first").await;
    let smb = packet::build(a.address(), b.address(), packet::TCP, &[0x80, 0, 1, 189]);
    assert!(a.tap.send(&smb));
    until("the firewall", || b.net.status().counters.firewalled == 1).await;
    b.net.allow_port(velark_lan::Protocol::Tcp, 445);
    assert!(a.tap.send(&smb));
    assert_eq!(b.tap.receive(WAIT), Some(smb));
    for _ in 0..1000 {
        a.tap.send(&udp(a.address(), Ipv4Addr::BROADCAST, b"flood"));
    }
    until("the flood to be cut", || {
        a.net.status().counters.flooded > 500
    })
    .await;
    let mut arrived = 0;
    while b.read(SHORT).is_some() {
        arrived += 1;
    }
    assert!((1..500).contains(&arrived), "{arrived}");
}

#[tokio::test(flavor = "multi_thread")]
async fn kicked_banned_and_locked_out() {
    let (h, a, b, invite) = three(true).await;
    let bob = h.key(&b);
    h.net.kick(bob);
    until("bob to be gone", || {
        h.net.member(b.address()).is_none() && a.net.member(b.address()).is_none()
    })
    .await;
    // His program may have closed its adapter already.
    b.tap.send(&udp(b.address(), a.address(), b"still here?"));
    assert_eq!(a.read(SHORT), None);

    h.net.lock(true);
    until("the lock", || h.net.status().locked).await;
    let refused = Network::join(options("cal"), &invite, None).await;
    assert!(refused.err().unwrap().to_string().contains("locked"));
    h.net.lock(false);
    let wrong = Network::join(options("cal"), &invite, Some("guess")).await;
    assert!(wrong.err().unwrap().to_string().contains("password"));

    let dir = state("banned");
    let with_state = || Options {
        state: Some(dir.clone()),
        ..options("cal")
    };
    let cal = join(&invite, with_state()).await;
    until("cal", || h.net.member(cal.address()).is_some()).await;
    h.net.ban(h.key(&cal));
    until("cal to be gone", || h.net.member(cal.address()).is_none()).await;
    let banned = Network::join(with_state(), &invite, None).await;
    assert!(banned.err().unwrap().to_string().contains("banned"));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_may_ask_first() {
    let settings = HostSettings {
        approve: true,
        ..settings()
    };
    let (mut h, invite) = host(options("host"), settings).await;
    let mut events = h.net.events().unwrap();
    for yes in [true, false] {
        let their = invite.clone();
        let joining =
            tokio::spawn(async move { Network::join(options("ann"), &their, None).await });
        let key = loop {
            let event = tokio::time::timeout(WAIT, events.recv()).await;
            if let Some(Event::JoinRequest { key, .. }) = event.unwrap() {
                break key;
            }
        };
        assert!(!joining.is_finished());
        if yes {
            h.net.approve(key);
        } else {
            h.net.deny(key);
        }
        let joined = tokio::time::timeout(WAIT, joining).await.unwrap().unwrap();
        assert_eq!(joined.is_ok(), yes);
    }
}

fn state(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("velark-lan-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_host_has_everybody_back_at_their_address() {
    let dir = state("host");
    let hosting = |bind: SocketAddr| Options {
        bind,
        state: Some(dir.clone()),
        ..options("host")
    };
    let (h, invite) = host(hosting("127.0.0.1:0".parse().unwrap()), settings()).await;
    let port = h.net.port();
    let a = join(&invite, options("ann")).await;
    let b = join(&invite, options("bob")).await;
    until("a direct way", || a.route(&b) == Route::Direct).await;
    drop(h);
    until("the loss of the host", || !a.net.status().connected).await;
    // Members that found each other stay connected without it.
    reaches(&a, &b, b"no host").await;

    let bind = SocketAddr::from(([127, 0, 0, 1], port));
    let (h, again) = host(hosting(bind), HostSettings::default()).await;
    assert_eq!(again, invite);
    until("both to return", || {
        a.net.status().connected && b.net.status().connected
    })
    .await;
    reaches(&h, &a, b"welcome back").await;
    reaches(&b, &h, b"thanks").await;
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_online_and_leaving() {
    let (h, a, b, _) = three(true).await;
    b.net.set_online(false);
    until("bob offline", || {
        a.route(&b) == Route::Offline && h.route(&b) == Route::Offline
    })
    .await;
    b.net.set_online(true);
    until("bob back", || a.route(&b) == Route::Direct).await;
    reaches(&a, &b, b"back").await;
    let address = b.address();
    b.net.leave().await;
    until("bob forgotten", || {
        h.net.member(address).is_none() && a.net.member(address).is_none()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lossy_network_still_joins_and_carries() {
    let (h, invite) = host(options("host"), settings()).await;
    h.net.lose(30);
    let a = join(&invite, options("ann")).await;
    let b = join(&invite, options("bob")).await;
    a.net.lose(30);
    b.net.lose(30);
    until("a direct way", || a.route(&b) == Route::Direct).await;
    reaches(&a, &b, b"through").await;
    reaches(&h, &b, b"too").await;
    let mut arrived = 0;
    for _ in 0..200 {
        a.send(b.address(), b"one of many");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    while b.read(SHORT).is_some() {
        arrived += 1;
    }
    // Lost packets stay lost: what runs inside repairs its own.
    assert!((60..=190).contains(&arrived), "{arrived}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rubbish_from_strangers_changes_nothing() {
    let (h, a, b, _) = three(true).await;
    let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
    let ports = [h.net.port(), a.net.port(), b.net.port()];
    let mut noise = 7u32;
    for round in 0..3000u32 {
        let mut data = vec![0; (round % 1300) as usize];
        for byte in &mut data {
            noise = noise.wrapping_mul(48271).wrapping_add(1);
            *byte = (noise >> 24) as u8;
        }
        let first = [1, 2, 3, 0x40, 0x41, 0xf0, 0xf1, 0xf2][(round % 8) as usize];
        if let Some(start) = data.first_mut() {
            *start = first;
        }
        for port in ports {
            let _ = stranger.send_to(&data, ("127.0.0.1", port));
        }
    }
    reaches(&a, &b, b"unbothered").await;
    reaches(&h, &a, b"me too").await;
    assert_eq!(h.net.status().members.len(), 2);
}

/// Only where there is no `wintun.dll`, which is the case beside the test program. With one
/// this would make a real adapter.
#[cfg(windows)]
#[test]
fn without_wintun_the_error_says_what_to_do() {
    let beside = std::env::current_exe()
        .unwrap()
        .with_file_name("wintun.dll");
    assert!(!beside.exists());
    let error = velark_lan::tun::open("velark-test", Ipv4Addr::new(10, 77, 0, 1));
    let error = error.err().unwrap().to_string();
    assert!(error.contains("wintun.net"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_is_not_there_is_given_up_on() {
    let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let invite = Invite {
        addresses: vec![silent.local_addr().unwrap()],
        key: [7; 32],
        password: "x".into(),
    };
    let started = Instant::now();
    let joined = Network::join(options("ann"), &invite, None).await;
    assert!(joined.err().unwrap().to_string().contains("no answer"));
    assert!(started.elapsed() < Duration::from_secs(40));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hub_network_shows_members_only_the_host() {
    let settings = HostSettings {
        hub: true,
        ..settings()
    };
    let (h, invite) = host(options("host"), settings).await;
    let a = join(&invite, options("ann")).await;
    let b = join(&invite, options("bob")).await;
    reaches(&h, &a, b"to ann").await;
    reaches(&b, &h, b"to the host").await;
    assert_eq!(a.net.status().members.len(), 1);
    a.send(b.address(), b"psst");
    a.send(Ipv4Addr::BROADCAST, b"anyone?");
    assert_eq!(h.read(WAIT).as_deref(), Some(&b"anyone?"[..]));
    assert_eq!(b.read(SHORT), None);
}
