//! Millisecond timers on Windows.
//!
//! Windows wakes sleeping threads on a tick of 15.6 ms unless a process asks for a finer
//! one. Timers of a few milliseconds then fire up to three times too late. This crate
//! holds the only unsafe code of the workspace, so that the others can forbid it.

/// Asks for a tick of one millisecond until dropped. Does nothing on other systems.
///
/// Windows counts the requests of a process, so guards may overlap.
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

#[cfg(windows)]
mod system {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(milliseconds: u32) -> u32;
        fn timeEndPeriod(milliseconds: u32) -> u32;
    }
    const PERIOD: u32 = 1;
    const NO_ERROR: u32 = 0;

    pub fn begin() -> bool {
        // SAFETY: takes a plain integer and may be called from any thread.
        unsafe { timeBeginPeriod(PERIOD) == NO_ERROR }
    }
    pub fn end() {
        // SAFETY: as above, and `FineTimer` calls it once per accepted request.
        unsafe { timeEndPeriod(PERIOD) };
    }
}
#[cfg(not(windows))]
mod system {
    pub fn begin() -> bool {
        true
    }
    pub fn end() {}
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
}
