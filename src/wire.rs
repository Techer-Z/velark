pub const HEADER: usize = 6;
pub const MAX_PAYLOAD: usize = 1100;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    Unordered = 0,
    Latest = 1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub mode: Mode,
    pub channel: u8,
    pub sequence: u32,
}
impl Header {
    pub fn encode(self) -> [u8; HEADER] {
        let [a, b, c, d] = self.sequence.to_be_bytes();
        [0x10 | self.mode as u8, self.channel, a, b, c, d]
    }
}
