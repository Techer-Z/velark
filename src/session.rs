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
