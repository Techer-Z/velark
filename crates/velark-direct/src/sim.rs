//! Two independent LANs. Mappings last for the whole attempt.
use crate::{Candidate, DEADLINE, Mirror, Outcome, Punch, Side, Transmit};
use std::{net::SocketAddr, time::Duration};

const ZERO: Duration = Duration::ZERO;
const KEY: [u8; 32] = [7; 32];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Depends {
    Neither,
    Address,
    Endpoint,
}
use Depends::*;

impl Depends {
    fn matches(self, a: SocketAddr, b: SocketAddr) -> bool {
        match self {
            Neither => true,
            Address => a.ip() == b.ip(),
            Endpoint => a == b,
        }
    }
}

struct Router {
    mapping: Depends,
    filter: Depends,
    candidate: Candidate,
    public: SocketAddr,
    // Each external port records where this socket has sent from that port.
    ports: Vec<Vec<SocketAddr>>,
}

impl Router {
    fn new(id: u8, mode: (Depends, Depends), open: bool) -> Self {
        let public = ([192, 0, 2, id], 4000).into();
        let private = ([10, id, 0, 1], 3000).into();
        let mut r = Self {
            mapping: mode.0,
            public,
            filter: mode.1,
            candidate: Candidate {
                local: if open { public } else { private },
                public: None,
            },
            ports: vec![],
        };
        let server = ([203, 0, 113, 1], 7000).into();
        let mirror = Mirror::new([3; 32]);
        let observed = r.send(server);
        let query = mirror.issue(ZERO, observed).unwrap();
        let answer = mirror.receive(ZERO, r.send(server), &query).unwrap();
        assert!(r.accepts(observed, server));
        r.candidate.public = Mirror::observed(&query, &answer);
        assert_eq!(r.candidate.public, Some(public));
        r
    }

    fn send(&mut self, to: SocketAddr) -> SocketAddr {
        let index = self
            .ports
            .iter()
            .position(|sent| self.mapping.matches(sent[0], to))
            .unwrap_or(self.ports.len());
        if index == self.ports.len() {
            self.ports.push(vec![]);
        }
        if !self.ports[index].contains(&to) {
            self.ports[index].push(to);
        }
        SocketAddr::new(self.public.ip(), self.public.port() + index as u16)
    }

    fn accepts(&self, to: SocketAddr, from: SocketAddr) -> bool {
        to.ip() == self.public.ip()
            && self
                .ports
                .get(usize::from(to.port().wrapping_sub(self.public.port())))
                .is_some_and(|sent| sent.iter().any(|&a| self.filter.matches(a, from)))
    }
}

#[derive(Default)]
struct Link {
    dice: u64,
    flight: Vec<(u64, usize, SocketAddr, Transmit)>,
}

impl Link {
    fn roll(&mut self) -> u64 {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        self.dice
    }

    fn post(&mut self, routers: &mut [Router; 2], step: u64, i: usize, tx: Transmit) {
        assert_eq!(tx.local, routers[i].candidate.local);
        // Private addresses on different LANs cannot reach each other.
        if tx.to == routers[1 - i].candidate.local && Some(tx.to) != routers[1 - i].candidate.public
        {
            return;
        }
        let source = routers[i].send(tx.to);
        if self.roll() % 100 >= 20 {
            let at = step + 1 + self.roll() % 24;
            self.flight.push((at, 1 - i, source, tx));
        }
    }
}

fn simulate(mut routers: [Router; 2], seed: u64, works: bool) {
    let [a, b] = routers.each_ref().map(|r| [r.candidate]);
    let mut peers = [
        Punch::new(Side::A, KEY, &a, &b).unwrap(),
        Punch::new(Side::B, KEY, &b, &a).unwrap(),
    ];
    let mut link = Link {
        dice: seed,
        ..Link::default()
    };
    for step in 0..=DEADLINE.as_millis() as u64 / 10 {
        let now = Duration::from_millis(step * 10);
        for (i, p) in peers.iter_mut().enumerate() {
            for tx in p.tick(now) {
                link.post(&mut routers, step, i, tx);
            }
        }
        for (at, i, from, tx) in std::mem::take(&mut link.flight) {
            if at > step {
                link.flight.push((at, i, from, tx));
            } else if routers[i].accepts(tx.to, from) {
                let local = routers[i].candidate.local;
                if let Some(reply) = peers[i].receive(now, local, from, &tx.data) {
                    link.post(&mut routers, step, i, reply);
                }
            }
        }
    }
    let modes = routers.each_ref().map(|r| (r.mapping, r.filter));
    for (i, p) in peers.iter().enumerate() {
        assert_eq!(p.next_tick(), None);
        if !works {
            assert_eq!(p.outcome(), Outcome::Fallback, "{modes:?} {seed}");
            continue;
        }
        let Outcome::Direct(pair) = p.outcome() else {
            panic!("{modes:?} {seed} side {i}")
        };
        assert_eq!(pair.local, routers[i].candidate.local);
        let source = routers[i].send(pair.peer);
        assert!(routers[1 - i].accepts(pair.peer, source));
        assert_eq!(routers[1 - i].send(source), pair.peer);
    }
}

#[test]
fn router_matrix_with_loss_and_reordering() {
    let modes = [
        (Neither, Neither), // no NAT
        (Neither, Neither),
        (Neither, Address),
        (Neither, Endpoint),
        (Address, Address),
        (Endpoint, Address),
        (Endpoint, Endpoint),
    ];
    for (i, &left) in modes.iter().enumerate() {
        for (j, &right) in modes.iter().enumerate() {
            let works = i.min(j) <= 2 || i.max(j) <= 3;
            for seed in [17, 91, 317, 1201] {
                simulate(
                    [Router::new(1, left, i == 0), Router::new(2, right, j == 0)],
                    seed,
                    works,
                );
            }
        }
    }
}

#[test]
fn mapping_and_filtering_are_independent() {
    for map in [Neither, Address, Endpoint] {
        for filter in [Neither, Address, Endpoint] {
            let mut router = Router::new(1, (map, filter), false);
            let a = ([192, 0, 2, 2], 8000).into();
            let b = ([192, 0, 2, 2], 8001).into();
            let c = ([192, 0, 2, 3], 8000).into();
            let port = router.send(a);
            assert_eq!(router.accepts(port, b), filter != Endpoint);
            assert_eq!(router.accepts(port, c), filter == Neither);
            assert_eq!(router.send(b) == port, map != Endpoint);
            assert_eq!(router.send(c) == port, map == Neither);
        }
    }
}
