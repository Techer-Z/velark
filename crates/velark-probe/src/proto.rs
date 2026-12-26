//! What the two sides say to each other. Integers are big-endian, and every decoder
//! takes exact lengths only, so a strange peer gets `None`.
use std::time::{Duration, Instant};
use velark_native::{ChannelConfig, CloseReason, ConnId, Event};

/// Requests and reports.
pub const CONTROL: u8 = 1;
/// Small messages that the server sends straight back.
pub const PING: u8 = 2;
/// 50 frames per second in each direction.
pub const VOICE: u8 = 3;
/// Reliable events that the server sends straight back.
pub const EVENTS: u8 = 4;
/// Bulk transfers.
pub const BULK: u8 = 5;

/// Longest message outside the bulk channel.
pub const SMALL: usize = 256;
pub const PING_LEN: usize = 64;
pub const VOICE_LEN: usize = 160;
pub const TOKEN_LEN: usize = 16;
/// One bulk message: a marker byte and filler.
pub const CHUNK: usize = 8 * 1024;
/// Longest measurement that a server takes part in.
pub const MAX_SECONDS: u16 = 600;
/// Longest bulk transfer in one direction that a server takes part in.
pub const MAX_BULK_MS: u32 = 30_000;
pub const FRAME: Duration = Duration::from_millis(20);
/// Far longer than an outage that a change of network causes.
pub const IDLE: Duration = Duration::from_secs(45);

/// Token that the client shows to the plain UDP echo.
pub type Token = [u8; TOKEN_LEN];

/// Both sides must declare the same channels.
pub fn channels() -> Vec<ChannelConfig> {
    let small = |c: ChannelConfig| c.max_message(SMALL).queue_bytes(16 * 1024);
    vec![
        small(ChannelConfig::reliable(CONTROL)).priority(0),
        small(ChannelConfig::unordered(VOICE))
            .priority(16)
            .max_age(Duration::from_millis(150)),
        small(ChannelConfig::reliable(EVENTS)).priority(32),
        small(ChannelConfig::unordered(PING))
            .priority(48)
            .max_age(Duration::from_secs(1)),
        ChannelConfig::reliable(BULK)
            .priority(160)
            .max_message(CHUNK)
            .queue_bytes(512 * 1024)
            .window(512),
    ]
}

/// What the server saw of the client's voice, and of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub sent: u32,
    pub received: u32,
    pub late: u32,
    pub jitter_us: u32,
    pub longest_gap_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// Begin: send voice for at most this long.
    Start {
        seconds: u16,
    },
    Welcome {
        echo_port: u16,
        token: Token,
    },
    /// Send bulk data for this long.
    Download {
        ms: u32,
    },
    /// The client stopped its voice. Stop yours and report.
    Finish,
    Voice(Report),
    Uploaded {
        bytes: u64,
        micros: u64,
    },
    /// Sent every second.
    Status {
        migrations: u32,
        datagram: u16,
    },
}

/// Cursor over a received message.
struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*head)
    }
    fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_be_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_be_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_be_bytes)
    }
}

impl Control {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![];
        match *self {
            Self::Start { seconds } => {
                out.push(1);
                out.extend(seconds.to_be_bytes());
            }
            Self::Welcome { echo_port, token } => {
                out.push(2);
                out.extend(echo_port.to_be_bytes());
                out.extend(token);
            }
            Self::Download { ms } => {
                out.push(3);
                out.extend(ms.to_be_bytes());
            }
            Self::Finish => out.push(4),
            Self::Voice(r) => {
                out.push(5);
                for n in [r.sent, r.received, r.late, r.jitter_us, r.longest_gap_ms] {
                    out.extend(n.to_be_bytes());
                }
            }
            Self::Uploaded { bytes, micros } => {
                out.push(6);
                out.extend(bytes.to_be_bytes());
                out.extend(micros.to_be_bytes());
            }
            Self::Status {
                migrations,
                datagram,
            } => {
                out.push(7);
                out.extend(migrations.to_be_bytes());
                out.extend(datagram.to_be_bytes());
            }
        }
        out
    }
    pub fn decode(data: &[u8]) -> Option<Self> {
        let (&kind, rest) = data.split_first()?;
        let mut r = Reader(rest);
        let message = match kind {
            1 => Self::Start { seconds: r.u16()? },
            2 => Self::Welcome {
                echo_port: r.u16()?,
                token: r.take()?,
            },
            3 => Self::Download { ms: r.u32()? },
            4 => Self::Finish,
            5 => Self::Voice(Report {
                sent: r.u32()?,
                received: r.u32()?,
                late: r.u32()?,
                jitter_us: r.u32()?,
                longest_gap_ms: r.u32()?,
            }),
            6 => Self::Uploaded {
                bytes: r.u64()?,
                micros: r.u64()?,
            },
            7 => Self::Status {
                migrations: r.u32()?,
                datagram: r.u16()?,
            },
            _ => return None,
        };
        r.0.is_empty().then_some(message)
    }
}

/// Head of a ping, voice frame or event. The time is on the sender's clock, so only
/// the sender can read a delay from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub seq: u32,
    pub micros: u64,
    /// Which part of the run sent it.
    pub phase: u8,
}
impl Stamp {
    pub const LEN: usize = 13;
    /// Write it at the start of `out`.
    pub fn write(&self, out: &mut [u8]) {
        out[..4].copy_from_slice(&self.seq.to_be_bytes());
        out[4..12].copy_from_slice(&self.micros.to_be_bytes());
        out[12] = self.phase;
    }
    pub fn read(data: &[u8]) -> Option<Self> {
        let mut r = Reader(data);
        Some(Self {
            seq: r.u32()?,
            micros: r.u64()?,
            phase: r.take::<1>()?[0],
        })
    }
}

/// An [`Event`] that owns its payload, to be handled after the socket is free again.
pub enum In {
    Connected(ConnId),
    Closed(ConnId, CloseReason),
    Message(ConnId, u8, Vec<u8>, Instant),
}
impl From<Event<'_>> for In {
    fn from(e: Event<'_>) -> Self {
        match e {
            Event::Connected { conn, .. } => Self::Connected(conn),
            Event::Closed { conn, reason } => Self::Closed(conn, reason),
            Event::Message {
                conn,
                channel,
                payload,
            } => Self::Message(conn, channel, payload.to_vec(), Instant::now()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_messages_survive_the_trip() {
        let report = Report {
            sent: 1,
            received: 2,
            late: 3,
            jitter_us: 4,
            longest_gap_ms: u32::MAX,
        };
        for message in [
            Control::Start { seconds: 30 },
            Control::Welcome {
                echo_port: 7371,
                token: [9; TOKEN_LEN],
            },
            Control::Download { ms: 5000 },
            Control::Finish,
            Control::Voice(report),
            Control::Uploaded {
                bytes: 1 << 40,
                micros: 7,
            },
            Control::Status {
                migrations: 2,
                datagram: 1452,
            },
        ] {
            let bytes = message.encode();
            assert!(bytes.len() <= SMALL);
            assert_eq!(Control::decode(&bytes), Some(message));
            // Neither a short nor a long one is taken.
            assert_eq!(Control::decode(&bytes[..bytes.len() - 1]), None);
            assert_eq!(Control::decode(&[&bytes[..], &[0]].concat()), None);
        }
        assert_eq!(Control::decode(&[99]), None);
    }
}
