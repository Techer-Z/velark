//! What is sent, when, and the logs of both ends. `gns.cpp` writes the same messages and logs.
use crate::Error;
use std::{
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// A player's position, voice, a button press that must arrive in order, and a part of a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Position = 1,
    Voice = 2,
    Event = 3,
    File = 4,
}
/// Those sent on a schedule. The file takes what is left.
pub const TIMED: [Kind; 3] = [Kind::Position, Kind::Voice, Kind::Event];
pub const CHUNK: usize = 16 * 1024;

impl Kind {
    pub fn of(first: u8) -> Option<Self> {
        [Kind::Position, Kind::Voice, Kind::Event, Kind::File]
            .into_iter()
            .find(|k| *k as u8 == first)
    }
    pub fn every(self) -> Duration {
        match self {
            Kind::Position => Duration::from_nanos(1_000_000_000 / 60),
            Kind::Voice => Duration::from_millis(20),
            _ => Duration::from_millis(50),
        }
    }
    pub fn len(self) -> usize {
        match self {
            Kind::Position => 64,
            Kind::Voice => 120,
            Kind::Event => 40,
            Kind::File => CHUNK,
        }
    }
    /// Later than this it is of little use.
    pub fn deadline(self) -> Duration {
        match self {
            Kind::Position => Duration::from_millis(100),
            Kind::Voice => Duration::from_millis(150),
            _ => Duration::from_millis(200),
        }
    }
}

/// What a run sends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Program {
    /// Positions, voice and button presses.
    Game,
    /// The same beside a file as fast as it goes.
    Both,
    /// The file alone.
    Bulk,
    /// A new connection every 100 ms, each with one button press.
    Setup,
}
impl Program {
    pub fn parse(name: &str) -> Result<Self, Error> {
        Ok(match name {
            "game" => Self::Game,
            "both" => Self::Both,
            "bulk" => Self::Bulk,
            "setup" => Self::Setup,
            _ => return Err(format!("no program {name}").into()),
        })
    }
    pub fn timed(self) -> &'static [Kind] {
        if self == Self::Bulk { &[] } else { &TIMED }
    }
    pub fn file(self) -> bool {
        matches!(self, Self::Both | Self::Bulk)
    }
}
pub const SETUP_EVERY: Duration = Duration::from_millis(100);

/// The clock of the system, which both ends share. Nanoseconds since 1970.
pub fn clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}
/// A message of this kind that was due at this time.
pub fn message(kind: Kind, number: u32, due: u64) -> Vec<u8> {
    let mut m = vec![kind as u8; kind.len()];
    m[1..5].copy_from_slice(&number.to_be_bytes());
    m[5..13].copy_from_slice(&due.to_be_bytes());
    m
}

/// A part of the file. It says its own length, so that a stream may have parts of any size.
pub fn file_part(len: usize) -> Vec<u8> {
    let mut m = vec![Kind::File as u8; len];
    m[1..FILE_HEADER].copy_from_slice(&(len as u32).to_be_bytes());
    m
}
const FILE_HEADER: usize = 5;

/// When the client began to send, on both clocks, and when it stops.
#[derive(Clone, Copy)]
pub struct Start {
    pub at: Instant,
    clock: u64,
    pub end: Instant,
}
impl Start {
    pub fn now(length: Duration) -> Self {
        let at = Instant::now();
        Self {
            at,
            clock: clock(),
            end: at + length,
        }
    }
}

