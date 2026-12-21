use crate::wire::{MAX_PAYLOAD, Mode};
use std::time::Instant;
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub enum Priority {
    Interactive,
    Audio,
    Video,
    Background,
}
#[derive(Debug, Clone)]
pub struct Pending {
    pub channel: u8,
    pub mode: Mode,
    pub priority: Priority,
    pub deadline: Instant,
    data: bytes::Bytes,
}
impl Pending {
    pub fn new(
        channel: u8,
        mode: Mode,
        priority: Priority,
        deadline: Instant,
        data: &[u8],
    ) -> Option<Self> {
        (data.len() <= MAX_PAYLOAD).then(|| Self {
            channel,
            mode,
            priority,
            deadline,
            data: bytes::Bytes::copy_from_slice(data),
        })
    }
    pub fn payload(&self) -> &[u8] {
        &self.data
    }
}
