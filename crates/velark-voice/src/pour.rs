//! The bytes of a file, through pipes of `velark_kit`: one from who has it to the room, and one
//! from there to who wants it. What is about the file goes the way of the chat, see `files`.
//!
//! Who wants a file makes up a key for this one time and gives it to who has it, sealed as all
//! about files is. The room sees neither the key nor the file.
use crate::files::{Disk, RECORD};
use ring::{
    aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    collections::HashMap,
    sync::{Arc, Weak, mpsc as std_mpsc},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use velark_kit::{PeerId, PipeError, PipeOffer, PipeReader, PipeWriter};
use zeroize::Zeroizing;

const TAG: usize = 16;
const ABOUT: &[u8] = b"velark-voice file 1";
/// The first byte of a label, before the other member and the `run` of who wants the file.
const FILE: u8 = 1;
/// Records that may wait for the disk.
const WAITING: usize = 32;

/// Of one transfer, known to its two ends only.
#[derive(Clone, PartialEq, Eq)]
pub struct FileKey(Zeroizing<[u8; 32]>);
impl FileKey {
    pub fn new() -> Option<Self> {
        let mut key = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(&mut *key).ok()?;
        Some(Self(key))
    }
    pub fn read(bytes: &[u8]) -> Option<Self> {
        Some(Self(Zeroizing::new(*bytes.first_chunk()?)))
    }
    pub fn bytes(&self) -> &[u8] {
        &*self.0
    }
    fn records(&self) -> Records {
        let key = UnboundKey::new(&CHACHA20_POLY1305, &*self.0);
        Records {
            key: LessSafeKey::new(key.expect("the key has 32 bytes")),
            count: 0,
        }
    }
}
impl std::fmt::Debug for FileKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileKey")
    }
}

/// Seals or opens the pieces of a file one after the other. The number of each is part of what
/// is sealed, so none can be missing, doubled or moved. Where the file ends both know.
struct Records {
    key: LessSafeKey,
    count: u64,
}
impl Records {
    fn nonce(&mut self) -> Nonce {
        let mut nonce = [0; 12];
        nonce[4..].copy_from_slice(&self.count.to_be_bytes());
        self.count += 1;
        Nonce::assume_unique_for_key(nonce)
    }
    fn seal(&mut self, record: &mut Vec<u8>) -> Option<()> {
        let nonce = self.nonce();
        let about = Aad::from(ABOUT);
        self.key.seal_in_place_append_tag(nonce, about, record).ok()
    }
    fn open(&mut self, record: &mut Vec<u8>) -> Option<()> {
        let nonce = self.nonce();
        let about = Aad::from(ABOUT);
        let length = self.key.open_in_place(nonce, about, record).ok()?.len();
        record.truncate(length);
        Some(())
    }
}

/// What a pipe is for. To the room `member` is who wants the file, and from it who sends it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Label {
    pub member: u32,
    pub run: u32,
}
impl Label {
    pub fn write(self) -> [u8; 9] {
        let mut label = [FILE; 9];
        label[1..5].copy_from_slice(&self.member.to_be_bytes());
        label[5..].copy_from_slice(&self.run.to_be_bytes());
        label
    }
    pub fn read(label: &[u8]) -> Option<Self> {
        let [FILE, a, b, c, d, rest @ ..] = label else {
            return None;
        };
        Some(Self {
            member: u32::from_be_bytes([*a, *b, *c, *d]),
            run: u32::from_be_bytes(rest.try_into().ok()?),
        })
    }
}

/// Held by who wants a task to go on. Dropped, it ends.
pub type Alive = oneshot::Sender<()>;

/// One piece of a file for the disk, and the place it takes in memory until it is written.
pub struct Piece {
    pub bytes: Vec<u8>,
    _place: Option<OwnedSemaphorePermit>,
}
impl From<Vec<u8>> for Piece {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            _place: None,
        }
    }
}

/// A file that is to go out through a pipe.
pub struct Pouring {
    /// Of this transfer, for `Disk`.
    pub run: u32,
    pub label: Label,
    pub key: FileKey,
    /// What a thread reads from the disk, one after the other.
    pub pieces: mpsc::Receiver<Result<Vec<u8>, String>>,
    pub stopped: oneshot::Receiver<()>,
    pub disk: mpsc::UnboundedSender<Disk>,
}
impl std::fmt::Debug for Pouring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pouring({}, {:?})", self.run, self.label)
    }
}
impl PartialEq for Pouring {
    fn eq(&self, other: &Self) -> bool {
        (self.run, self.label) == (other.run, other.label)
    }
}
/// Why a file did not get through.
#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// It could not be read.
    File(String),
    /// The pipe did not take it.
    Pipe(PipeError),
}

impl Pouring {
    pub async fn go(self, open: impl Future<Output = Result<PipeWriter, PipeError>>) {
        let (run, disk) = (self.run, self.disk);
        let done = tokio::select! {
            biased;
            _ = self.stopped => return,
            done = pour(open, self.key, self.pieces) => done,
        };
        if let Err(fault) = done {
            let _ = disk.send(Disk::Stuck { run, fault });
        }
    }
}
async fn pour(
    open: impl Future<Output = Result<PipeWriter, PipeError>>,
    key: FileKey,
    mut pieces: mpsc::Receiver<Result<Vec<u8>, String>>,
) -> Result<(), Fault> {
    let mut pipe = open.await.map_err(Fault::Pipe)?;
    let mut records = key.records();
    while let Some(piece) = pieces.recv().await {
        let mut record = piece.map_err(Fault::File)?;
        records
            .seal(&mut record)
            .ok_or_else(|| Fault::File("it could not be encrypted".into()))?;
        pipe.write(&record).await.map_err(Fault::Pipe)?;
    }
    pipe.finish().await.map_err(Fault::Pipe)
}

