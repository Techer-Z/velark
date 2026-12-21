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
