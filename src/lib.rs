//! Delivery primitives for Velark.
#![forbid(unsafe_code)]

/// Tracks the newest update for one sequenced stream.
///
/// Use a fresh tracker when the sender resets its counter. Sequence numbers
/// must be less than half the counter range apart to determine their order.
#[derive(Debug, Default)]
pub struct LatestSequence(Option<u32>);

impl LatestSequence {
    /// Accepts the first update and subsequent newer updates, including wraparound.
    /// Duplicates, older updates, and ambiguous half-range jumps are ignored.
    pub fn accept(&mut self, sequence: u32) -> bool {
        if let Some(last) = self.0 {
            let distance = sequence.wrapping_sub(last);
            if distance == 0 || distance >= 1 << 31 {
                return false;
            }
        }
        self.0 = Some(sequence);
        true
    }
}

#[cfg(test)]
mod tests;
/// Independent sequence trackers for one connection.
pub struct Channels([LatestSequence; 256]);
impl Default for Channels {
    fn default() -> Self {
        Self(std::array::from_fn(|_| LatestSequence::default()))
    }
}
impl Channels {
    pub fn accept(&mut self, channel: u8, sequence: u32) -> bool {
        self.0[channel as usize].accept(sequence)
    }
}
pub mod control;
pub mod media;
pub mod metrics;
pub mod profile;
pub mod queue;
pub mod session;
pub mod tls;
pub mod transport;
pub mod wire;
