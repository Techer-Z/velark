pub const MAX_RECORD: usize = 16 * 1024;
pub fn prefix(len: usize) -> Option<[u8; 2]> {
    (len <= MAX_RECORD).then_some((len as u16).to_be_bytes())
}
pub fn length(prefix: [u8; 2]) -> Option<usize> {
    let n = usize::from(u16::from_be_bytes(prefix));
    (n <= MAX_RECORD).then_some(n)
}
use crate::tls::Error;
pub struct Writer(Option<quinn::SendStream>);
impl Writer {
    pub async fn open(conn: &quinn::Connection, channel: u8) -> Result<Self, Error> {
        let mut stream = conn.open_uni().await?;
        stream.write_all(&[channel]).await?;
        Ok(Self(Some(stream)))
    }
    pub async fn send(&mut self, data: &[u8]) -> Result<(), Error> {
        let header = prefix(data.len()).ok_or("oversized record")?;
        let mut stream = self.0.take().ok_or("writer closed")?;
        stream.write_all(&header).await?;
        stream.write_all(data).await?;
        self.0 = Some(stream);
        Ok(())
    }
    pub fn finish(mut self) -> Result<(), Error> {
        self.0.take().ok_or("writer closed")?.finish()?;
        Ok(())
    }
}
