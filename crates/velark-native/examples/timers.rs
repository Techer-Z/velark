//! Measure sparse deadlines without sockets or handshake setup in the timed part.
//! cargo run --release --locked -p velark-native --example timers
use std::time::{Duration, Instant};
use velark_native::{Config, Endpoint, Identity, MAX_DATAGRAM};

fn main() {
    let peer = Identity::generate().unwrap().public();
    let addr = "127.0.0.1:7000".parse().unwrap();
    for sessions in [64, 1024, 4096] {
        let mut config = Config::new(Identity::generate().unwrap(), vec![]);
        config.max_sessions = sessions;
        let start = Instant::now();
        let mut endpoint = Endpoint::new(start, config).unwrap();
        let mut out = [0; MAX_DATAGRAM];
        for i in 0..sessions {
            let now = start + Duration::from_micros(i as u64);
            endpoint.connect(now, addr, peer).unwrap();
            while endpoint.poll_transmit(now, &mut out).is_some() {}
        }

        // Each dial has a different deadline. Step through four rounds of
        // retries, stopping before the dials time out and free their memory.
        let mut samples = vec![];
        for _ in 0..4 {
            let before = Instant::now();
            for _ in 0..sessions {
                let now = endpoint.next_timeout().unwrap();
                endpoint.on_timeout(now, |_| panic!("unexpected event"));
                assert!(endpoint.poll_transmit(now, &mut out).is_some());
                assert!(endpoint.poll_transmit(now, &mut out).is_none());
            }
            samples.push(before.elapsed().as_nanos() / sessions as u128);
        }
        samples.sort_unstable();
        println!("{sessions} sessions, ns per retry by round (sorted) {samples:?}");
    }
}
