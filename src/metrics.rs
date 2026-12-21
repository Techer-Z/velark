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
#[derive(Debug, Default, Copy, Clone)]
pub struct Delivery {
    pub accepted: u64,
    pub bytes: u64,
    pub stale: u64,
    pub malformed: u64,
}
impl Delivery {
    pub fn observe(&mut self, event: &crate::session::Event) {
        use crate::session::Event;
        let count = match event {
            Event::Data(m) => {
                self.bytes = self.bytes.saturating_add(m.payload.len() as u64);
                &mut self.accepted
            }
            Event::Malformed(_) => &mut self.malformed,
            Event::Stale => &mut self.stale,
        };
        *count = count.saturating_add(1)
    }
}
impl Delivery {
    pub fn bytes_per_second_since(self, earlier: Self, elapsed: Duration) -> Option<f64> {
        let delta = self.bytes.checked_sub(earlier.bytes)?;
        (!elapsed.is_zero()).then(|| delta as f64 / elapsed.as_secs_f64())
    }
}
