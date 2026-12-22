//! Several datagrams per system call, where the kernel supports it.
use crate::{Endpoint, MAX_DATAGRAM};
use quinn_udp::{RecvMeta, Transmit, UdpSocketState};
use std::{
    io::{self, IoSliceMut},
    net::SocketAddr,
    time::Instant,
};
use tokio::{io::Interest, net::UdpSocket};

/// Datagrams handed to the kernel at once. More would delay the first of them.
const SEGMENTS: usize = 16;
/// The most a single message holds after the kernel joined datagrams.
const RECEIVE: usize = 1 << 16;
/// Messages per receive call. Their memory is not touched until traffic needs it.
const MESSAGES: usize = 16;

pub(crate) struct Batch {
    state: UdpSocketState,
    rx: Box<[u8]>,
    /// Messages to ask for next. Asking for one is quickest when only one comes.
    expected: usize,
    /// Room for a full batch and one datagram that did not fit into it.
    tx: Box<[u8]>,
    /// Position, length and destination of a datagram in `tx` that starts the next
    /// batch. Being cancelled while sending must not lose track of it.
    carried: Option<(usize, usize, SocketAddr)>,
}
impl Batch {
    pub fn new(socket: &UdpSocket) -> io::Result<Self> {
        Ok(Self {
            state: UdpSocketState::new(socket.into())?,
            rx: vec![0; MESSAGES * RECEIVE].into(),
            expected: 1,
            tx: vec![0; (SEGMENTS + 1) * MAX_DATAGRAM].into(),
            carried: None,
        })
    }

    /// Send everything `endpoint` has ready.
    pub async fn flush(
        &mut self,
        now: Instant,
        endpoint: &mut Endpoint,
        socket: &UdpSocket,
        connected: bool,
    ) {
        loop {
            let limit = SEGMENTS.min(self.state.max_gso_segments());
            let (mut len, mut count) = (0, 0);
            let mut first = None;
            let mut carried = self.carried.take().map(|(at, n, to)| {
                self.tx.copy_within(at..at + n, 0);
                (n, to)
            });
            // One batch holds equal sizes for one destination. Only its last
            // datagram may be shorter.
            while count < limit {
                let next = carried.take().or_else(|| {
                    let out = self.tx[len..].first_chunk_mut()?;
                    endpoint.poll_transmit(now, out)
                });
                let Some((n, to)) = next else { break };
                let (size, addr) = *first.get_or_insert((n, to));
                if n > size || to != addr {
                    self.carried = Some((len, n, to));
                    break;
                }
                (len, count) = (len + n, count + 1);
                if n < size {
                    break;
                }
            }
            let Some((size, destination)) = first else {
                return;
            };
            // Whatever goes wrong counts as packet loss.
            if count == 1 {
                // Some systems refuse an address on a connected socket.
                let _ = match connected {
                    true => socket.send(&self.tx[..len]).await,
                    false => socket.send_to(&self.tx[..len], destination).await,
                };
                continue;
            }
            let batch = Transmit {
                destination,
                ecn: None,
                contents: &self.tx[..len],
                segment_size: Some(size),
                src_ip: None,
            };
            let _ = socket
                .async_io(Interest::WRITABLE, || {
                    self.state.send(socket.into(), &batch)
                })
                .await;
        }
    }

    /// Receive what has arrived, up to a limit, and pass each datagram to `each`.
    /// Fails with `WouldBlock` if there is nothing.
    pub fn receive(
        &mut self,
        socket: &UdpSocket,
        mut each: impl FnMut(SocketAddr, &mut [u8]),
    ) -> io::Result<()> {
        let want = self.expected;
        let mut meta = [RecvMeta::default(); MESSAGES];
        let count = socket.try_io(Interest::READABLE, || {
            let mut buffers = self.rx.chunks_mut(RECEIVE).map(IoSliceMut::new);
            let mut buffers = std::array::from_fn::<_, MESSAGES, _>(|_| {
                buffers.next().unwrap_or_else(|| IoSliceMut::new(&mut []))
            });
            self.state
                .recv(socket.into(), &mut buffers[..want], &mut meta[..want])
        })?;
        self.expected = if count == want {
            (want * 2).min(MESSAGES)
        } else {
            count.max(1)
        };
        for (m, buffer) in meta[..count].iter().zip(self.rx.chunks_mut(RECEIVE)) {
            for datagram in buffer[..m.len].chunks_mut(m.stride.max(1)) {
                each(m.addr, datagram);
            }
        }
        Ok(())
    }
}