/// A file that is to come in through a pipe.
pub struct Catching {
    pub run: u32,
    pub size: u64,
    pub key: FileKey,
    /// Gone once nobody wants the file any more, or all of it is here.
    pub writer: Weak<std_mpsc::Sender<Piece>>,
    pub stopped: oneshot::Receiver<()>,
    pub disk: mpsc::UnboundedSender<Disk>,
}
impl Catching {
    pub async fn go(self, mut pipe: PipeReader) {
        let (run, disk) = (self.run, self.disk);
        let caught = tokio::select! {
            biased;
            _ = self.stopped => return,
            caught = catch(&mut pipe, self.size, self.key, &self.writer) => caught,
        };
        let _ = disk.send(match caught {
            Ok(()) => Disk::Came { run },
            Err(why) => Disk::Failed {
                run,
                why: why.into(),
            },
        });
    }
}
async fn catch(
    pipe: &mut PipeReader,
    size: u64,
    key: FileKey,
    writer: &Weak<std_mpsc::Sender<Piece>>,
) -> Result<(), &'static str> {
    const DAMAGED: &str = "what came was damaged";
    let mut records = key.records();
    let places = Arc::new(Semaphore::new(WAITING));
    let mut left = size;
    let mut waiting: Vec<u8> = vec![];
    while left > 0 {
        let length = left.min(RECORD as u64) as usize + TAG;
        while waiting.len() < length {
            match pipe.read().await {
                Ok(Some(more)) if waiting.is_empty() => waiting = more,
                Ok(Some(more)) => waiting.extend(more),
                Ok(None) => return Err(DAMAGED),
                Err(_) => return Err("it broke off on the way"),
            }
        }
        let rest = waiting.split_off(length);
        let mut record = std::mem::replace(&mut waiting, rest);
        records.open(&mut record).ok_or(DAMAGED)?;
        left -= record.len() as u64;
        let place = places.clone().acquire_owned().await.ok();
        // Without it nobody waits for the file, or the thread has said why it ended.
        if let Some(writer) = writer.upgrade() {
            let _ = writer.send(Piece {
                bytes: record,
                _place: place,
            });
        }
    }
    // And nothing more. This also tells the writer that all was read.
    match pipe.read().await {
        Ok(None) if waiting.is_empty() => Ok(()),
        _ => Err(DAMAGED),
    }
}

/// What the room does with a pipe: pass it on to who it is for, under the name of who sent it.
/// `members` has the number of everybody in the room.
pub fn pass_on<F>(
    offer: PipeOffer,
    members: &HashMap<PeerId, u32>,
    open: impl FnOnce(PeerId, &[u8]) -> F,
) where
    F: Future<Output = Result<PipeWriter, PipeError>> + Send + 'static,
{
    let from = offer.peer();
    let way = Label::read(offer.label()).and_then(|label| {
        let member = *members.get(&from)?;
        let (to, _) = members.iter().find(|(_, m)| **m == label.member)?;
        let run = label.run;
        (*to != from).then(|| open(*to, &Label { member, run }.write()))
    });
    let Some(open) = way else {
        offer.refuse(0);
        return;
    };
    tokio::spawn(async move {
        // Each waits for the other, so little of a file is ever here. If one of the two ends
        // early, so does the other: both are dropped.
        let mut to = match open.await {
            Ok(to) => to,
            Err(_) => return offer.refuse(0),
        };
        let Some(mut from) = offer.accept() else {
            return;
        };
        loop {
            match from.read().await {
                Ok(Some(bytes)) if to.write(&bytes).await.is_ok() => {}
                Ok(None) => {
                    let _ = to.finish().await;
                    return;
                }
                _ => return,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_read_as_it_was_written() {
        let label = Label {
            member: 7,
            run: 0x0102_0304,
        };
        assert_eq!(Label::read(&label.write()), Some(label));
        for bad in [&[][..], &[FILE; 8], &[FILE; 10], &[2; 9]] {
            assert_eq!(Label::read(bad), None);
        }
    }

    #[test]
    fn a_record_opens_only_in_its_place() {
        let key = FileKey::new().unwrap();
        let sealed = |bytes: &[&[u8]]| {
            let mut records = key.records();
            let seal = |b: &&[u8]| {
                let mut record = b.to_vec();
                records.seal(&mut record).unwrap();
                record
            };
            bytes.iter().map(seal).collect::<Vec<_>>()
        };
        let [first, second] = &sealed(&[b"one", b"two"])[..] else {
            unreachable!()
        };
        let open = |key: &FileKey, all: &[&Vec<u8>]| {
            let mut records = key.records();
            let open = |r: &&Vec<u8>| {
                let mut record = r.to_vec();
                records.open(&mut record).map(|()| record)
            };
            all.iter().map(open).collect::<Option<Vec<_>>>()
        };
        let whole = open(&key, &[first, second]).unwrap();
        assert_eq!(whole, [b"one", b"two"]);
        assert_eq!(open(&key, &[second, first]), None);
        assert_eq!(open(&key, &[first, first]), None);
        assert_eq!(open(&FileKey::new().unwrap(), &[first]), None);
        let mut damaged = first.clone();
        damaged[1] ^= 1;
        assert_eq!(open(&key, &[&damaged]), None);
    }
}
