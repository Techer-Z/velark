//! How much protection a message needs, from the loss seen on the path.
use std::time::Duration;

/// Tolerated chance of losing a message for good.
const TARGET: f64 = 2e-4;
/// Below this much loss, retransmission alone is used.
const NEGLIGIBLE: f64 = 5e-4;
const MAX_COPIES: u8 = 4;
/// Allowance for noticing a loss, on top of the round trip.
const NOTICE: Duration = Duration::from_millis(8);
/// How long a message without `max_age` stays worth repairing.
const DEFAULT_LIFETIME: Duration = Duration::from_millis(500);

/// How fast the path takes data at present.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Capacity {
    /// Bytes that may leave at once.
    pub now: usize,
    pub per_second: f64,
}
impl Capacity {
    /// Time until the last of `bytes` leaves.
    pub fn time_for(&self, bytes: usize) -> Duration {
        let rest = bytes.saturating_sub(self.now) as f64;
        Duration::try_from_secs_f64(rest / self.per_second).unwrap_or(Duration::MAX)
    }
}

/// What the sender knows about the path.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Path {
    pub rtt: Duration,
    /// The part of it spent in queues, assumed to be on the way out.
    pub queue: Duration,
    /// Extra time to wait before a late packet counts as lost.
    pub reorder: Duration,
    /// Chance that a packet is lost.
    pub loss: f64,
    /// Chance that a packet is lost right after another lost one.
    pub again: f64,
    /// Typical time from the first to the last packet of a loss burst.
    pub burst: Duration,
    /// Losses are the sender's own doing. Redundancy would add to them.
    pub congested: bool,
}
impl Path {
    pub fn one_way(&self) -> Duration {
        (self.rtt + self.queue) / 2
    }
    /// Retransmissions that can still arrive within `lifetime`.
    fn retries(&self, lifetime: Duration) -> i32 {
        let round = self.rtt + self.reorder + NOTICE;
        let spare = lifetime.saturating_sub(self.one_way() + self.reorder);
        (spare.as_secs_f64() / round.as_secs_f64()).min(8.0) as i32
    }
    pub fn lifetime(max_age: Option<Duration>) -> Duration {
        max_age.unwrap_or(DEFAULT_LIFETIME)
    }

    /// Extra copies of a small message to spread over later packets.
    pub fn copies(&self, lifetime: Duration) -> u8 {
        if self.loss < NEGLIGIBLE {
            return 0;
        }
        let needed = (TARGET.ln() / self.loss.min(0.5).ln()).ceil() as i32;
        let copies = needed - 1 - self.retries(lifetime);
        copies.clamp(0, if self.congested { 1 } else { MAX_COPIES.into() }) as u8
    }
    /// Time between copies, so that one burst of loss does not take them all.
    pub fn spacing(&self, lifetime: Duration, copies: u8) -> Duration {
        let room = lifetime.saturating_sub(self.one_way()) / (u32::from(copies) + 1);
        (self.burst * 3 / 2).min(room)
    }

    /// Parity shards for a message of `k` data shards.
    pub fn parity(&self, k: usize, lifetime: Duration) -> usize {
        if self.loss < NEGLIGIBLE || self.congested {
            return 0;
        }
        // Whatever parity cannot repair has to survive the remaining retries.
        // They come a round trip later, when a typical burst is over.
        let same_burst = (self.burst.as_secs_f64() / self.rtt.as_secs_f64().max(1e-6)).min(1.0);
        let retry_fails = (2.0 * self.loss + self.again * same_burst * 0.5).min(1.0);
        let tolerated = TARGET / retry_fails.powi(self.retries(lifetime));
        if tolerated >= 1.0 {
            return 0;
        }
        let most = k.min(crate::fec::MAX_PARITY);
        // Two-state loss model. `arrive[i]` and `vanish[i]` are the chances that
        // `i` packets were lost so far and that the next one arrives or is lost.
        let enter = (self.loss * (1.0 - self.again) / (1.0 - self.loss)).clamp(0.0, 1.0);
        let mut arrive = vec![0.0; most + 1];
        let mut vanish = vec![0.0; most + 1];
        arrive[0] = 1.0 - self.loss;
        vanish[0] = self.loss;
        for sent in 1..k + most {
            let mut fewer = 0.0;
            for (a, v) in arrive.iter_mut().zip(&mut vanish) {
                let (was_a, was_v) = (*a, *v);
                *a = was_a * (1.0 - enter) + fewer * (1.0 - self.again);
                *v = was_a * enter + fewer * self.again;
                fewer = was_v;
            }
            if let Some(r) = sent.checked_sub(k) {
                let repaired: f64 = arrive[..=r].iter().chain(&vanish[..=r]).sum();
                if 1.0 - repaired <= tolerated {
                    return r;
                }
            }
        }
        most
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn path(rtt: u32, loss: f64) -> Path {
        Path {
            rtt: rtt * MS,
            loss,
            again: loss,
            ..Path::default()
        }
    }

    #[test]
    fn a_clean_or_congested_path_gets_little_redundancy() {
        assert_eq!(path(200, 0.0).copies(150 * MS), 0);
        assert_eq!(path(200, 0.0).parity(11, 150 * MS), 0);
        let congested = Path {
            congested: true,
            ..path(200, 0.2)
        };
        assert_eq!(congested.copies(150 * MS), 1);
        assert_eq!(congested.parity(11, 150 * MS), 0);
    }

    #[test]
    fn redundancy_replaces_retries_that_come_too_late() {
        assert_eq!(path(20, 0.05).copies(150 * MS), 0);
        assert_eq!(path(20, 0.05).parity(11, 200 * MS), 0);
        assert_eq!(path(200, 0.05).copies(150 * MS), 2);
        let near = path(80, 0.05).parity(11, 200 * MS);
        let far = path(200, 0.05).parity(11, 200 * MS);
        assert!(0 < near && near < far && far <= 6, "{near} {far}");
        let bursty = Path {
            again: 0.7,
            ..path(200, 0.05)
        };
        assert!(bursty.parity(11, 200 * MS) > far);
        assert_eq!(
            path(200, 0.5).parity(11, 200 * MS),
            11,
            "never beyond double"
        );
    }

    /// The planned parity must deliver the promised residual loss.
    #[test]
    fn planned_parity_meets_its_target() {
        for loss in [0.01, 0.05, 0.1, 0.2] {
            let p = path(400, loss);
            let (k, r) = (12, p.parity(12, 200 * MS));
            // Exact binomial tail: more than r losses out of k + r.
            let n = k + r;
            let mut term = (1.0 - loss).powi(n as i32);
            let mut kept = term;
            for i in 0..r {
                term *= (n - i) as f64 / (i + 1) as f64 * loss / (1.0 - loss);
                kept += term;
            }
            assert!(r == k || 1.0 - kept <= TARGET * 1.0001, "{loss}: {r}");
        }
    }
}
