//! Where packets come from and go to: a network adapter of the system, or memory.
use std::{
    io,
    sync::{
        Mutex,
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    time::Duration,
};

/// The most packets read or written at once.
pub const BATCH: usize = 64;

/// Packets one after another in one buffer, which is kept and used again.
#[derive(Debug, Default)]
pub struct Packets {
    data: Vec<u8>,
    ends: Vec<usize>,
}
impl Packets {
    pub fn len(&self) -> usize {
        self.ends.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }
    pub fn clear(&mut self) {
        self.data.clear();
        self.ends.clear();
    }
    pub fn push(&mut self, packet: &[u8]) {
        self.data.extend_from_slice(packet);
        self.ends.push(self.data.len());
    }
    pub fn pop(&mut self) {
        self.ends.pop();
        self.data.truncate(self.ends.last().copied().unwrap_or(0));
    }
    pub fn last_mut(&mut self) -> &mut [u8] {
        let start = self.ends.len().checked_sub(2).map_or(0, |i| self.ends[i]);
        &mut self.data[start..]
    }
    pub fn get_mut(&mut self, i: usize) -> &mut [u8] {
        let start = i.checked_sub(1).map_or(0, |i| self.ends[i]);
        &mut self.data[start..self.ends[i]]
    }
    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        let starts = std::iter::once(0).chain(self.ends.iter().copied());
        starts.zip(&self.ends).map(|(a, &b)| &self.data[a..b])
    }
}

pub trait Device: Send + Sync + 'static {
    /// Wait a while for packets and append what came, up to [`BATCH`]. Nothing after about a
    /// tenth of a second is no error. An error means that there will be no more.
    fn read(&self, into: &mut Packets) -> io::Result<()>;
    /// What the system does not take is lost, as on any network.
    fn write(&self, packets: &Packets);
}

/// An adapter made of two queues, for tests and for trying things without the rights to
/// make a real one.
pub struct Memory {
    from: Mutex<Receiver<Vec<u8>>>,
    to: SyncSender<Vec<u8>>,
}
/// The other end of a [`Memory`]: what a program on this computer would do.
pub struct Tap {
    send: SyncSender<Vec<u8>>,
    receive: Mutex<Receiver<Vec<u8>>>,
}
/// A device and the tap for it, each direction holding at most `depth` packets.
pub fn memory(depth: usize) -> (Memory, Tap) {
    let (send, from) = sync_channel(depth);
    let (to, receive) = sync_channel(depth);
    let device = Memory {
        from: Mutex::new(from),
        to,
    };
    let receive = Mutex::new(receive);
    (device, Tap { send, receive })
}
impl Tap {
    /// Send a packet, unless the queue is full.
    pub fn send(&self, packet: &[u8]) -> bool {
        self.send.try_send(packet.to_vec()).is_ok()
    }
    /// The next packet that arrived, if one does in time.
    pub fn receive(&self, wait: Duration) -> Option<Vec<u8>> {
        let receive = self.receive.lock().ok()?;
        receive.recv_timeout(wait).ok()
    }
}
impl Device for Memory {
    fn read(&self, into: &mut Packets) -> io::Result<()> {
        let Ok(from) = self.from.lock() else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        match from.recv_timeout(Duration::from_millis(100)) {
            Ok(packet) => into.push(&packet),
            Err(RecvTimeoutError::Timeout) => return Ok(()),
            Err(RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
        }
        while into.len() < BATCH {
            let Ok(packet) = from.try_recv() else { break };
            into.push(&packet);
        }
        Ok(())
    }
    fn write(&self, packets: &Packets) {
        for packet in packets.iter() {
            let _ = self.to.try_send(packet.to_vec());
        }
    }
}
