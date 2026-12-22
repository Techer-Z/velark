//! UDP drivers for [`Endpoint`]. Neither spawns tasks or threads: protocol
//! timers advance only while the application is polling, so poll continuously.
//!
//! A datagram the kernel refuses to take is treated like one lost in transit.
use crate::{
    CloseReason, Config, ConnId, Endpoint, Event, MAX_DATAGRAM, PublicKey, SendError, Sent,
};
use std::{
    io::{self, ErrorKind},
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

fn invalid(e: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, e)
}
fn refused(reason: CloseReason) -> io::Error {
    io::Error::new(
        ErrorKind::ConnectionRefused,
        format!("handshake failed: {reason:?}"),
    )
}

/// Default silence before a client tries another socket.
const REBIND_AFTER: Duration = Duration::from_secs(1);
/// Below this, ordinary jitter would look like a lost network.
const MIN_REBIND: Duration = Duration::from_millis(100);
/// Longest wait between tries, as a multiple of the first.
const REBIND_BACKOFF: u32 = 8;

/// Decides when a client should abandon its socket, because a socket stays tied
/// to the network that was active when it was connected.
struct Rebind {
    after: Option<Duration>,
    last: Option<Instant>,
    factor: u32,
}
impl Rebind {
    fn new(local: SocketAddr) -> Self {
        Self {
            // A fixed port was chosen for a reason, so do not abandon it unasked.
            after: (local.port() == 0).then_some(REBIND_AFTER),
            last: None,
            factor: 1,
        }
    }
    /// When to rebind if silence lasts since `since`.
    fn due(&mut self, since: Option<Instant>) -> Option<Instant> {
        let (after, since) = (self.after?, since?);
        if self.last.is_some_and(|t| t < since) {
            // Something arrived after the last rebind, so that one worked.
            self.last = None;
            self.factor = 1;
        }
        let from = self.last.unwrap_or(since);
        from.checked_add(after.checked_mul(self.factor)?)
    }
    fn done(&mut self, now: Instant) {
        if self.last.replace(now).is_some() {
            self.factor = (self.factor * 2).min(REBIND_BACKOFF);
        }
    }
}

/// Buffers and state shared by both drivers.
struct Core {
    endpoint: Endpoint,
    /// Set when the UDP socket is connected, which saves a route lookup per send.
    remote: Option<SocketAddr>,
    /// The dialed session.
    session: Option<ConnId>,
    local: SocketAddr,
    rebind: Rebind,
    /// One byte larger than any valid datagram so oversize input is noticed.
    rx: Box<[u8; MAX_DATAGRAM + 1]>,
    tx: Box<[u8; MAX_DATAGRAM]>,
}
impl Core {
    fn new(config: Config, local: SocketAddr) -> io::Result<Self> {
        Ok(Self {
            endpoint: Endpoint::new(Instant::now(), config).map_err(invalid)?,
            remote: None,
            session: None,
            local,
            rebind: Rebind::new(local),
            rx: Box::new([0; MAX_DATAGRAM + 1]),
            tx: Box::new([0; MAX_DATAGRAM]),
        })
    }
    fn dial(&mut self, peer: PublicKey) -> io::Result<ConnId> {
        let addr = self.remote.ok_or(ErrorKind::NotConnected)?;
        let id = self
            .endpoint
            .connect(Instant::now(), addr, peer)
            .ok_or_else(|| io::Error::other("cannot start handshake"))?;
        self.session = Some(id);
        Ok(id)
    }
    /// When silence will have lasted long enough to try another socket.
    fn rebind_at(&mut self) -> Option<Instant> {
        self.rebind
            .due(self.endpoint.unanswered_since(self.session?))
    }
    fn rebound(&mut self) -> Instant {
        let now = Instant::now();
        if let Some(id) = self.session {
            self.endpoint.path_changed(now, id);
        }
        now
    }
    /// The next time anything needs attention.
    fn deadline(&mut self) -> Option<Instant> {
        let (a, b) = (self.endpoint.next_timeout(), self.rebind_at());
        a.into_iter().chain(b).min()
    }
    /// Run due timers. Flush afterwards, which also resumes a cancelled flush.
    fn timers(&mut self, sink: &mut impl FnMut(Event<'_>)) -> Instant {
        let now = Instant::now();
        if self.endpoint.next_timeout().is_some_and(|t| t <= now) {
            self.endpoint.on_timeout(now, sink);
        }
        now
    }
}

/// Blocking driver over a standard UDP socket.
pub struct Socket {
    core: Core,
    socket: UdpSocket,
    busy: bool,
    timeout: Option<Duration>,
}
impl Socket {
    /// Accept sessions on `local`.
    pub fn listen(local: SocketAddr, config: Config) -> io::Result<Self> {
        Ok(Self {
            core: Core::new(config, local)?,
            socket: UdpSocket::bind(local)?,
            busy: false,
            timeout: None,
        })
    }
    /// Bind `local` and establish a session with the holder of `peer` at `remote`.
    pub fn connect(
        local: SocketAddr,
        remote: SocketAddr,
        peer: PublicKey,
        config: Config,
    ) -> io::Result<(Self, ConnId)> {
        let mut this = Self::listen(local, config)?;
        this.socket.connect(remote)?;
        this.core.remote = Some(remote);
        let id = this.core.dial(peer)?;
        this.flush(Instant::now());
        let mut outcome = None;
        while outcome.is_none() {
            this.poll(Duration::from_secs(1), |e| match e {
                Event::Connected { .. } => outcome = Some(Ok(id)),
                Event::Closed { reason, .. } => outcome = Some(Err(refused(reason))),
                Event::Message { .. } => {}
            })?;
        }
        outcome.unwrap_or_else(|| Err(ErrorKind::TimedOut.into()))?;
        Ok((this, id))
    }
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }
    pub fn endpoint(&mut self) -> &mut Endpoint {
        &mut self.core.endpoint
    }
    /// Spin instead of sleeping: [`Socket::poll`] then returns at once when idle.
    /// Lowest latency, at the cost of a full CPU core.
    pub fn set_busy_poll(&mut self, busy: bool) -> io::Result<()> {
        self.socket.set_nonblocking(busy)?;
        self.busy = busy;
        Ok(())
    }

