//! C interface for independently built editor generations in a trusted dev session.
use std::{ffi::c_void, path::Path};

pub const VERSION: u32 = 1;
pub const CLOSED: i32 = 0;
pub const RELOAD: i32 = 1;
pub const FAILED: i32 = 2;

pub const NEXT_BOARD_REQUEST: u32 = 1;
pub const REPLY_TO_BOARD: u32 = 2;
pub const RELOAD_READY: u32 = 3;
pub const NATIVE_MENU: u32 = 4;
pub const EDITOR_STARTED: u32 = 5;

#[derive(Clone, Copy)]
#[repr(C)]
pub struct Bytes {
    pub data: *const u8,
    pub len: usize,
}

impl Bytes {
    pub fn new(bytes: &[u8]) -> Self {
        Self { data: bytes.as_ptr(), len: bytes.len() }
    }

    /// The caller must keep the backing storage live and immutable for the borrow.
    pub unsafe fn as_slice<'a>(self) -> &'a [u8] {
        if self.len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.data, self.len) }
        }
    }

    /// Same lifetime requirements as `as_slice`.
    #[allow(dead_code)] // Used by the editor dylib, not the resident binary.
    pub unsafe fn as_path<'a>(self) -> &'a Path {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        Path::new(OsStr::from_bytes(unsafe { self.as_slice() }))
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Host {
    pub context: *mut c_void,
    // Returned bytes are valid through the next call; never mutate or free them.
    pub call: unsafe extern "C" fn(*mut c_void, u32, Bytes) -> Bytes,
}

impl Host {
    // Copy on return so callers cannot accidentally keep a view across calls.
    pub fn request(self, op: u32, data: &[u8]) -> Vec<u8> {
        unsafe { (self.call)(self.context, op, Bytes::new(data)).as_slice().to_vec() }
    }
}

#[repr(C)]
pub struct Launch {
    pub host: Host,
    pub directory: Bytes,
    pub open: Bytes,
    pub resume: u32,
    // Borrowed, zero-sized raylib-rs tokens. Both sides use the locked bindings.
    // The resident host owns and drops the real handle and calls on its window thread.
    pub window: *mut c_void,
    pub thread: *const c_void,
}

pub type Version = extern "C" fn() -> u32;
pub type Validate = unsafe extern "C" fn(Bytes) -> u32;
pub type Run = unsafe extern "C" fn(*const Launch) -> i32;
