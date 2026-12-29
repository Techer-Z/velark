//! Entry points for a fuzzer that is guided by coverage, see `fuzz/README.md`. They get past
//! the encryption, which no fuzzer guesses, and use no random numbers, so an input always does
//! the same. Not part of the crate otherwise.
use crate::{
    channel::ChannelConfig,
    connection::{Connection, Tuning},
    handshake::{self, Keys},
    time::{Clock, Duration},
    wire::MAX_DATAGRAM,
};
use velark_sys::Zeroizing;

/// Handshake packets, raw and as somebody with a valid key could make them.
pub fn handshake(data: &[u8]) {
    handshake::fuzz(data);
}

/// What an authenticated peer may put into its packets, between things that we do.
///
/// The input is a list of steps. Each begins with a byte that says what to do.
pub fn packets(mut data: &[u8]) {
    let start = std::time::Instant::now();
    let mut now = Clock::new(start).read(start);
    let mut c = Connection::new(
        now,
        &Keys {
            send: Zeroizing::new([1; 32]),
            recv: Zeroizing::new([2; 32]),
            transcript: vec![0; 32],
            remote_cid: 1,
        },
        &[
            ChannelConfig::unordered(0),
            ChannelConfig::latest(1),
            ChannelConfig::reliable(2),
            ChannelConfig {
                ordered: false,
                ..ChannelConfig::reliable(3)
            },
        ],
        Tuning {
            padding: 0,
            idle: Duration::from_secs(10),
            keepalive: Some(Duration::from_secs(1)),
            max_datagram: MAX_DATAGRAM,
            session_queue_bytes: 1 << 20,
        },
        1,
    );
    c.allow_large();
    let mut out = [0; MAX_DATAGRAM];
    while let Some((&step, rest)) = data.split_first() {
        data = rest;
        let more = u64::from(step >> 3);
        match step & 7 {
            // A packet, perhaps after some that got lost.
            0..=2 => {
                let Some((len, rest)) = data.split_first_chunk() else {
                    return;
                };
                let len = usize::from(u16::from_be_bytes(*len)) % MAX_DATAGRAM;
                let (plain, rest) = rest.split_at(len.min(rest.len()));
                data = rest;
                if c.pretend(now, c.received() + more, plain).is_err() {
                    return;
                }
            }
            3 => now += Duration::from_millis(more * more),
            4 => {
                let (channel, len) = (more as u8 % 4, 1 << (more / 4 + 4));
                let _ = c.send(
                    now,
                    channel,
                    &vec![step; len],
                    more % 2 == 0,
                    &mut out,
                    |_| {},
                );
            }
            5 => c.path_changed(now, more % 2 == 0),
            _ => {
                for _ in 0..more {
                    if c.poll_transmit(now, &mut out).is_none() {
                        break;
                    }
                }
            }
        }
        if now >= c.next_timeout() && c.on_timeout(now).is_err() {
            return;
        }
        c.check();
    }
}

#[cfg(test)]
mod tests {
    use crate::sim::net::Rng;

    /// Keeps the entry points alive between runs of the fuzzer, and searches a little.
    #[test]
    fn random_input_does_no_harm() {
        let mut rng = Rng(5);
        for round in 0..3000 {
            let len = rng.next() as usize % 1500;
            let data: Vec<_> = (0..len).map(|_| (rng.next() >> 9) as u8).collect();
            super::packets(&data);
            if round % 30 == 0 {
                super::handshake(&data);
            }
        }
    }
}
