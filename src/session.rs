use crate::wire::{HEADER, MAX_PAYLOAD};
pub fn payload_limit(conn: &quinn::Connection) -> Option<usize> {
    Some(
        conn.max_datagram_size()?
            .checked_sub(HEADER)?
            .min(MAX_PAYLOAD),
    )
}
pub fn check_size(conn: &quinn::Connection, size: usize) -> Result<(), quinn::SendDatagramError> {
    let limit = payload_limit(conn).ok_or(quinn::SendDatagramError::UnsupportedByPeer)?;
    if size > limit {
        return Err(quinn::SendDatagramError::TooLarge);
    }
    Ok(())
}
use crate::wire::{Header, Mode, Sequencer};
pub struct Sender {
    conn: quinn::Connection,
    seq: Sequencer,
}
impl Sender {
    pub fn new(conn: quinn::Connection) -> Self {
        Self {
            conn,
            seq: Sequencer::default(),
        }
    }
    /// Quinn may discard queued datagrams under pressure. Success only indicates local acceptance.
    pub fn send(
        &mut self,
        channel: u8,
        mode: Mode,
        payload: &[u8],
    ) -> Result<Header, quinn::SendDatagramError> {
        check_size(&self.conn, payload.len())?;
        let h = self.seq.next(channel, mode);
        let mut out = Vec::with_capacity(HEADER + payload.len());
        h.write(payload, &mut out)
            .map_err(|_| quinn::SendDatagramError::TooLarge)?;
        self.conn.send_datagram(out.into())?;
        Ok(h)
    }
}
use crate::wire::{Frame, Invalid};
pub struct Message {
    pub header: Header,
    pub payload: bytes::Bytes,
}
#[derive(Default)]
pub struct Decoder(crate::Channels);
impl Decoder {
    pub fn decode(&mut self, raw: bytes::Bytes) -> Result<Option<Message>, Invalid> {
        let header = Frame::parse(&raw)?.header;
        Ok(self.0.admit(header).then(|| Message {
            header,
            payload: raw.slice(HEADER..),
        }))
    }
}
pub struct Receiver {
    delivery: crate::metrics::Delivery,
    conn: quinn::Connection,
    decoder: Decoder,
}
pub fn split(conn: quinn::Connection) -> (Sender, Receiver) {
    (
        Sender::new(conn.clone()),
        Receiver {
            conn,
            decoder: Decoder::default(),
            delivery: Default::default(),
        },
    )
}
#[derive(Debug)]
pub enum Event {
    Forbidden,
    Data(Message),
    Stale,
    Malformed(Invalid),
}
impl Receiver {
    pub async fn recv(&mut self) -> Result<Event, quinn::ConnectionError> {
        let event = match self.decoder.decode(self.conn.read_datagram().await?) {
            Ok(Some(m)) => Event::Data(m),
            Ok(None) => Event::Stale,
            Err(e) => Event::Malformed(e),
        };
        self.delivery.observe(&event);
        Ok(event)
    }
}
impl Sender {
    /// The deadline covers local admission. It cannot retract a packet after admission.
    pub async fn send_until(
        &mut self,
        channel: u8,
        mode: Mode,
        payload: &[u8],
        deadline: tokio::time::Instant,
    ) -> Result<Option<Header>, quinn::SendDatagramError> {
        if deadline <= tokio::time::Instant::now() {
            return Ok(None);
        }
        check_size(&self.conn, payload.len())?;
        let h = self.seq.next(channel, mode);
        let mut out = Vec::with_capacity(HEADER + payload.len());
        h.write(payload, &mut out)
            .map_err(|_| quinn::SendDatagramError::TooLarge)?;
        if deadline <= tokio::time::Instant::now() {
            return Ok(None);
        }
        match tokio::time::timeout_at(deadline, self.conn.send_datagram_wait(out.into())).await {
            Ok(result) => {
                result?;
                Ok(Some(h))
            }
            Err(_) => Ok(None),
        }
    }
}
impl Sender {
    pub async fn send_pending(
        &mut self,
        p: crate::queue::Pending,
    ) -> Result<Option<Header>, quinn::SendDatagramError> {
        self.send_until(p.channel, p.mode, p.payload(), p.deadline.into())
            .await
    }
}
impl Sender {
    pub async fn send_media(
        &mut self,
        channel: u8,
        frame: u32,
        timestamp: u32,
        data: &[u8],
        deadline: tokio::time::Instant,
    ) -> Result<bool, quinn::SendDatagramError> {
        let limit = payload_limit(&self.conn).ok_or(quinn::SendDatagramError::UnsupportedByPeer)?;
        let parts = crate::media::chunks(frame, timestamp, data, limit)
            .ok_or(quinn::SendDatagramError::TooLarge)?;
        for p in parts {
            if deadline <= tokio::time::Instant::now() {
                return Ok(false);
            }
            let h = self.seq.next(channel, Mode::Unordered);
            let mut out = Vec::with_capacity(HEADER + crate::media::PREFIX + p.data.len());
            out.extend(h.encode());
            p.append_to(&mut out);
            match tokio::time::timeout_at(deadline, self.conn.send_datagram_wait(out.into())).await
            {
                Ok(result) => result?,
                Err(_) => return Ok(false),
            }
        }
        Ok(true)
    }
}
impl Receiver {
    pub fn delivery(&self) -> crate::metrics::Delivery {
        self.delivery
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Reject {
    Invalid(Invalid),
    Forbidden,
}
impl Decoder {
    pub fn checked(
        &mut self,
        raw: bytes::Bytes,
        map: &crate::profile::Map,
    ) -> Result<Option<Message>, Reject> {
        let h = Frame::parse(&raw).map_err(Reject::Invalid)?.header;
        if !map.permits(h) {
            return Err(Reject::Forbidden);
        }
        Ok(self.0.admit(h).then(|| Message {
            header: h,
            payload: raw.slice(HEADER..),
        }))
    }
}
impl Receiver {
    pub async fn recv_checked(
        &mut self,
        map: &crate::profile::Map,
    ) -> Result<Event, quinn::ConnectionError> {
        let event = match self.decoder.checked(self.conn.read_datagram().await?, map) {
            Ok(Some(m)) => Event::Data(m),
            Ok(None) => Event::Stale,
            Err(Reject::Invalid(i)) => Event::Malformed(i),
            Err(Reject::Forbidden) => Event::Forbidden,
        };
        self.delivery.observe(&event);
        Ok(event)
    }
}
#[derive(Debug, Default)]
pub struct Tick {
    pub sent: usize,
    pub expired: usize,
    pub blocked: bool,
}
impl Sender {
    pub async fn flush(
        &mut self,
        queue: &mut crate::queue::Queue,
        policy: crate::queue::Policy,
        pacer: &mut crate::queue::Pacer,
        limit: usize,
    ) -> Result<Tick, quinn::SendDatagramError> {
        let mut tick = Tick::default();
        for _ in 0..limit {
            let now = std::time::Instant::now();
            tick.expired += queue.expire(now);
            match queue.take(now, policy, Some(pacer)) {
                Ok(Some(p)) => {
                    if self.send_pending(p).await?.is_some() {
                        tick.sent += 1
                    } else {
                        tick.expired += 1
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    tick.blocked = true;
                    break;
                }
            }
        }
        Ok(tick)
    }
}
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Message")
            .field("header", &self.header)
            .field("bytes", &self.payload.len())
            .finish_non_exhaustive()
    }
}
