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
pub struct Reader {
    stream: Option<quinn::RecvStream>,
    channel: u8,
}
impl Reader {
    pub async fn accept(conn: &quinn::Connection) -> Result<Self, Error> {
        let mut stream = conn.accept_uni().await?;
        let mut id = [0];
        stream.read_exact(&mut id).await?;
        Ok(Self {
            stream: Some(stream),
            channel: id[0],
        })
    }
    pub fn channel(&self) -> u8 {
        self.channel
    }
    pub async fn recv(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let mut stream = self.stream.take().ok_or("reader closed")?;
        let mut head = [0; 2];
        if stream.read(&mut head[..1]).await?.is_none() {
            return Ok(None);
        }
        stream.read_exact(&mut head[1..]).await?;
        let size = length(head).ok_or("oversized record")?;
        let mut data = vec![0; size];
        if size > 0 {
            stream.read_exact(&mut data).await?;
        }
        self.stream = Some(stream);
        Ok(Some(data))
    }
}
impl Reader {
    /// A timeout retires the stream because a prefix may already have been consumed.
    pub async fn recv_until(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<Option<Vec<u8>>, Error> {
        if deadline <= tokio::time::Instant::now() {
            self.stream.take();
            return Err("record expired".into());
        }
        tokio::time::timeout_at(deadline, self.recv()).await?
    }
}
impl Writer {
    /// Higher priorities are transmitted first among ready QUIC streams.
    pub fn set_priority(&self, priority: i32) -> Result<(), Error> {
        self.0
            .as_ref()
            .ok_or("writer closed")?
            .set_priority(priority)?;
        Ok(())
    }
}
impl Reader {
    pub async fn accept_until(
        conn: &quinn::Connection,
        deadline: tokio::time::Instant,
    ) -> Result<Self, Error> {
        if deadline <= tokio::time::Instant::now() {
            return Err("stream expired".into());
        }
        tokio::time::timeout_at(deadline, Self::accept(conn)).await?
    }
}
impl Writer {
    pub async fn open_until(
        conn: &quinn::Connection,
        channel: u8,
        deadline: tokio::time::Instant,
    ) -> Result<Self, Error> {
        if deadline <= tokio::time::Instant::now() {
            return Err("stream expired".into());
        }
        tokio::time::timeout_at(deadline, Self::open(conn, channel)).await?
    }
    /// A timeout during a partial write retires this stream. The peer may see a truncated record.
    pub async fn send_until(
        &mut self,
        data: &[u8],
        deadline: tokio::time::Instant,
    ) -> Result<(), Error> {
        if deadline <= tokio::time::Instant::now() {
            return Err("record expired".into());
        }
        tokio::time::timeout_at(deadline, self.send(data)).await?
    }
}
