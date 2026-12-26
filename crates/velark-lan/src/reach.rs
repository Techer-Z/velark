//! Being reached from elsewhere when the computer is behind a router, in two ways that the
//! user has to ask for: a port that the router forwards, and a "door" as in velark-voice,
//! where both sides learn their address from public servers and send to each other at once.
use std::{
    fmt,
    future::Future,
    net::SocketAddr,
    pin::Pin,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};
use velark_portmap::stun;

/// How long the router keeps the port if we crash. Renewed while we run.
const LEASE: Duration = Duration::from_secs(20 * 60);
/// How often the address is asked for before and after it is known. Routers forget a port
/// that is not used for a while, often after 30 s.
const ASK_AGAIN: Duration = Duration::from_millis(500);
const KEEP: Duration = Duration::from_secs(15);

/// What happens to a forwarded port.
#[derive(Debug)]
pub enum PortNews {
    /// Others reach the port here.
    Open(SocketAddr),
    Failed(String),
}

/// What forwards a port on the router: [`Router`], or a made-up one in tests.
pub trait Mapper: fmt::Debug + Send + Sync + 'static {
    /// Forward `port` until `stop`, then take the forward away again.
    fn run(
        &self,
        port: u16,
        news: mpsc::Sender<PortNews>,
        stop: oneshot::Receiver<()>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>>;
}

/// The router of this network, asked by PCP, NAT-PMP or UPnP.
#[derive(Debug)]
pub struct Router;
impl Mapper for Router {
    fn run(
        &self,
        port: u16,
        news: mpsc::Sender<PortNews>,
        mut stop: oneshot::Receiver<()>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            let mut opening = std::pin::pin!(velark_portmap::open(port, port, LEASE));
            let (opened, stopped) = tokio::select! {
                opened = &mut opening => (opened, false),
                // Let it finish, so that what it makes can be removed.
                _ = &mut stop => (opening.await, true),
            };
            let mut mapping = match opened {
                Ok(mapping) => mapping,
                Err(e) => {
                    let _ = news.send(PortNews::Failed(e.to_string())).await;
                    return;
                }
            };
            if !stopped {
                let _ = news.send(PortNews::Open(mapping.external())).await;
                loop {
                    tokio::select! {
                        _ = &mut stop => break,
                        Some(event) = mapping.next_event() => {
                            let told = match event {
                                velark_portmap::Event::Changed(at)
                                | velark_portmap::Event::Recovered(at) => PortNews::Open(at),
                                velark_portmap::Event::Failed(e) => PortNews::Failed(e.to_string()),
                            };
                            let _ = news.send(told).await;
                        }
                    }
                }
            }
            if let Err(e) = mapping.close().await {
                eprintln!(
                    "could not close the port on your router: {e}. It closes by itself in {} \
                     minutes at most.",
                    LEASE.as_secs() / 60
                );
            }
        })
    }
}

/// What the servers have said.
#[derive(Debug, PartialEq, Eq)]
pub enum Seen {
    /// Others see this socket here.
    Public(SocketAddr),
    /// Two servers see different ports, so nobody can be told where we are.
    Shifting,
}

/// Asking public servers how our socket looks from outside.
pub struct Look {
    pub servers: Vec<SocketAddr>,
    number: [u8; 12],
    pub public: Option<SocketAddr>,
    /// Who said what, until it is known.
    told: Vec<(SocketAddr, SocketAddr)>,
    /// A new address that only one answer has named so far.
    doubt: Option<SocketAddr>,
    next: Instant,
}
impl Look {
    pub fn new(number: [u8; 12], now: Instant) -> Self {
        Self {
            servers: Vec::new(),
            number,
            public: None,
            told: Vec::new(),
            doubt: None,
            next: now,
        }
    }
    /// Hand the request to `send` for each server, if it is time.
    pub fn ask(&mut self, now: Instant, mut send: impl FnMut(&[u8], SocketAddr)) {
        if now < self.next || self.servers.is_empty() {
            return;
        }
        self.next = now
            + if self.public.is_some() {
                KEEP
            } else {
                ASK_AGAIN
            };
        let request = stun::request(&self.number);
        for &server in &self.servers {
            send(&request, server);
        }
    }
    /// A datagram from one of the servers. `usable` tells an address apart that can be one
    /// of ours.
    pub fn heard(
        &mut self,
        data: &[u8],
        from: SocketAddr,
        usable: impl Fn(SocketAddr) -> bool,
    ) -> Option<Seen> {
        let at = stun::answer(data, &self.number).filter(|&at| at.port() != 0 && usable(at))?;
        let Some(public) = self.public else {
            if self.told.iter().any(|(who, _)| *who == from) {
                return None;
            }
            self.told.push((from, at));
            if self.told.iter().any(|(_, other)| *other != at) {
                return (self.told.len() == 2).then_some(Seen::Shifting);
            }
            // With one server only, one answer has to do.
            if self.told.len() < self.servers.len().min(2) {
                return None;
            }
            self.public = Some(at);
            return Some(Seen::Public(at));
        };
        if at == public {
            self.doubt = None;
        } else if self.doubt.replace(at) == Some(at) {
            // Twice in a row, so not one server being wrong for a moment.
            self.public = Some(at);
            self.doubt = None;
            return Some(Seen::Public(at));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(number: &[u8; 12], port: u16) -> Vec<u8> {
        let mut answer = vec![1, 1, 0, 12];
        answer.extend(stun::COOKIE);
        answer.extend(number);
        let [p, q] = port.to_be_bytes();
        answer.extend([0, 1, 0, 8, 0, 1, p, q, 192, 0, 2, 7]);
        answer
    }

    #[test]
    fn two_servers_have_to_agree() {
        let servers: [SocketAddr; 2] = ["192.0.2.1:1", "192.0.2.2:1"].map(|a| a.parse().unwrap());
        for (second, expected) in [
            (5, Seen::Public("192.0.2.7:5".parse().unwrap())),
            (6, Seen::Shifting),
        ] {
            let mut look = Look::new([3; 12], Instant::now());
            look.servers = servers.to_vec();
            let any = |_| true;
            assert_eq!(look.heard(&said(&[4; 12], 5), servers[0], any), None);
            assert_eq!(look.heard(&said(&[3; 12], 5), servers[0], any), None);
            assert_eq!(look.heard(&said(&[3; 12], 5), servers[0], any), None);
            let got = look.heard(&said(&[3; 12], second), servers[1], any);
            assert_eq!(got, Some(expected));
        }
    }
}
