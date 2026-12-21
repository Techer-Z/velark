//! Experimental, **unaudited** encrypted UDP transport for interactive traffic.
//!
//! The protocol core performs no I/O and never reads a clock: feed [`Endpoint`]
//! received datagrams plus the current time, and it returns datagrams to send.
//!
//! * Handshake: `Noise_IK_25519_ChaChaPoly_BLAKE2s` through `snow`, with pinned
//!   X25519 peer keys on both sides and a stateless cookie round trip first.
//! * Transport: AES-256-GCM through `ring`, HKDF-SHA256 epoch keys.
//! * Delivery: unordered, latest-wins and reliable-ordered channels sharing one
//!   congestion controller, none of which blocks another.
//!
//! See `docs/protocol.md` in this crate for the wire format and threat model.
//!
#![forbid(unsafe_code)]

mod channel;
mod connection;
mod crypto;
mod endpoint;
mod handshake;
mod recovery;
mod replay;
mod wire;

pub use channel::{ChannelConfig, Mode};
pub use connection::{CloseReason, SendError, Sent, Stats};
pub use endpoint::{Config, ConfigError, ConnId, Endpoint, Event};
pub use handshake::{Identity, PublicKey};
pub use wire::{MAX_DATAGRAM, MAX_FRAGMENT};

#[cfg(test)]
mod sim;
