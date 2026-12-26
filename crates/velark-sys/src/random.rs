//! Random numbers from the operating system, fit for keys.
use std::io;

/// Fill `bytes`. This waits if the system has just started and is not ready yet. After an
/// error the content of `bytes` must not be used.
pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    system::fill(bytes)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod system {
    use std::{
        ffi::{c_long, c_void},
        fs::File,
        io::{self, ErrorKind, Read},
    };
    unsafe extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
    }
    /// The number of `getrandom`. The function of that name is missing on older Android.
    const GETRANDOM: Option<c_long> = if cfg!(target_arch = "x86_64") {
        // The other kind of program with 32-bit pointers numbers them differently.
        if cfg!(target_pointer_width = "64") {
            Some(318)
        } else {
            None
        }
    } else if cfg!(any(
        target_arch = "aarch64",
        target_arch = "riscv64",
        target_arch = "riscv32",
        target_arch = "loongarch64"
    )) {
        Some(278)
    } else if cfg!(target_arch = "arm") {
        Some(384)
    } else if cfg!(target_arch = "x86") {
        Some(355)
    } else {
        None
    };
    const ENOSYS: i32 = 38;

    pub fn fill(mut bytes: &mut [u8]) -> io::Result<()> {
        let Some(number) = GETRANDOM else {
            return from_files(bytes);
        };
        while !bytes.is_empty() {
            let (at, len): (*mut c_void, usize) = (bytes.as_mut_ptr().cast(), bytes.len());
            // SAFETY: the system writes at most `len` bytes to `at`, which is ours alone.
            // The third argument asks for no special behavior.
            let n = unsafe { syscall(number, at, len, 0 as c_long) };
            match usize::try_from(n) {
                Ok(n) => bytes = bytes.get_mut(n..).ok_or(ErrorKind::InvalidData)?,
                Err(_) => {
                    let e = io::Error::last_os_error();
                    if e.raw_os_error() == Some(ENOSYS) {
                        return from_files(bytes);
                    }
                    if e.kind() != ErrorKind::Interrupted {
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }
    /// For systems before Linux 3.17.
    pub fn from_files(bytes: &mut [u8]) -> io::Result<()> {
        // This one waits until the system has gathered enough, the other does not.
        File::open("/dev/random")?.read_exact(&mut [0])?;
        File::open("/dev/urandom")?.read_exact(bytes)
    }
}

#[cfg(target_vendor = "apple")]
mod system {
    use std::{ffi::c_void, io};
    unsafe extern "C" {
        fn CCRandomGenerateBytes(bytes: *mut c_void, count: usize) -> i32;
    }
    pub fn fill(bytes: &mut [u8]) -> io::Result<()> {
        // SAFETY: the system writes exactly `bytes.len()` bytes to memory that is ours alone.
        match unsafe { CCRandomGenerateBytes(bytes.as_mut_ptr().cast(), bytes.len()) } {
            0 => Ok(()),
            code => Err(io::Error::other(format!("no random numbers, code {code}"))),
        }
    }
}

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))
))]
mod system {
    use std::{ffi::c_void, io};
    unsafe extern "C" {
        fn getentropy(bytes: *mut c_void, count: usize) -> i32;
    }
    pub fn fill(bytes: &mut [u8]) -> io::Result<()> {
        // It gives no more than 256 bytes at once.
        for part in bytes.chunks_mut(256) {
            // SAFETY: the system writes `part.len()` bytes to memory that is ours alone.
            if unsafe { getentropy(part.as_mut_ptr().cast(), part.len()) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
mod system {
    use std::{ffi::c_void, io, ptr::null_mut};
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(which: *mut c_void, bytes: *mut u8, count: u32, flags: u32) -> i32;
    }
    /// The generator that the system prefers, in place of naming one.
    const PREFERRED: u32 = 2;
    pub fn fill(bytes: &mut [u8]) -> io::Result<()> {
        for part in bytes.chunks_mut(1 << 20) {
            // SAFETY: the system writes `part.len()` bytes to memory that is ours alone. The
            // length fits, and no generator is named, as the flag demands.
            let status = unsafe {
                BCryptGenRandom(null_mut(), part.as_mut_ptr(), part.len() as u32, PREFERRED)
            };
            if status < 0 {
                return Err(io::Error::other(format!(
                    "no random numbers, status {status:#x}"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not a test of quality, which is the system's affair, but that all of it is filled.
    fn all_of_it_is_filled(fill: fn(&mut [u8]) -> io::Result<()>) {
        fill(&mut []).unwrap();
        for len in [1, 31, 32, 257, 5000] {
            let mut seen = vec![0u8; len];
            // A byte stays 0 forty times in a row once in 2^320 tries.
            for _ in 0..40 {
                let mut bytes = vec![0; len];
                fill(&mut bytes).unwrap();
                seen.iter_mut().zip(bytes).for_each(|(s, b)| *s |= b);
            }
            assert!(seen.iter().all(|&s| s != 0), "{len} bytes");
        }
        let (mut a, mut b) = ([0; 32], [0; 32]);
        fill(&mut a).unwrap();
        fill(&mut b).unwrap();
        assert_ne!(a, b);
    }
    #[test]
    fn random_numbers_fill_everything() {
        all_of_it_is_filled(random);
    }
    #[test]
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn so_do_those_of_old_systems() {
        all_of_it_is_filled(system::from_files);
    }
}