/// Sends every message on time, whatever happened to earlier ones.
pub struct Schedule {
    start: Start,
    kinds: &'static [Kind],
    sent: [u32; 3],
    /// How late each message was taken: a sign of a busy machine or a busy sender.
    late: Vec<Duration>,
}
impl Schedule {
    pub fn new(start: Start, kinds: &'static [Kind]) -> Self {
        Self {
            start,
            kinds,
            sent: [0; 3],
            late: Vec::new(),
        }
    }
    fn earliest(&self) -> Option<(Duration, usize)> {
        let at = |i: usize| (self.kinds[i].every() * self.sent[i], i);
        let next = (0..self.kinds.len()).map(at).min()?;
        (self.start.at + next.0 < self.start.end).then_some(next)
    }
    /// When the next message is due.
    pub fn next(&self) -> Option<Instant> {
        self.earliest().map(|(at, _)| self.start.at + at)
    }
    /// Build the next message if it is due. Its age counts from the time it was due, so a
    /// sender that is held up does not hide the wait.
    pub fn take(&mut self) -> Option<(Kind, Vec<u8>)> {
        let (at, i) = self.earliest()?;
        let late = Instant::now().checked_duration_since(self.start.at + at)?;
        self.late.push(late);
        let number = self.sent[i];
        self.sent[i] += 1;
        let due = self.start.clock + at.as_nanos() as u64;
        Some((self.kinds[i], message(self.kinds[i], number, due)))
    }
}

/// Used processor time of this process, and of the whole machine, in ticks of 10 ms.
fn cpu() -> io::Result<(u64, u64)> {
    let numbers = |s: &str| -> Vec<u64> {
        s.split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect()
    };
    let own = fs::read_to_string("/proc/self/stat")?;
    // The name in brackets may hold anything. Then a letter, then numbers from field 4 on.
    let own = numbers(own.rsplit(')').next().unwrap_or_default());
    let all = fs::read_to_string("/proc/stat")?;
    let all = numbers(all.lines().next().unwrap_or_default());
    if own.len() < 12 || all.len() < 8 {
        return Err(io::Error::other("/proc/stat looks different"));
    }
    // Everything but idle, waiting for disks and what the host took away.
    let busy = all[0] + all[1] + all[2] + all[5] + all[6];
    Ok((own[10] + own[11], busy))
}

/// What the client says about its own run.
pub struct Sender {
    file: PathBuf,
    start: Start,
    machine: u64,
    late: Vec<Duration>,
}
impl Sender {
    pub fn new(dir: &Path, start: Start) -> io::Result<Self> {
        Ok(Self {
            file: dir.join("client"),
            start,
            machine: cpu()?.1,
            late: Vec::new(),
        })
    }
    pub fn add(&mut self, plan: Schedule) {
        self.late.extend(plan.late);
    }
    /// Sending is over, but what was sent may still be under way.
    pub fn finish(mut self) -> io::Result<()> {
        let (own, machine) = cpu()?;
        // The two clocks must have run alike, or ages would be wrong.
        let drift = self.start.clock as i128 + self.start.at.elapsed().as_nanos() as i128;
        let drift = (clock() as i128 - drift) / 1000;
        self.late.sort_unstable();
        let late = |p: usize| match self.late.len() {
            0 => 0,
            n => self.late[(n - 1) * p / 100].as_micros(),
        };
        let text = format!(
            "start {}\nlate {} {}\ncpu {own}\nmachine {}\ndrift {drift}\n",
            self.start.clock,
            late(99),
            late(100),
            machine - self.machine
        );
        fs::write(self.file, text)
    }
}

/// What the server received. Written to a file once the run is over.
#[derive(Default)]
pub struct Log {
    text: String,
    /// The current tenth of a second, and the bytes of the file that came in it.
    slot: (u64, u64),
}
impl Log {
    pub fn arrived(&mut self, m: &[u8]) {
        let now = clock();
        if m.first() == Some(&(Kind::File as u8)) {
            return self.file(m.len());
        }
        let number = u32::from_be_bytes(m[1..5].try_into().expect("whole messages"));
        let due = u64::from_be_bytes(m[5..13].try_into().expect("whole messages"));
        let age = now.saturating_sub(due) / 1000;
        let _ = writeln!(self.text, "m {} {number} {age}", m[0]);
    }
    pub fn file(&mut self, bytes: usize) {
        let slot = clock() / 100_000_000;
        if slot != self.slot.0 {
            self.end_slot();
            self.slot = (slot, 0);
        }
        self.slot.1 += bytes as u64;
    }
    fn end_slot(&mut self) {
        let (slot, bytes) = self.slot;
        if bytes > 0 {
            let _ = writeln!(self.text, "f {slot} {bytes}");
        }
    }
    pub fn write(mut self, dir: &Path) -> io::Result<()> {
        self.end_slot();
        let _ = writeln!(self.text, "cpu {}", cpu()?.0);
        fs::write(dir.join("server"), self.text)
    }
}

