//! What the tunnel adds on one computer: two members on 127.0.0.1 with adapters of memory.
//! `cargo run --release -p velark-lan --example bench`
use std::{
    net::Ipv4Addr,
    sync::Arc,
    time::{Duration, Instant},
};
use velark_lan::{
    HostSettings, MTU, Network, Options, Route,
    device::{Tap, memory},
    packet,
};

const PINGS: usize = 5000;
const BLAST: Duration = Duration::from_secs(3);

fn options(direct: bool) -> Options {
    Options {
        bind: "127.0.0.1:0".parse().unwrap(),
        direct,
        ..Options::default()
    }
}
fn attach(network: &Network) -> Tap {
    let (device, tap) = memory(256);
    network.attach(device);
    tap
}
fn packet_of(from: Ipv4Addr, to: Ipv4Addr, length: usize) -> Vec<u8> {
    let mut payload = vec![0; length - 20];
    payload[2..4].copy_from_slice(&7000u16.to_be_bytes());
    packet::build(from, to, packet::UDP, &payload)
}

/// Median and 99th percentile of one way, in microseconds.
fn latency(from: &Tap, to: &Tap, packet: &[u8]) -> (f64, f64) {
    let mut times = Vec::with_capacity(PINGS);
    for _ in 0..PINGS {
        let start = Instant::now();
        assert!(from.send(packet));
        if to.receive(Duration::from_secs(1)).is_some() {
            times.push(start.elapsed().as_secs_f64() * 1e6);
        }
        // As a game would rather than back to back: from an idle tunnel.
        std::thread::sleep(Duration::from_micros(200));
    }
    times.sort_by(f64::total_cmp);
    println!("    {} of {PINGS} arrived", times.len());
    (times[times.len() / 2], times[times.len() * 99 / 100])
}

/// Packets per second that arrive when the sender never waits for more than room in its queue.
fn throughput(from: Tap, to: &Tap, packet: Vec<u8>) -> (f64, f64, Tap) {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stop.clone();
    let sender = std::thread::spawn(move || {
        let mut sent = 0u64;
        while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
            if from.send(&packet) {
                sent += 1;
            } else {
                std::thread::yield_now();
            }
        }
        (from, sent)
    });
    let start = Instant::now();
    let mut arrived = 0u64;
    while start.elapsed() < BLAST {
        arrived += u64::from(to.receive(Duration::from_millis(100)).is_some());
    }
    let seconds = start.elapsed().as_secs_f64();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let (from, sent) = sender.join().unwrap();
    while to.receive(Duration::from_millis(300)).is_some() {}
    (
        arrived as f64 / seconds,
        arrived as f64 / sent.max(1) as f64,
        from,
    )
}

#[tokio::main]
async fn main() {
    for direct in [true, false] {
        let settings = HostSettings {
            network: "bench".into(),
            subnet: Some([10, 77, 0]),
            ..HostSettings::default()
        };
        let host = Network::create(options(true), settings).await.unwrap();
        let invite = host.invite().unwrap().clone();
        let _host_tap = attach(&host);
        let a = Network::join(options(direct), &invite, None).await.unwrap();
        let b = Network::join(options(direct), &invite, None).await.unwrap();
        let (mut a_tap, b_tap) = (attach(&a), attach(&b));
        let way = if direct {
            Route::Direct
        } else {
            Route::Relayed
        };
        while a.member(b.address()).map(|m| m.route) != Some(way) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        println!("{way:?}:");
        for length in [100, MTU] {
            let packet = packet_of(a.address(), b.address(), length);
            let (median, high) = tokio::task::block_in_place(|| latency(&a_tap, &b_tap, &packet));
            println!("  {length} bytes: median {median:.0} us, p99 {high:.0} us one way");
        }
        for length in [100, MTU] {
            let packet = packet_of(a.address(), b.address(), length);
            let (rate, share, back) =
                tokio::task::block_in_place(|| throughput(a_tap, &b_tap, packet));
            a_tap = back;
            println!(
                "  {length} bytes: {rate:.0} packets/s, {:.3} Gbit/s, {:.0}% of what was offered",
                rate * length as f64 * 8.0 / 1e9,
                share * 100.0
            );
        }
        let c = a.status().counters;
        println!("  sender: {} sent, {} unsent", c.sent, c.unsent);
    }
}