    /// Move a dialed session to a new socket bound to `local`, for example
    /// after the device changed networks. The server follows after one round
    /// trip and unacknowledged reliable data is sent again. Use
    /// `0.0.0.0:0` or `[::]:0` to let the system choose. On error the old
    /// socket stays in use.
    pub fn rebind(&mut self, local: SocketAddr) -> io::Result<()> {
        let remote = self.core.remote.ok_or(ErrorKind::NotConnected)?;
        let socket = UdpSocket::bind(local)?;
        socket.connect(remote)?;
        socket.set_nonblocking(self.busy)?;
        self.socket = socket;
        self.timeout = None;
        let now = self.core.rebound();
        self.flush(now);
        Ok(())
    }
    /// Rebind by itself once the server has been silent for this long while
    /// owing a reply, then with backoff. `None` disables it. Clients that
    /// bind port 0 start with one second, others with `None`.
    pub fn set_auto_rebind(&mut self, after: Option<Duration>) {
        self.core.rebind.after = after.map(|a| a.max(MIN_REBIND));
    }
    fn rebind_if_silent(&mut self, now: Instant) {
        if self.core.rebind_at().is_some_and(|t| t <= now) {
            self.core.rebind.done(now);
            // Without any network this fails, and the next try comes later.
            let _ = self.rebind(self.core.local);
        }
    }

    fn transmit(&self, n: usize, to: SocketAddr) {
        let data = &self.core.tx[..n];
        let result = match self.core.remote {
            Some(_) => self.socket.send(data),
            None => self.socket.send_to(data, to),
        };
        lossy(result);
    }
    fn flush(&mut self, now: Instant) {
        while let Some((n, to)) = self.core.endpoint.poll_transmit(now, &mut self.core.tx) {
            self.transmit(n, to);
        }
    }

    /// Send a message now if congestion control allows, else queue it.
    pub fn send(&mut self, id: ConnId, channel: u8, payload: &[u8]) -> io::Result<()> {
        let now = Instant::now();
        match self
            .core
            .endpoint
            .send(now, id, channel, payload, &mut self.core.tx)
            .map_err(send_error)?
        {
            (Sent::Datagram(n), to) => self.transmit(n, to),
            (Sent::Queued, _) => self.flush(now),
        }
        Ok(())
    }

    /// End a session and tell the peer.
    pub fn close(&mut self, id: ConnId, code: u16) -> io::Result<()> {
        self.core.endpoint.close(id, code);
        self.flush(Instant::now());
        Ok(())
    }

