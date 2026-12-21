use quinn::TransportConfig;
use std::sync::Arc;
/// Transport defaults for short-lived interactive data.
pub fn config() -> Arc<TransportConfig> {
    let mut c = TransportConfig::default();
    c.datagram_receive_buffer_size(Some(128 * 1024))
        .datagram_send_buffer_size(32 * 1024)
        .max_concurrent_bidi_streams(0u32.into())
        .max_concurrent_uni_streams(0u32.into());
    Arc::new(c)
}
