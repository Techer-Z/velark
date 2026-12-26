//! Network adapters of Windows through `wintun.dll`, the signed library of the WireGuard
//! project from <https://www.wintun.net>. It is loaded while running, from a path that the
//! caller names, so nothing of it is built in. Making an adapter needs an administrator.
use std::{
    ffi::{OsStr, c_void},
    io,
    os::windows::ffi::OsStrExt,
    path::Path,
    time::Duration,
};

type Handle = *mut c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
    fn GetProcAddress(module: Handle, name: *const u8) -> *const c_void;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
}
/// Look for what the library needs beside it and in System32 only.
const SEARCH: u32 = 0x100 | 0x800;
const NO_MORE_ITEMS: i32 = 259;
const BUFFER_OVERFLOW: i32 = 111;
/// Bytes of each of the two rings, a power of two that the library accepts.
const RING: u32 = 1 << 22;

type Create = unsafe extern "system" fn(*const u16, *const u16, *const c_void) -> Handle;
type Close = unsafe extern "system" fn(Handle);
type Start = unsafe extern "system" fn(Handle, u32) -> Handle;
type End = unsafe extern "system" fn(Handle);
type ReadEvent = unsafe extern "system" fn(Handle) -> Handle;
type Receive = unsafe extern "system" fn(Handle, *mut u32) -> *const u8;
type Release = unsafe extern "system" fn(Handle, *const u8);
type Allocate = unsafe extern "system" fn(Handle, u32) -> *mut u8;
type SendPacket = unsafe extern "system" fn(Handle, *const u8);

struct Functions {
    create: Create,
    close: Close,
    start: Start,
    end: End,
    read_event: ReadEvent,
    receive: Receive,
    release: Release,
    allocate: Allocate,
    send: SendPacket,
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

impl Functions {
    fn load(library: &Path) -> io::Result<Self> {
        // A relative name would be searched for, where anybody may have put a file.
        if !library.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if !library.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "{} is missing. Get wintun.dll from https://www.wintun.net and put it there",
                    library.display()
                ),
            ));
        }
        let name = wide(library.as_os_str());
        // SAFETY: the name ends in zero. Loading runs the code of the library, which is the
        // one the caller chose to trust.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), SEARCH) };
        if module.is_null() {
            return Err(io::Error::last_os_error());
        }
        macro_rules! find {
            ($name:literal, $signature:ty) => {{
                // SAFETY: the module stays loaded, and the name ends in zero.
                let found = unsafe { GetProcAddress(module, concat!($name, "\0").as_ptr()) };
                if found.is_null() {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: wintun.h declares this function with the signature of the field.
                unsafe { std::mem::transmute::<*const c_void, $signature>(found) }
            }};
        }
        Ok(Self {
            create: find!("WintunCreateAdapter", Create),
            close: find!("WintunCloseAdapter", Close),
            start: find!("WintunStartSession", Start),
            end: find!("WintunEndSession", End),
            read_event: find!("WintunGetReadWaitEvent", ReadEvent),
            receive: find!("WintunReceivePacket", Receive),
            release: find!("WintunReleaseReceivePacket", Release),
            allocate: find!("WintunAllocateSendPacket", Allocate),
            send: find!("WintunSendPacket", SendPacket),
        })
    }
}

/// An adapter with a session on it. Both go when this is dropped.
pub struct Adapter {
    functions: Functions,
    adapter: Handle,
    session: Handle,
}
// SAFETY: the library allows its session functions to be called from any thread, and the
// handles are only given up when nobody else holds the adapter.
unsafe impl Send for Adapter {}
// SAFETY: as above.
unsafe impl Sync for Adapter {}

impl Adapter {
    /// Make the adapter `name` with the library at `library`, an absolute path.
    pub fn create(library: &Path, name: &str) -> io::Result<Self> {
        let functions = Functions::load(library)?;
        let name = wide(OsStr::new(name));
        let kind = wide(OsStr::new("Velark"));
        // SAFETY: both names end in zero, and no identifier is asked for.
        let adapter = unsafe { (functions.create)(name.as_ptr(), kind.as_ptr(), std::ptr::null()) };
        if adapter.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the adapter was just made.
        let session = unsafe { (functions.start)(adapter, RING) };
        if session.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: nothing else has the handle.
            unsafe { (functions.close)(adapter) };
            return Err(error);
        }
        Ok(Self {
            functions,
            adapter,
            session,
        })
    }

    /// Hand the next packet to `packet`. False if there is none.
    pub fn receive(&self, packet: impl FnOnce(&[u8])) -> io::Result<bool> {
        let mut size = 0;
        // SAFETY: the session is open while `self` lives.
        let data = unsafe { (self.functions.receive)(self.session, &mut size) };
        if data.is_null() {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(NO_MORE_ITEMS) => Ok(false),
                _ => Err(error),
            };
        }
        // SAFETY: the library gave `size` bytes at `data`, which stay until released.
        packet(unsafe { std::slice::from_raw_parts(data, size as usize) });
        // SAFETY: released once, and not looked at again.
        unsafe { (self.functions.release)(self.session, data) };
        Ok(true)
    }

    /// Wait at most `most` for a packet.
    pub fn wait(&self, most: Duration) {
        let milliseconds = u32::try_from(most.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: the event belongs to the session, which is open.
        unsafe { WaitForSingleObject((self.functions.read_event)(self.session), milliseconds) };
    }

    /// Give a packet to the system. Dropped if its ring is full.
    pub fn send(&self, packet: &[u8]) -> io::Result<()> {
        let size = u32::try_from(packet.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        if size == 0 || size > 0xffff {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: the session is open, and the size is one the library accepts.
        let data = unsafe { (self.functions.allocate)(self.session, size) };
        if data.is_null() {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(BUFFER_OVERFLOW) => Ok(()),
                _ => Err(error),
            };
        }
        // SAFETY: the library gave room for `size` bytes, which `packet` has.
        unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), data, packet.len()) };
        // SAFETY: allocated above, and sent once.
        unsafe { (self.functions.send)(self.session, data) };
        Ok(())
    }
}
impl Drop for Adapter {
    fn drop(&mut self) {
        // SAFETY: nobody else can use the handles any more, and this is their only end.
        unsafe {
            (self.functions.end)(self.session);
            (self.functions.close)(self.adapter);
        }
    }
}
