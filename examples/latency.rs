use std::time::{Duration, Instant};
use velark::{metrics::Latencies, tls::Error};
const SIZE: usize = 256;
const WARMUP: usize = 50;
const N: usize = 1000;
fn payload(i: usize) -> [u8; SIZE] {
    let mut p = [0x55; SIZE];
    p[..8].copy_from_slice(&(i as u64).to_be_bytes());
    p
}
fn report(name: &str, samples: &[Duration]) {
    if csv() {
        for (i, d) in samples.iter().enumerate() {
            println!("{name},{i},{}", d.as_nanos());
        }
    }
    let mut l = Latencies::new(N);
    for d in samples {
        l.record(*d)
    }
    let p = l.report().expect("nonempty run");
    eprintln!(
        "{name} n={} p50={:?} p95={:?} p99={:?}",
        p.samples, p.p50, p.p95, p.p99
    );
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    tokio::time::timeout(Duration::from_secs(60), run()).await?
}
async fn run() -> Result<(), Error> {
    if csv() {
        println!("transport,sample,rtt_ns");
    }
    use tokio::net::UdpSocket;
    let a = UdpSocket::bind("127.0.0.1:0").await?;
    let b = UdpSocket::bind("127.0.0.1:0").await?;
    a.connect(b.local_addr()?).await?;
    b.connect(a.local_addr()?).await?;
    let mut buf = [0; SIZE + 1];
    let mut samples = Vec::with_capacity(N);
    for i in 0..N + WARMUP {
        let data = payload(i);
        let start = Instant::now();
        a.send(&data).await?;
        let n = b.recv(&mut buf).await?;
        b.send(&buf[..n]).await?;
        let n = a.recv(&mut buf).await?;
        let elapsed = start.elapsed();
        assert_eq!(&buf[..n], data);
        if i >= WARMUP {
            samples.push(elapsed)
        }
    }
    report("udp", &samples);
    direct().await?;
    framed().await?;
    Ok(())
}
mod support;
async fn direct() -> Result<(), Error> {
    let (a, b) = support::pair().await?;
    let mut samples = Vec::with_capacity(N);
    for i in 0..N + WARMUP {
        let data = payload(i);
        let start = Instant::now();
        a.send_datagram(bytes::Bytes::copy_from_slice(&data))?;
        b.send_datagram(b.read_datagram().await?)?;
        let reply = a.read_datagram().await?;
        let elapsed = start.elapsed();
        assert_eq!(reply.as_ref(), data);
        if i >= WARMUP {
            samples.push(elapsed)
        }
    }
    report("quinn", &samples);
    Ok(())
}
async fn framed() -> Result<(), Error> {
    use velark::{
        session::{Event, split},
        wire::Mode,
    };
    let (a, b) = support::pair().await?;
    let (mut at, mut ar) = split(a);
    let (mut bt, mut br) = split(b);
    let mut samples = Vec::with_capacity(N);
    for i in 0..N + WARMUP {
        let data = payload(i);
        let start = Instant::now();
        at.send(1, Mode::Latest, &data)?;
        let Event::Data(m) = br.recv().await? else {
            return Err("bad request".into());
        };
        bt.send(1, Mode::Latest, &m.payload)?;
        let Event::Data(reply) = ar.recv().await? else {
            return Err("bad reply".into());
        };
        let elapsed = start.elapsed();
        assert_eq!(reply.payload.as_ref(), data);
        if i >= WARMUP {
            samples.push(elapsed)
        }
    }
    report("velark", &samples);
    Ok(())
}
fn csv() -> bool {
    std::env::args().any(|arg| arg == "--csv")
}
