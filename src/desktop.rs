//! Owns the native window and graphics context independently of the editor runtime.
use raylib::prelude::{RaylibHandle, RaylibThread, TraceLogLevel};

pub(crate) struct DesktopWindow {
    handle: RaylibHandle,
    thread: RaylibThread,
}

impl DesktopWindow {
    pub(crate) fn open(background: bool) -> Self {
        if background {
            configure_background_window();
        }
        let log_level = if log::log_enabled!(log::Level::Debug) {
            TraceLogLevel::LOG_DEBUG
        } else {
            TraceLogLevel::LOG_WARNING
        };
        let (mut handle, thread) = raylib::init()
            .log_level(log_level)
            .size(1280, 720)
            .resizable()
            .msaa_4x()
            .title("Draw app")
            .build();
        handle.set_window_min_size(480, 360);
        handle.set_exit_key(None);
        Self { handle, thread }
    }

    pub(crate) fn context(&mut self) -> (&mut RaylibHandle, &RaylibThread) {
        (&mut self.handle, &self.thread)
    }
}

fn configure_background_window() {
    // raylib-rs 5.5.1's builder has no hidden/focus hints. Raylib's
    // SetConfigFlags accumulates flags, including those the builder adds.
    unsafe {
        use raylib::ffi::ConfigFlags::*;
        raylib::ffi::SetConfigFlags(FLAG_WINDOW_HIDDEN as u32 | FLAG_WINDOW_UNFOCUSED as u32);
    }
    #[cfg(target_os = "macos")]
    {
        // The bundled GLFW 3.4 otherwise registers a regular Cocoa app even
        // for an invisible window. Init hints must precede Raylib's glfwInit.
        const GLFW_COCOA_MENUBAR: std::ffi::c_int = 0x0005_1002;
        unsafe extern "C" {
            fn glfwInitHint(hint: std::ffi::c_int, value: std::ffi::c_int);
        }
        unsafe { glfwInitHint(GLFW_COCOA_MENUBAR, 0) };
    }
}
