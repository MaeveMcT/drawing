//! Owns the native window and graphics context independently of the editor runtime.
use raylib::prelude::{RaylibHandle, RaylibThread, TraceLogLevel};

pub(crate) struct DesktopWindow {
    handle: RaylibHandle,
    thread: RaylibThread,
}

impl DesktopWindow {
    pub(crate) fn open(background: bool) -> Self {
        #[cfg(target_os = "macos")]
        if background {
            disable_cocoa_menu_bar();
        }
        let log_level = if log::log_enabled!(log::Level::Debug) {
            TraceLogLevel::LOG_DEBUG
        } else {
            TraceLogLevel::LOG_WARNING
        };
        let mut builder = raylib::init();
        builder
            .log_level(log_level)
            .size(1280, 720)
            .resizable()
            .msaa_4x()
            .title("Draw app");
        // Cocoa otherwise stretches a 1× framebuffer on Retina displays.
        #[cfg(target_os = "macos")]
        builder.highdpi();
        if background {
            builder.hidden().unfocused();
        }
        let (mut handle, thread) = builder.build();
        handle.set_window_min_size(480, 360);
        handle.set_exit_key(None);
        Self { handle, thread }
    }

    pub(crate) fn context(&mut self) -> (&mut RaylibHandle, &RaylibThread) {
        (&mut self.handle, &self.thread)
    }
}

/// Raster scale for drawing to the window, not for input or layout.
pub(crate) fn framebuffer_scale(rl: &RaylibHandle) -> f32 {
    rl.get_render_width() as f32 / rl.get_screen_width().max(1) as f32
}

#[cfg(target_os = "macos")]
fn disable_cocoa_menu_bar() {
    // GLFW otherwise registers a regular Cocoa app even for an invisible
    // window. Init hints must precede Raylib's glfwInit.
    const GLFW_COCOA_MENUBAR: std::ffi::c_int = 0x0005_1002;
    unsafe extern "C" {
        fn glfwInitHint(hint: std::ffi::c_int, value: std::ffi::c_int);
    }
    unsafe { glfwInitHint(GLFW_COCOA_MENUBAR, 0) };
}
