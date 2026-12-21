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
mod tests {
    use super::*;

    #[test]
    fn accepts_gaps_and_ignores_late_or_duplicate_updates() {
        let mut stream = LatestSequence::default();
        assert!(stream.accept(10));
        assert!(stream.accept(13));
        assert!(!stream.accept(11));
        assert!(!stream.accept(13));
        assert!(stream.accept(14));
    }

    #[test]
    fn handles_counter_wraparound() {
        let mut stream = LatestSequence::default();
        assert!(stream.accept(u32::MAX));
        assert!(stream.accept(0));
        assert!(!stream.accept(u32::MAX));
    }

    #[test]
    fn rejects_ambiguous_jump_without_advancing() {
        let mut stream = LatestSequence::default();
        assert!(stream.accept(0));
        assert!(!stream.accept(1 << 31));
        assert!(stream.accept((1 << 31) - 1));
    }
}
