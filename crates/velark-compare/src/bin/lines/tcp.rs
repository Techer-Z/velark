//! TCP with TLS 1.3, once with one connection for everything and once with one per kind of data.
//! Both without Nagle's algorithm. The congestion control and how much unsent data the kernel
//! takes are settings of the network namespace, see `tests/lines.sh`.
use crate::{
    Error, Task,
    load::{CHUNK, Frames, Kind, Log, Schedule, Sender, Start, TIMED, file_part},
};
use quinn::rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection,
    crypto::{CryptoProvider, ring},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    version::TLS13,
};
use std::{
    io::{self, IoSlice, Read, Write},
    sync::{Arc, Mutex},
};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::{Instant, sleep_until, timeout_at},
};

/// Lets rustls write to a socket that Tokio waits for.
struct Out<'a>(&'a TcpStream);
impl Write for Out<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.try_write(data)
    }
    fn write_vectored(&mut self, parts: &[IoSlice<'_>]) -> io::Result<usize> {
        self.0.try_write_vectored(parts)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn quiet<T>(r: io::Result<T>) -> io::Result<Option<T>> {
    match r {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
        r => r.map(Some),
    }
}

/// It prefers AES-256-GCM, which velark-native uses. Like velark-native and Quinn as built here, it
/// has no key exchange that withstands quantum computers, which its deprecation is about.
#[expect(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}
pub fn server_config(cert: &rcgen::CertifiedKey<rcgen::KeyPair>) -> Result<ServerConfig, Error> {
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    let mut config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key.into())?;
    // Only a client that comes back and asks for it sends early.
    config.max_early_data_size = u32::MAX;
    Ok(config)
}
pub fn client_config(cert: &[u8]) -> Result<ClientConfig, Error> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert.to_vec()))?;
    Ok(ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&TLS13])?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

pub async fn server(task: &Task, log: Arc<Mutex<Log>>) -> Result<(), Error> {
    let cert = rcgen::generate_simple_self_signed(["localhost".to_owned()])?;
    let config = Arc::new(server_config(&cert)?);
    let listener = TcpListener::bind(task.address).await?;
    task.ready(cert.cert.der())?;
    loop {
        let (tcp, _) = listener.accept().await?;
        let (tls, log) = (ServerConnection::new(config.clone())?, log.clone());
        tokio::spawn(async move {
            if let Err(e) = receive(tcp, tls, log).await {
                eprintln!("a connection ended: {e}");
            }
        });
    }
}

async fn receive(
    tcp: TcpStream,
    mut tls: ServerConnection,
    log: Arc<Mutex<Log>>,
) -> Result<(), Error> {
    tcp.set_nodelay(true)?;
    // Given a socket, rustls would ask for 4 kB at a time.
    let mut wire = vec![0; 256 * 1024];
    let mut plain = vec![0; 64 * 1024];
    let mut frames = Frames::default();
    loop {
        tcp.readable().await?;
        let Some(n) = quiet(tcp.try_read(&mut wire))? else {
            continue;
        };
        if n == 0 {
            return Ok(());
        }
        let mut rest = &wire[..n];
        while !rest.is_empty() {
            tls.read_tls(&mut rest)?;
            tls.process_new_packets()?;
            let mut log = log.lock().unwrap();
            if let Some(mut early) = tls.early_data() {
                while let n @ 1.. = early.read(&mut plain)? {
                    frames.push(&plain[..n], &mut log)?;
                }
            }
            while let Some(n @ 1..) = quiet(tls.reader().read(&mut plain))? {
                frames.push(&plain[..n], &mut log)?;
            }
        }
        while tls.wants_write() {
            if quiet(tls.write_tls(&mut Out(&tcp)))?.is_none() {
                tcp.writable().await?;
            }
        }
    }
}

