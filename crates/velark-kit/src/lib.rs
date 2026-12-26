//! Experimental framework for rooms, shared state, calls and streams.
#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod calls;
mod event;
mod handle;
mod hello;
mod hub;
mod jitter;
mod keys;
mod node;
mod part;
mod pipes;
mod rooms;
mod state;
mod streams;
mod wire;

#[cfg(test)]
mod sim;

pub use calls::{AnswerError, Call, CallError, MAX_CALL_BODY};
pub use event::{Event, Reason};
pub use handle::Room;
pub use hello::Limits;
pub use jitter::Frame;
pub use keys::{key_from_text, key_to_text, stored_identity};
pub use node::{Error, Node};
pub use part::{MemberId, PeerId, RoomId};
pub use pipes::{MAX_PIPE_LABEL, PipeError, PipeOffer, PipeReader, PipeWriter};
pub use rooms::{JoinError, JoinRequest, RoomError};
pub use state::StateError;
pub use streams::{Route, Stream, StreamError, StreamId, StreamKind};
pub use velark_native::{Identity, PublicKey};

#[cfg(test)]
mod attack;
