use std::path::Path;

pub(super) const AVAILABLE: bool = cfg!(target_os = "macos");

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Loading,
    Ready,
    Failed,
}

pub(super) struct Clock {
    pub status: Status,
    pub position: f64,
    pub duration: f64,
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::{
        ffi::{CString, c_char, c_void},
        ptr::NonNull,
    };

    unsafe extern "C" {
        fn draw_media_open(path: *const c_char, video: bool) -> *mut c_void;
        fn draw_media_close(handle: *mut c_void);
        fn draw_media_play(handle: *mut c_void, play: bool);
        fn draw_media_seek(handle: *mut c_void, seconds: f64);
        fn draw_media_time(handle: *mut c_void, position: *mut f64, duration: *mut f64) -> i32;
        fn draw_media_frame(
            handle: *mut c_void,
            out: *mut u8,
            capacity: usize,
            width: *mut i32,
            height: *mut i32,
        ) -> bool;
    }

    pub(crate) struct Player(NonNull<c_void>);

    impl Player {
        pub fn open(path: &Path, video: bool) -> Option<Self> {
            let path = CString::new(path.to_str()?).ok()?;
            // The shim takes a copy of the path and returns an owned player.
            NonNull::new(unsafe { draw_media_open(path.as_ptr(), video) }).map(Self)
        }

        pub fn play(&self, play: bool) {
            unsafe { draw_media_play(self.0.as_ptr(), play) }
        }

        pub fn seek(&self, seconds: f64) {
            unsafe { draw_media_seek(self.0.as_ptr(), seconds) }
        }

        pub fn clock(&self) -> Clock {
            let (mut position, mut duration) = (0., 0.);
            let status = unsafe { draw_media_time(self.0.as_ptr(), &mut position, &mut duration) };
            let elapsed = |value: f64| if value.is_finite() { value.max(0.) } else { 0. };
            Clock {
                status: match status {
                    1 => Status::Ready,
                    -1 => Status::Failed,
                    _ => Status::Loading,
                },
                position: elapsed(position),
                duration: elapsed(duration),
            }
        }

        pub fn copy_frame(&self, buffer: &mut [u8]) -> Option<(i32, i32)> {
            let (mut w, mut h) = (0, 0);
            let copied = unsafe {
                draw_media_frame(
                    self.0.as_ptr(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut w,
                    &mut h,
                )
            };
            copied.then_some((w, h))
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            // The pointer is released exactly once, on the owning UI thread.
            unsafe { draw_media_close(self.0.as_ptr()) }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;

    pub(crate) struct Player;

    impl Player {
        pub fn open(_: &Path, _: bool) -> Option<Self> {
            None
        }
        pub fn play(&self, _: bool) {}
        pub fn seek(&self, _: f64) {}
        pub fn clock(&self) -> Clock {
            unreachable!("player unavailable")
        }
        pub fn copy_frame(&self, _: &mut [u8]) -> Option<(i32, i32)> {
            None
        }
    }
}

pub(super) use platform::Player;
