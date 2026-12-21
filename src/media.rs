pub const PREFIX: usize = 12;
pub const BODY: usize = crate::wire::MAX_PAYLOAD - PREFIX;
pub const MAX_PARTS: u16 = 256;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk<'a> {
    pub frame: u32,
    pub timestamp: u32,
    pub index: u16,
    pub count: u16,
    pub data: &'a [u8],
}
impl Chunk<'_> {
    pub fn valid(&self) -> bool {
        self.index < self.count && self.count <= MAX_PARTS && (1..=BODY).contains(&self.data.len())
    }
    pub fn encode(&self) -> Option<Vec<u8>> {
        if !self.valid() {
            return None;
        }
        let mut out = Vec::with_capacity(PREFIX + self.data.len());
        out.extend(self.frame.to_be_bytes());
        out.extend(self.timestamp.to_be_bytes());
        out.extend(self.index.to_be_bytes());
        out.extend(self.count.to_be_bytes());
        out.extend_from_slice(self.data);
        Some(out)
    }
}
impl<'a> Chunk<'a> {
    pub fn parse(input: &'a [u8]) -> Option<Self> {
        let (head, data) = input.split_at_checked(PREFIX)?;
        let mut b = head;
        use bytes::Buf;
        let part = Self {
            frame: b.get_u32(),
            timestamp: b.get_u32(),
            index: b.get_u16(),
            count: b.get_u16(),
            data,
        };
        part.valid().then_some(part)
    }
}
pub fn chunks(
    frame: u32,
    timestamp: u32,
    data: &[u8],
    payload_limit: usize,
) -> Option<impl ExactSizeIterator<Item = Chunk<'_>>> {
    let size = payload_limit
        .min(crate::wire::MAX_PAYLOAD)
        .checked_sub(PREFIX + 1)?
        + 1;
    let count = data.len().div_ceil(size);
    if !(1..=usize::from(MAX_PARTS)).contains(&count) {
        return None;
    }
    Some(data.chunks(size).enumerate().map(move |(i, data)| Chunk {
        frame,
        timestamp,
        index: i as u16,
        count: count as u16,
        data,
    }))
}
