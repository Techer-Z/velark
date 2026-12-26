//! Waiting on Windows: millisecond timers, and for datagrams without losing any.
//!
//! Windows wakes sleeping threads on a tick of 15.6 ms unless a process asks for a finer
//! one. Timers of a few milliseconds then fire up to three times too late. A receive that
//! times out there can also take a datagram with it, see [`wait_readable`]. This crate
//! holds the only unsafe code of the workspace, so that the others can forbid it.

use std::{io, net::UdpSocket, time::Duration};

/// Asks for a tick of one millisecond until dropped. Does nothing on other systems.
///
/// Windows counts the requests of a process, so guards may overlap. Windows 11 ignores them
/// while a process has no visible window, unless told not to, which this does as well.
#[derive(Debug)]
#[must_use = "the request ends when this is dropped"]
pub struct FineTimer {
    granted: bool,
}

impl FineTimer {
    pub fn request() -> Self {
        Self {
            granted: system::begin(),
        }
    }
    /// Whether the system accepted the request, or needs none.
    pub fn granted(&self) -> bool {
        self.granted
    }
}
impl Drop for FineTimer {
    fn drop(&mut self) {
        // Every accepted request has to be matched by exactly one release.
        if self.granted {
            system::end();
        }
    }
}

/// Wait until `socket` has something to read, for at most this long in whole milliseconds,
/// but at least one. Returns at once on other systems.
///
/// Use it with a nonblocking socket in place of a read timeout. On Windows a receive that
/// times out just as a datagram arrives can lose it, or fail with `WSA_IO_PENDING`.
pub fn wait_readable(socket: &UdpSocket, most: Duration) -> io::Result<()> {
    let ms = most.as_millis().clamp(1, i32::MAX as u128);
    system::wait_readable(socket, ms as i32)
}

#[cfg(windows)]
mod system {
    use std::{ffi::c_void, io, net::UdpSocket, os::windows::io::AsRawSocket, sync::Once};

    /// `WSAPOLLFD`
    #[repr(C)]
    struct PollFd {
        socket: usize,
        events: i16,
        returned: i16,
    }
    const POLLRDNORM: i16 = 0x100;
    const SOCKET_ERROR: i32 = -1;

    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSAPoll(sockets: *mut PollFd, count: u32, milliseconds: i32) -> i32;
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(milliseconds: u32) -> u32;
        fn timeEndPeriod(milliseconds: u32) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessInformation(
            process: *mut c_void,
            class: i32,
            to: *mut c_void,
            size: u32,
        ) -> i32;
        fn SetProcessInformation(
            process: *mut c_void,
            class: i32,
            from: *const c_void,
            size: u32,
        ) -> i32;
    }
    /// `PROCESS_POWER_THROTTLING_STATE`
    #[repr(C)]
    struct Throttling {
        version: u32,
        /// What the process decides itself, and what it decided.
        control: u32,
        state: u32,
    }
    const PROCESS_POWER_THROTTLING: i32 = 4;
    const IGNORE_TIMER_RESOLUTION: u32 = 4;

    /// Keep the fine tick while no window is visible. It has no effect without a request,
    /// so nothing has to take it back.
    fn insist() {
        let size = size_of::<Throttling>() as u32;
        let mut now = Throttling {
            version: 1,
            control: 0,
            state: 0,
        };
        // SAFETY: the handle always stands for this process, and both calls get a struct of
        // the size they are told, which outlives them. Older systems refuse, and need none
        // of this.
        unsafe {
            let process = GetCurrentProcess();
            let to = (&raw mut now).cast();
            if GetProcessInformation(process, PROCESS_POWER_THROTTLING, to, size) == 0 {
                (now.control, now.state) = (0, 0);
            }
            if now.control & IGNORE_TIMER_RESOLUTION != 0 {
                // The program has its own opinion.
                return;
            }
            now.version = 1;
            now.control |= IGNORE_TIMER_RESOLUTION;
            now.state &= !IGNORE_TIMER_RESOLUTION;
            let from = (&raw const now).cast();
            SetProcessInformation(process, PROCESS_POWER_THROTTLING, from, size);
        }
    }
    const PERIOD: u32 = 1;
    const NO_ERROR: u32 = 0;

    pub fn begin() -> bool {
        static INSISTED: Once = Once::new();
        INSISTED.call_once(insist);
        // SAFETY: takes a plain integer and may be called from any thread.
        unsafe { timeBeginPeriod(PERIOD) == NO_ERROR }
    }
    pub fn end() {
        // SAFETY: as above, and `FineTimer` calls it once per accepted request.
        unsafe { timeEndPeriod(PERIOD) };
    }
    pub fn wait_readable(socket: &UdpSocket, milliseconds: i32) -> io::Result<()> {
        let mut one = PollFd {
            socket: socket.as_raw_socket() as usize,
            events: POLLRDNORM,
            returned: 0,
        };
        // SAFETY: points to one element that outlives the call, and the borrow keeps the
        // socket open.
        match unsafe { WSAPoll(&mut one, 1, milliseconds) } {
            SOCKET_ERROR => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }
}
#[cfg(not(windows))]
mod system {
    pub fn begin() -> bool {
        true
    }
    pub fn end() {}
    pub fn wait_readable(_: &std::net::UdpSocket, _: i32) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_overlap() {
        let first = FineTimer::request();
        let second = FineTimer::request();
        assert!(first.granted() && second.granted());
        drop(first);
        assert!(second.granted());
    }

    /// Windows 11 takes the fine clock back after about three seconds from a program without
    /// a visible window, such as this one.
    #[cfg(windows)]
    #[test]
    fn stays_fine_without_a_window() {
        use std::{sync::mpsc, thread, time::Instant};
        let _timer = FineTimer::request();
        // Not `sleep`, which has a fine clock of its own, and not the read timeout of a
        // socket, which Windows Server prolongs by 10 ms whatever the clock.
        let (_sender, never) = mpsc::channel::<()>();
        let ms = Duration::from_millis(1);
        thread::sleep(5000 * ms);
        let mut waits: Vec<_> = (0..101)
            .map(|_| {
                let start = Instant::now();
                assert!(never.recv_timeout(ms).is_err());
                start.elapsed()
            })
            .collect();
        waits.sort();
        // On the coarse tick each takes 15.6 ms. A busy machine delays many, but not all.
        assert!(waits[10] < 8 * ms, "{:?}", waits[10]);
    }

    #[cfg(windows)]
    #[test]
    fn waits_for_a_datagram_and_no_longer() {
        use std::time::Instant;
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let start = Instant::now();
        wait_readable(&socket, Duration::from_millis(50)).unwrap();
        assert!(start.elapsed() >= Duration::from_millis(45));
        socket.send_to(b"x", socket.local_addr().unwrap()).unwrap();
        let start = Instant::now();
        wait_readable(&socket, Duration::from_secs(20)).unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
