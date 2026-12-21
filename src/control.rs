pub const MAX_RECORD: usize = 16 * 1024;
pub fn prefix(len: usize) -> Option<[u8; 2]> {
    (len <= MAX_RECORD).then_some((len as u16).to_be_bytes())
}
pub fn length(prefix: [u8; 2]) -> Option<usize> {
    let n = usize::from(u16::from_be_bytes(prefix));
    (n <= MAX_RECORD).then_some(n)
}