    /// Wait up to `wait` for one datagram or timer and hand its events to `sink`.
    pub fn poll(&mut self, wait: Duration, mut sink: impl FnMut(Event<'_>)) -> io::Result<()> {
        let now = self.core.timers(&mut sink);
        self.rebind_if_silent(now);
        if !self.busy {
            self.flush(now);
            let until = self
                .core
                .deadline()
                .map_or(wait, |t| wait.min(t.saturating_duration_since(now)));
            self.set_timeout(until)?;
        }
        let (n, from) = match self.receive() {
            Ok(got) => got,
            Err(e) if is_quiet(e.kind()) => {
                let now = self.core.timers(&mut sink);
                self.flush(now);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let now = Instant::now();
        let c = &mut self.core;
        if let Some(n) = c
            .endpoint
            .receive(now, from, &mut c.rx[..n], &mut c.tx, sink)
        {
            self.transmit(n, from);
        }
        self.flush(now);
        Ok(())
    }
    fn receive(&mut self) -> io::Result<(usize, SocketAddr)> {
        let rx = &mut self.core.rx[..];
        match self.core.remote {
            Some(from) => Ok((self.socket.recv(rx)?, from)),
            None => self.socket.recv_from(rx),
        }
    }
    /// Round down to a power of two milliseconds so the timeout rarely changes.
    /// Waking early is harmless, and each change costs a system call.
    fn set_timeout(&mut self, until: Duration) -> io::Result<()> {
        let ms = (until.as_millis() as u64).clamp(1, 1 << 16);
        let wanted = Duration::from_millis(1 << ms.ilog2());
        if self.timeout.is_none_or(|t| wanted < t || wanted >= t * 4) {
            self.socket.set_read_timeout(Some(wanted))?;
            self.timeout = Some(wanted);
        }
        Ok(())
    }
}

fn send_error(e: SendError) -> io::Error {
    let kind = match e {
        SendError::NotConnected => ErrorKind::NotConnected,
        SendError::Full => ErrorKind::WouldBlock,
        SendError::UnknownChannel | SendError::TooLarge => ErrorKind::InvalidInput,
    };
    io::Error::new(kind, e)
}
/// A failed send counts as packet loss, whatever the error. Its destination may be
/// a spoofed source address the kernel refuses, which must not stop a server.
fn lossy(_: io::Result<usize>) {}
/// ICMP errors are unauthenticated hints. They must not end a session.
fn is_quiet(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::WouldBlock
            | ErrorKind::TimedOut
            | ErrorKind::Interrupted
            | ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
            | ErrorKind::NetworkDown
    )
}

#[cfg(feature = "tokio")]
pub use self::with_tokio::AsyncSocket;

#[cfg(feature = "tokio")]
mod with_tokio {
    use super::*;
    use crate::batch::Batch;
    use std::{future::Future, future::poll_fn, pin::Pin, task::Poll};
    use tokio::time::Sleep;

    /// Tokio driver. One task owns it; there is no hand-off between tasks to wait for.
    pub struct AsyncSocket {
        core: Core,
        socket: tokio::net::UdpSocket,
        batch: Batch,
        sleep: Pin<Box<Sleep>>,
    }
    impl AsyncSocket {
        /// Accept sessions on `local`.
        pub async fn listen(local: SocketAddr, config: Config) -> io::Result<Self> {
            let socket = tokio::net::UdpSocket::bind(local).await?;
            Ok(Self {
                core: Core::new(config, local)?,
                batch: Batch::new(&socket)?,
                socket,
                sleep: Box::pin(tokio::time::sleep(Duration::ZERO)),
            })
        }
        /// Bind `local` and establish a session with the holder of `peer` at `remote`.
        pub async fn connect(
            local: SocketAddr,
            remote: SocketAddr,
            peer: PublicKey,
            config: Config,
        ) -> io::Result<(Self, ConnId)> {
            let mut this = Self::listen(local, config).await?;
            this.socket.connect(remote).await?;
            this.core.remote = Some(remote);
            let id = this.core.dial(peer)?;
            this.flush(Instant::now()).await;
            let mut outcome = None;
            while outcome.is_none() {
                this.recv(|e| match e {
                    Event::Connected { .. } => outcome = Some(Ok(id)),
                    Event::Closed { reason, .. } => outcome = Some(Err(refused(reason))),
                    Event::Message { .. } => {}
                })
                .await?;
            }
            outcome.unwrap_or_else(|| Err(ErrorKind::TimedOut.into()))?;
            Ok((this, id))
        }
        pub fn local_addr(&self) -> io::Result<SocketAddr> {
            self.socket.local_addr()
        }
        pub fn endpoint(&mut self) -> &mut Endpoint {
            &mut self.core.endpoint
        }

        /// Move a dialed session to a new socket bound to `local`, for example
        /// after the device changed networks. The server follows after one round
        /// trip and unacknowledged reliable data is sent again. Use
        /// `0.0.0.0:0` or `[::]:0` to let the system choose. On error the old
        /// socket stays in use.
        pub async fn rebind(&mut self, local: SocketAddr) -> io::Result<()> {
            let remote = self.core.remote.ok_or(ErrorKind::NotConnected)?;
            let socket = tokio::net::UdpSocket::bind(local).await?;
            socket.connect(remote).await?;
            // Its options belong to one socket. A datagram it still held counts as lost.
            self.batch = Batch::new(&socket)?;
            self.socket = socket;
            let now = self.core.rebound();
            self.flush(now).await;
            Ok(())
        }
        /// Rebind by itself once the server has been silent for this long while
        /// owing a reply, then with backoff. `None` disables it. Clients that
        /// bind port 0 start with one second, others with `None`.
        pub fn set_auto_rebind(&mut self, after: Option<Duration>) {
            self.core.rebind.after = after.map(|a| a.max(MIN_REBIND));
        }
        async fn rebind_if_silent(&mut self, now: Instant) {
            if self.core.rebind_at().is_some_and(|t| t <= now) {
                self.core.rebind.done(now);
                // Without any network this fails, and the next try comes later.
                let _ = self.rebind(self.core.local).await;
            }
        }

        async fn transmit(&self, n: usize, to: SocketAddr) {
            let data = &self.core.tx[..n];
            lossy(match self.core.remote {
                Some(_) => self.socket.send(data).await,
                None => self.socket.send_to(data, to).await,
            })
        }
        async fn flush(&mut self, now: Instant) {
            let Self {
                core,
                socket,
                batch,
                ..
            } = self;
            let connected = core.remote.is_some();
            batch
                .flush(now, &mut core.endpoint, socket, connected)
                .await;
        }

        /// Send a message now if congestion control allows, else queue it.
        /// Cancelling this future may lose the message on an unreliable channel.
        pub async fn send(&mut self, id: ConnId, channel: u8, payload: &[u8]) -> io::Result<()> {
            let now = Instant::now();
            match self
                .core
                .endpoint
                .send(now, id, channel, payload, &mut self.core.tx)
                .map_err(send_error)?
            {
                (Sent::Datagram(n), to) => self.transmit(n, to).await,
                (Sent::Queued, _) => self.flush(now).await,
            }
            Ok(())
        }

        /// End a session and tell the peer.
        pub async fn close(&mut self, id: ConnId, code: u16) -> io::Result<()> {
            self.core.endpoint.close(id, code);
            self.flush(Instant::now()).await;
            Ok(())
        }

        /// Wait for datagrams or a timer and hand their events to `sink`. One call takes
        /// everything that has arrived, up to a limit, so expect several events.
        ///
        /// Cancel safe: events are delivered as soon as datagrams are taken from
        /// the kernel. Use it in `tokio::select!` with application work.
        pub async fn recv(&mut self, mut sink: impl FnMut(Event<'_>)) -> io::Result<()> {
            let now = self.core.timers(&mut sink);
            self.rebind_if_silent(now).await;
            self.flush(now).await;
            let Self {
                core,
                socket,
                batch,
                sleep,
            } = self;
            let deadline = core.deadline();
            let ready = poll_fn(|cx| {
                if let Poll::Ready(result) = socket.poll_recv_ready(cx) {
                    return Poll::Ready(result.map(|()| true));
                }
                let Some(at) = deadline.map(tokio::time::Instant::from_std) else {
                    return Poll::Pending;
                };
                // An earlier pending wake-up is harmless, so avoid touching the timer.
                if sleep.is_elapsed() || sleep.deadline() > at {
                    sleep.as_mut().reset(at);
                }
                sleep.as_mut().poll(cx).map(|()| Ok(false))
            })
            .await?;
            if !ready {
                let now = self.core.timers(&mut sink);
                self.flush(now).await;
                return Ok(());
            }
            let mut now = None;
            let result = batch.receive(socket, |from, datagram| {
                let now = *now.get_or_insert_with(Instant::now);
                // The peer may be dialed by an address it does not answer from, such as
                // the wildcard. The kernel already checked the source.
                let from = core.remote.unwrap_or(from);
                let reply = core
                    .endpoint
                    .receive(now, from, datagram, &mut core.tx, &mut sink);
                if let Some(n) = reply {
                    // Only handshakes are answered here. A full buffer loses one.
                    lossy(socket.try_send_to(&core.tx[..n], from));
                }
            });
            match result {
                Err(e) if !is_quiet(e.kind()) => return Err(e),
                _ => {}
            }
            if let Some(now) = now {
                self.flush(now).await;
            }
            Ok(())
        }
    }
}
