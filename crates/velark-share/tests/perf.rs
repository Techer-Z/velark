//! What the share costs, against the same programs talking straight to each other.
//! `cargo test --release -p velark-share --test perf -- --ignored --nocapture`
//!
//! The service and its client use plain blocking sockets. Host and guest each run on a thread
//! of their own, as two programs would. All of it is on loopback.
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use velark_share::{Guest, Host, HostConfig, Identity, JoinConfig};

const LOCAL: &str = "127.0.0.1:0";
const ROUNDS: usize = 20_000;
const BYTES: usize = 512 << 20;

fn run<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> thread::JoinHandle<T> {
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(work)
    })
}

/// Where the guest listens for a share of these services. It runs until the test ends.
fn share(tcp: SocketAddr, udp: SocketAddr) -> (SocketAddr, SocketAddr) {
    let (invite, invited) = mpsc::channel();
    run(async move {
        let mut config = HostConfig::new(Identity::generate().unwrap());
        config.listen = LOCAL.parse().unwrap();
        (config.tcp, config.udp) = (Some(tcp), Some(udp));
        let host = Host::start(config).await.unwrap();
        invite.send(host.invite().await.unwrap()).unwrap();
        std::future::pending::<()>().await;
    });
    let invite = invited.recv().unwrap();
    let (at, listening) = mpsc::channel();
    run(async move {
        let mut config = JoinConfig::default();
        (config.tcp_port, config.udp_port) = (Some(0), Some(0));
        let guest = Guest::join(invite, config).await.unwrap();
        let addrs = (guest.tcp_addr().unwrap(), guest.udp_addr().unwrap());
        at.send(addrs).unwrap();
        std::future::pending::<()>().await;
    });
    listening.recv().unwrap()
}

/// Median and 99th percentile of a datagram there and back, in microseconds.
fn round_trips(to: SocketAddr, size: usize) -> (f64, f64) {
    let socket = UdpSocket::bind(LOCAL).unwrap();
    socket.connect(to).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let data = vec![7; size];
    let mut back = vec![0; 65536];
    let mut times: Vec<_> = (0..ROUNDS + 500)
        .map(|_| {
            let start = Instant::now();
            socket.send(&data).unwrap();
            assert_eq!(socket.recv(&mut back).unwrap(), size);
            start.elapsed()
        })
        .skip(500)
        .collect();
    times.sort();
    let us = |i: usize| times[i].as_secs_f64() * 1e6;
    (us(ROUNDS / 2), us(ROUNDS * 99 / 100))
}

/// MiB per second that the service has received, over `flows` connections.
fn throughput(to: SocketAddr, flows: usize) -> f64 {
    let start = Instant::now();
    let all: Vec<_> = (0..flows)
        .map(|_| {
            thread::spawn(move || {
                let mut stream = TcpStream::connect(to).unwrap();
                stream.set_nodelay(true).unwrap();
                let data = vec![3; 64 * 1024];
                for _ in 0..BYTES / flows / data.len() {
                    stream.write_all(&data).unwrap();
                }
                stream.shutdown(std::net::Shutdown::Write).unwrap();
                let mut done = [0];
                stream.read_exact(&mut done).unwrap();
            })
        })
        .collect();
    all.into_iter().for_each(|t| t.join().unwrap());
    (BYTES >> 20) as f64 / start.elapsed().as_secs_f64()
}

#[test]
#[ignore = "a measurement, for a release build"]
fn what_the_share_costs() {
    let listener = TcpListener::bind(LOCAL).unwrap();
    let tcp = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            thread::spawn(move || {
                let mut buffer = vec![0; 64 * 1024];
                while stream.read(&mut buffer).unwrap() > 0 {}
                stream.write_all(&[1]).unwrap();
            });
        }
    });
    let socket = UdpSocket::bind(LOCAL).unwrap();
    let udp = socket.local_addr().unwrap();
    thread::spawn(move || {
        let mut buffer = vec![0; 65536];
        loop {
            if let Ok((n, from)) = socket.recv_from(&mut buffer) {
                let _ = socket.send_to(&buffer[..n], from);
            }
        }
    });
    let (shared_tcp, shared_udp) = share(tcp, udp);

    for size in [100, 1200, 8000] {
        let (median, high) = round_trips(udp, size);
        println!("UDP {size:>5} B round trip, direct: median {median:.1} us, p99 {high:.1} us");
        let (median, high) = round_trips(shared_udp, size);
        println!("UDP {size:>5} B round trip, shared: median {median:.1} us, p99 {high:.1} us");
    }
    for flows in [1, 8] {
        let direct = throughput(tcp, flows);
        println!("TCP {flows} flow(s), direct: {direct:.0} MiB/s");
        let shared = throughput(shared_tcp, flows);
        println!("TCP {flows} flow(s), shared: {shared:.0} MiB/s");
    }
}
