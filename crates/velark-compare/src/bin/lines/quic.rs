//! QUIC with Quinn. Button presses have a stream, the file another of the lowest priority.
//! Positions and voice go in datagrams, or each in a stream of its own, which repairs them until
//! they are too old.
use crate::{
    Error, Task,
    load::{CHUNK, Frames, Kind, Log, Schedule, Sender, Start, file_part},
    tcp::{client_config, server_config},
};
use quinn::{
    Endpoint, VarInt,
    congestion::BbrConfig,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::time::{sleep_until, timeout, timeout_at};

#[derive(Clone, Copy)]
pub struct Mode {
    /// A stream for each position and voice message, not a datagram.
    pub streams: bool,
    pub bbr: bool,
}

/// Room for a file on a long and fast line, as velark-native and TCP have it.
const WINDOW: u32 = 8 << 20;
/// Every UDP transport asks for the receive buffer that velark-native asks for.
pub const RECEIVE_BUFFER: usize = 1 << 21;

fn transport(mode: Mode) -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.stream_receive_window(WINDOW.into())
        // Shared by all streams. The file alone can fill its own window, but must not fill this, nor the
        // receive window of the connection, which has no limit by default.
        .send_window(2 * u64::from(WINDOW))
        .max_concurrent_uni_streams(VarInt::from_u32(1024));
    if mode.bbr {
        t.congestion_controller_factory(Arc::new(BbrConfig::default()));
    }
    Arc::new(t)
}
fn endpoint(at: SocketAddr, server: Option<quinn::ServerConfig>) -> Result<Endpoint, Error> {
    let socket = UdpSocket::bind(at)?;
    velark_sys::udp::set_receive_buffer(&socket, RECEIVE_BUFFER)?;
    let runtime = Arc::new(quinn::TokioRuntime);
    Ok(Endpoint::new(Default::default(), server, socket, runtime)?)
}

pub async fn server(task: &Task, mode: Mode, log: Arc<Mutex<Log>>) -> Result<(), Error> {
    let cert = rcgen::generate_simple_self_signed(["localhost".to_owned()])?;
    let crypto = QuicServerConfig::try_from(server_config(&cert)?)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(transport(mode));
    let endpoint = endpoint(task.address, Some(config))?;
    task.ready(cert.cert.der())?;
    while let Some(incoming) = endpoint.accept().await {
        let log = log.clone();
        // A server may use a connection at once. The client's early data arrives that way.
        let Ok((conn, _)) = incoming.accept()?.into_0rtt() else {
            return Err("no early connection".into());
        };
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    m = conn.read_datagram() => match m {
                        Ok(m) => log.lock().unwrap().arrived(&m),
                        Err(_) => return,
                    },
                    s = conn.accept_uni() => match s {
                        Ok(s) => drop(tokio::spawn(receive(s, log.clone()))),
                        Err(_) => return,
                    },
                }
            }
        });
    }
    Ok(())
}
async fn receive(mut stream: quinn::RecvStream, log: Arc<Mutex<Log>>) {
    let mut frames = Frames::default();
    // Voice that is too old ends with a reset, which is no error here.
    while let Ok(Some(chunk)) = stream.read_chunk(usize::MAX, true).await {
        if let Err(e) = frames.push(&chunk.bytes, &mut log.lock().unwrap()) {
            return eprintln!("a stream ended: {e}");
        }
    }
}

async fn client_endpoint(task: &Task, mode: Mode, early: bool) -> Result<Endpoint, Error> {
    let mut crypto = client_config(&task.wait_ready().await?)?;
    crypto.enable_early_data = early;
    let mut config = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(crypto)?));
    config.transport_config(transport(mode));
    let mut endpoint = endpoint(crate::ANY, None)?;
    endpoint.set_default_client_config(config);
    Ok(endpoint)
}

pub async fn client(task: &Task, mode: Mode) -> Result<(), Error> {
    let endpoint = client_endpoint(task, mode, false).await?;
    let conn = endpoint.connect(task.address, "localhost")?.await?;
    let mut events = conn.open_uni().await?;
    events.set_priority(2)?;
    let start = Start::now(task.length);
    let mut sender = Sender::new(&task.dir, start)?;
    let mut plan = Schedule::new(start, task.program.timed());
    let file = task.program.file().then(|| {
        let conn = conn.clone();
        tokio::spawn(async move {
            let mut file = conn.open_uni().await?;
            file.set_priority(0)?;
            let part = file_part(CHUNK);
            while Instant::now() < start.end {
                file.write_all(&part).await?;
            }
            // Kept open. What is left of it goes out behind the small messages.
            std::future::pending::<()>().await;
            Ok::<_, Error>(())
        })
    });
    while let Some(next) = plan.next() {
        sleep_until(next.into()).await;
        while let Some((kind, m)) = plan.take() {
            match kind {
                Kind::Event => events.write_all(&m).await?,
                _ if mode.streams => {
                    let priority = if kind == Kind::Position { 3 } else { 1 };
                    let stale = Instant::now() + kind.deadline();
                    tokio::spawn(message(conn.clone(), m, priority, stale));
                }
                _ => conn.send_datagram(m.into())?,
            }
        }
    }
    sleep_until((start.end + task.drain).into()).await;
    if let Some(reason) = conn.close_reason() {
        return Err(reason.into());
    }
    if file.is_some_and(|f| f.is_finished()) {
        return Err("the file stopped".into());
    }
    sender.add(plan);
    Ok(sender.finish()?)
}
async fn message(conn: quinn::Connection, m: Vec<u8>, priority: i32, stale: Instant) {
    let Ok(mut stream) = conn.open_uni().await else {
        return;
    };
    let _ = stream.set_priority(priority);
    let delivered = async {
        stream.write_all(&m).await.ok()?;
        stream.finish().ok()?;
        stream.stopped().await.ok()
    };
    if timeout_at(stale.into(), delivered).await.is_err() {
        let _ = stream.reset(0u8.into());
    }
}

/// Connections one after the other, each with one message.
pub async fn setup(task: &Task, early: bool) -> Result<(), Error> {
    let mode = Mode {
        streams: true,
        bbr: false,
    };
    let endpoint = client_endpoint(task, mode, early).await?;
    if early {
        // Tickets work once, and each connection brings new ones.
        for _ in 0..4 {
            let conn = endpoint.connect(task.address, "localhost")?.await?;
            let _ = timeout(task.drain / 10, conn.closed()).await;
        }
    }
    crate::connect_often(task, |task, _, m| {
        let endpoint = endpoint.clone();
        async move {
            let connecting = endpoint.connect(task.address, "localhost")?;
            let conn = match connecting.into_0rtt() {
                Ok((conn, accepted)) => {
                    let mut stream = conn.open_uni().await?;
                    stream.write_all(&m).await?;
                    if accepted.await {
                        return Err(conn.closed().await.into());
                    }
                    conn
                }
                Err(connecting) => connecting.await?,
            };
            let mut stream = conn.open_uni().await?;
            stream.write_all(&m).await?;
            Err(conn.closed().await.into())
        }
    })
    .await
}
