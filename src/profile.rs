use crate::{
    queue::{Pending, Priority},
    wire::Mode,
};
use std::time::{Duration, Instant};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    pub mode: Mode,
    pub priority: Priority,
    pub lifetime: Duration,
}
impl Profile {
    pub fn packet(self, channel: u8, payload: &[u8], captured: Instant) -> Option<Pending> {
        if self.lifetime.is_zero() {
            return None;
        }
        Pending::new(
            channel,
            self.mode,
            self.priority,
            captured.checked_add(self.lifetime)?,
            payload,
        )
    }
}
impl Profile {
    pub const GAME_STATE: Self = Self {
        mode: Mode::Latest,
        priority: Priority::Interactive,
        lifetime: Duration::from_millis(50),
    };
    /// Use for absolute positions. Deliver button transitions reliably.
    pub const CURSOR: Self = Self {
        lifetime: Duration::from_millis(16),
        ..Self::GAME_STATE
    };
}
impl Profile {
    pub const VOICE: Self = Self {
        mode: Mode::Unordered,
        priority: Priority::Audio,
        lifetime: Duration::from_millis(40),
    };
    pub const VIDEO: Self = Self {
        mode: Mode::Unordered,
        priority: Priority::Video,
        lifetime: Duration::from_millis(80),
    };
}
