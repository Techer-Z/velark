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
