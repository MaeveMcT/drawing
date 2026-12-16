//! Stand-in for a reloadable editor generation. Never creates or owns the window.
use raylib::ffi;

#[unsafe(no_mangle)]
pub extern "C" fn draw_probe_version() -> u32 {
    if option_env!("DRAW_APP_PROBE_GENERATION") == Some("incompatible") {
        2
    } else {
        1
    }
}

/// Draw into the target selected by the host on its window thread.
#[unsafe(no_mangle)]
pub extern "C" fn draw_probe_frame() -> *mut std::ffi::c_void {
    let color = if option_env!("DRAW_APP_PROBE_GENERATION") == Some("second") {
        raylib::color::Color::BLUE
    } else {
        raylib::color::Color::RED
    };
    // The host has initialized Raylib and selected a render target on this thread.
    unsafe {
        ffi::ClearBackground(color.into());
        ffi::GetWindowHandle()
    }
}