struct Line {
    tcp: TcpStream,
    tls: ClientConnection,
}
impl Line {
    /// `early` goes with the handshake if the server gave a ticket for that before.
    async fn open(
        task: &Task,
        config: &Arc<ClientConfig>,
        early: Option<&[u8]>,
    ) -> Result<Self, Error> {
        let mut tls = ClientConnection::new(config.clone(), "localhost".try_into()?)?;
        tls.set_buffer_limit(None);
        let mut left = early;
        if let (Some(m), Some(mut out)) = (early, tls.early_data()) {
            out.write_all(m)?;
            left = None;
        }
        let tcp = TcpStream::connect(task.address).await?;
        tcp.set_nodelay(true)?;
        let mut line = Self { tcp, tls };
        while line.tls.is_handshaking() {
            line.write()?;
            line.wait().await?;
        }
        if early.is_some() && left.is_none() && !line.tls.is_early_data_accepted() {
            left = early;
        }
        if let Some(m) = left {
            line.tls.writer().write_all(m)?;
        }
        line.write()?;
        Ok(line)
    }
    /// Hand over as much as the kernel takes.
    fn write(&mut self) -> io::Result<()> {
        while self.tls.wants_write() {
            if quiet(self.tls.write_tls(&mut Out(&self.tcp)))?.is_none() {
                break;
            }
        }
        Ok(())
    }
    /// Until something arrives, or there is room again for what waits. Cancel safe.
    async fn wait(&mut self) -> Result<(), Error> {
        let mut buf = [0; 4096];
        tokio::select! {
            r = self.tcp.writable(), if self.tls.wants_write() => r?,
            r = self.tcp.readable() => {
                r?;
                if let Some(n) = quiet(self.tcp.try_read(&mut buf))? {
                    if n == 0 {
                        return Err("the server closed the connection".into());
                    }
                    let mut rest = &buf[..n];
                    while !rest.is_empty() {
                        self.tls.read_tls(&mut rest)?;
                        self.tls.process_new_packets()?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Send these kinds until the end, small messages first, then wait for what is under way.
    async fn run(
        mut self,
        task: Task,
        start: Start,
        kinds: &'static [Kind],
        file: bool,
    ) -> Result<Schedule, Error> {
        let mut plan = Schedule::new(start, kinds);
        // Encrypted data cannot be overtaken, so beside a game only one small part of the file waits
        // here. A file alone goes in larger calls, which cost less.
        let (part, burst) = if task.program.timed().is_empty() {
            (file_part(CHUNK), 16)
        } else {
            (file_part(4096), 1)
        };
        loop {
            while let Some((_, m)) = plan.take() {
                self.tls.writer().write_all(&m)?;
            }
            let sending = file && Instant::now() < start.end.into();
            if sending && !self.tls.wants_write() {
                for _ in 0..burst {
                    self.tls.writer().write_all(&part)?;
                }
            }
            self.write()?;
            if sending && !self.tls.wants_write() {
                // Let the other connections have a turn.
                tokio::task::yield_now().await;
                continue;
            }
            let next = match plan.next() {
                Some(next) => next.into(),
                None if Instant::now() < start.end.into() => start.end.into(),
                None => break,
            };
            tokio::select! {
                () = sleep_until(next) => {}
                r = self.wait() => r?,
            }
        }
        let end = Instant::from_std(start.end) + task.drain;
        while let Ok(r) = timeout_at(end, self.wait()).await {
            r?;
            self.write()?;
        }
        Ok(plan)
    }
}

pub async fn client(task: &Task, one: bool) -> Result<(), Error> {
    let config = Arc::new(client_config(&task.wait_ready().await?)?);
    // What each connection carries.
    let mut parts: Vec<(&'static [Kind], bool)> = Vec::new();
    if one || task.program.timed().is_empty() {
        parts.push((task.program.timed(), task.program.file()));
    } else {
        parts.extend(TIMED.chunks(1).map(|kind| (kind, false)));
        if task.program.file() {
            parts.push((&[], true));
        }
    }
    let mut lines = Vec::new();
    for _ in &parts {
        lines.push(Line::open(task, &config, None).await?);
    }
    let start = Start::now(task.length);
    let mut sender = Sender::new(&task.dir, start)?;
    let mut running = JoinSet::new();
    for (line, (kinds, file)) in lines.into_iter().zip(parts) {
        running.spawn(line.run(task.clone(), start, kinds, file));
    }
    while let Some(plan) = running.join_next().await {
        sender.add(plan??);
    }
    Ok(sender.finish()?)
}

/// Connections one after the other, each with one message.
pub async fn setup(task: &Task, early: bool) -> Result<(), Error> {
    let mut config = client_config(&task.wait_ready().await?)?;
    config.enable_early_data = early;
    let config = Arc::new(config);
    if early {
        // Tickets work once, and each connection brings new ones.
        for _ in 0..4 {
            let mut line = Line::open(task, &config, None).await?;
            let _ = timeout_at(Instant::now() + task.drain / 10, async {
                loop {
                    line.wait().await?;
                }
                #[expect(unreachable_code)]
                Ok::<_, Error>(())
            })
            .await;
        }
    }
    crate::connect_often(task, |task, _, m| {
        let config = config.clone();
        async move {
            let mut line = Line::open(&task, &config, Some(&m)).await?;
            loop {
                line.wait().await?;
                line.write()?;
            }
        }
    })
    .await
}
