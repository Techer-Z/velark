use std::time::Duration;
#[derive(Debug, Copy, Clone, Default)]
pub struct Path {
    pub rtt: Duration,
    pub mtu: u16,
    pub congestion_window: u64,
    pub sent_packets: u64,
    pub lost_packets: u64,
    pub udp_sent_bytes: u64,
    pub udp_received_bytes: u64,
}
impl Path {
    pub fn snapshot(conn: &quinn::Connection) -> Self {
        let stats = conn.stats();
        let path = stats.path;
        Self {
            rtt: path.rtt,
            mtu: path.current_mtu,
            congestion_window: path.cwnd,
            sent_packets: path.sent_packets,
            lost_packets: path.lost_packets,
            udp_sent_bytes: stats.udp_tx.bytes,
            udp_received_bytes: stats.udp_rx.bytes,
        }
    }
}
