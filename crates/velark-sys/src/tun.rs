//! A TUN device of Linux: a network adapter whose other end is this program. Reading gives
//! one IP packet, writing takes one. It goes away when the file is closed.
use std::{
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, RawFd},
        unix::fs::OpenOptionsExt,
    },
    time::Duration,
};

/// `_IOW('T', 202, int)`, as most architectures number it.
const TUNSETIFF: u64 = 0x4004_54ca;
const IFF_TUN: i16 = 0x0001;
/// Plain packets, without four bytes of information in front.
const IFF_NO_PI: i16 = 0x1000;
const O_NONBLOCK: i32 = 0o4000;
const POLLIN: i16 = 1;
const NAME: usize = 16;

/// `struct ifreq`, of which only the name and the flags matter here.
#[repr(C)]
struct Request {
    name: [u8; NAME],
    flags: i16,
    rest: [u8; 22],
}
#[repr(C)]
struct PollFd {
    fd: RawFd,
    events: i16,
    returned: i16,
}
unsafe extern "C" {
    fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
    fn poll(fds: *mut PollFd, count: std::ffi::c_ulong, milliseconds: i32) -> i32;
}

/// Make the adapter `name`, which needs `CAP_NET_ADMIN`. The file does not block, and the
/// name returned is the one the system gave: `%d` in it becomes a number.
pub fn open(name: &str) -> io::Result<(File, String)> {
    if cfg!(any(
        target_arch = "mips",
        target_arch = "mips64",
        target_arch = "powerpc",
        target_arch = "powerpc64",
        target_arch = "sparc64"
    )) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    if name.is_empty() || name.len() >= NAME || name.contains(['\0', '/']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(O_NONBLOCK)
        .open("/dev/net/tun")?;
    let mut request = Request {
        name: [0; NAME],
        flags: IFF_TUN | IFF_NO_PI,
        rest: [0; 22],
    };
    request.name[..name.len()].copy_from_slice(name.as_bytes());
    // SAFETY: the file is open, and `request` is as long as the `struct ifreq` that this
    // call reads and writes, and outlives it.
    if unsafe { ioctl(file.as_raw_fd(), TUNSETIFF as _, &raw mut request) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let end = request.name.iter().position(|&b| b == 0).unwrap_or(NAME);
    let name = String::from_utf8_lossy(&request.name[..end]).into_owned();
    Ok((file, name))
}

/// Wait at most `most` until there may be something to read.
pub fn wait_readable(file: &File, most: Duration) -> io::Result<()> {
    let mut fds = PollFd {
        fd: file.as_raw_fd(),
        events: POLLIN,
        returned: 0,
    };
    let milliseconds = i32::try_from(most.as_millis()).unwrap_or(i32::MAX);
    // SAFETY: one entry is given, which outlives the call.
    match unsafe { poll(&raw mut fds, 1, milliseconds) } {
        -1 => match io::Error::last_os_error() {
            e if e.kind() == io::ErrorKind::Interrupted => Ok(()),
            e => Err(e),
        },
        _ => Ok(()),
    }
}
