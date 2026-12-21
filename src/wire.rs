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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    Short,
    Version,
    Mode,
    Oversize,
}
impl Header {
    pub fn decode(data: &[u8]) -> Result<Self, Invalid> {
        let &[tag, channel, a, b, c, d, ..] = data else {
            return Err(Invalid::Short);
        };
        if tag >> 4 != 1 {
            return Err(Invalid::Version);
        }
        let mode = match tag & 15 {
            0 => Mode::Unordered,
            1 => Mode::Latest,
            _ => return Err(Invalid::Mode),
        };
        Ok(Self {
            mode,
            channel,
            sequence: u32::from_be_bytes([a, b, c, d]),
        })
    }
}
#[derive(PartialEq, Eq)]
pub struct Frame<'a> {
    pub header: Header,
    pub payload: &'a [u8],
}
impl<'a> Frame<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, Invalid> {
        if data.len() > MAX_PAYLOAD + HEADER {
            return Err(Invalid::Oversize);
        }
        Ok(Self {
            header: Header::decode(data)?,
            payload: &data[HEADER..],
        })
    }
}
impl Header {
    pub fn write(self, payload: &[u8], out: &mut Vec<u8>) -> Result<(), Invalid> {
        if payload.len() > MAX_PAYLOAD {
            return Err(Invalid::Oversize);
        }
        out.clear();
        out.reserve(HEADER + payload.len());
        out.extend(self.encode());
        out.extend_from_slice(payload);
        Ok(())
    }
}
impl crate::Channels {
    pub fn admit(&mut self, h: Header) -> bool {
        h.mode == Mode::Unordered || self.accept(h.channel, h.sequence)
    }
}
pub struct Sequencer([u32; 256]);
impl Default for Sequencer {
    fn default() -> Self {
        Self([0; 256])
    }
}
impl Sequencer {
    pub fn next(&mut self, channel: u8, mode: Mode) -> Header {
        let n = &mut self.0[channel as usize];
        let sequence = *n;
        *n = n.wrapping_add(1);
        Header {
            channel,
            sequence,
            mode,
        }
    }
}
impl std::fmt::Debug for Frame<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("header", &self.header)
            .field("bytes", &self.payload.len())
            .finish_non_exhaustive()
    }
}
