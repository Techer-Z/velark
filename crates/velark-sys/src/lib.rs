//! What Velark asks of the operating system and the standard library does not offer.
//!
//! This crate holds the only unsafe code of the workspace, so that the others can forbid
//! it. Everything it exports is safe to call. It declares the few system calls it needs
//! itself and depends on no other crate.
mod aes;
mod erase;
mod random;
mod timer;
pub mod udp;

pub use aes::Aes256Gcm;
pub use erase::{Zeroize, Zeroizing};
pub use random::random;
pub use timer::{FineTimer, wait_readable};