/// Finds the messages in a stream of bytes. The kind says how long each is.
#[derive(Default)]
pub struct Frames {
    part: Vec<u8>,
    /// Bytes still to come of a part of the file.
    file: usize,
}
impl Frames {
    pub fn push(&mut self, mut data: &[u8], log: &mut Log) -> Result<(), Error> {
        while let Some(&first) = data.first() {
            if self.file > 0 {
                let n = self.file.min(data.len());
                log.file(n);
                self.file -= n;
                data = &data[n..];
                continue;
            }
            let kind = Kind::of(*self.part.first().unwrap_or(&first)).ok_or("unknown kind")?;
            let len = if kind == Kind::File {
                FILE_HEADER
            } else {
                kind.len()
            };
            let n = (len - self.part.len()).min(data.len());
            self.part.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.part.len() == len {
                if kind == Kind::File {
                    let whole = u32::from_be_bytes(self.part[1..].try_into()?) as usize;
                    self.file = whole.checked_sub(len).ok_or("a broken part")?;
                    log.file(len);
                } else {
                    log.arrived(&self.part);
                }
                self.part.clear();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_cut_anywhere_gives_the_same_messages() {
        let mut stream = Vec::new();
        for n in 0..3 {
            for kind in [Kind::Event, Kind::File, Kind::Position, Kind::Voice] {
                match kind {
                    Kind::File => stream.extend(file_part(CHUNK >> n)),
                    _ => stream.extend(message(kind, n, 0)),
                }
            }
        }
        for size in [1, 7, 63, 4096, stream.len()] {
            let (mut frames, mut log) = (Frames::default(), Log::default());
            for piece in stream.chunks(size) {
                frames.push(piece, &mut log).unwrap();
            }
            log.end_slot();
            let bytes = |l: &str| l.rsplit(' ').next().unwrap().parse::<usize>().unwrap();
            let file = log.text.lines().filter(|l| l.starts_with('f')).map(bytes);
            assert_eq!(file.sum::<usize>(), CHUNK + CHUNK / 2 + CHUNK / 4);
            let kinds: Vec<_> = log
                .text
                .lines()
                .filter_map(|l| l.strip_prefix("m "))
                .map(|l| l.rsplit_once(' ').unwrap().0.to_owned())
                .collect();
            let expected = (0..3).flat_map(|n| [3, 1, 2].map(|k| format!("{k} {n}")));
            assert_eq!(kinds, expected.collect::<Vec<_>>());
        }
        assert!(Frames::default().push(&[9], &mut Log::default()).is_err());
    }

    #[test]
    fn everything_due_is_sent_in_turn() {
        let mut start = Start::now(Duration::from_millis(100));
        start.at -= Duration::from_secs(1);
        start.end -= Duration::from_secs(1);
        let mut plan = Schedule::new(start, &TIMED);
        let mut sent = [0; 3];
        let mut last = 0;
        while let Some((kind, m)) = plan.take() {
            assert_eq!(m.len(), kind.len());
            let due = u64::from_be_bytes(m[5..13].try_into().unwrap());
            assert!(due >= last);
            last = due;
            sent[kind as usize - 1] += 1;
        }
        // The seventh position is due just before 100 ms, as 1/60 s is rounded down.
        assert_eq!(sent, [7, 5, 2]);
        assert!(plan.next().is_none());
    }
}
