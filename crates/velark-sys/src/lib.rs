//! What Velark asks of the operating system and the standard library does not offer.
//!
//! This crate holds the only unsafe code of the workspace, so that the others can forbid
//! it. Everything it exports is safe to call. It declares the few system calls it needs
//! itself and depends on no other crate.
mod erase;
pub mod heap;
mod timer;
#[cfg(target_os = "linux")]
pub mod tun;
pub mod udp;
#[cfg(windows)]
pub mod wintun;

pub use erase::{Zeroize, Zeroizing};
pub use timer::{FineTimer, wait_readable};
