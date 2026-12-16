use super::Source;
use crate::card::CardTarget;
use raylib::prelude::*;
use std::ffi::{c_char, c_void, CString};
use std::ptr;
use url::Url;

unsafe extern "C" {
    fn draw_browser_create(address: *const c_char, read_root: *const c_char) -> *mut c_void;
    fn draw_browser_position(
        handle: *mut c_void,
        parent: *mut c_void,
        visible: bool,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        zoom: f32,
        board_click: bool,
        fit_script: *const c_char,
        fullscreen: bool,
    );
    fn draw_browser_take_escape(handle: *mut c_void) -> bool;
    fn draw_browser_reload(handle: *mut c_void);
    fn draw_browser_destroy(handle: *mut c_void);
}

pub(super) struct Browser(*mut c_void);

impl Browser {
    pub fn open(source: Source<'_>, _rl: &mut RaylibHandle) -> Result<Self, &'static str> {
        let (url, root) = match source {
            Source::Web(address) => (CardTarget::web_url(address).ok_or("Invalid link")?, None),
            Source::Html(path) => (
                Url::from_file_path(path).map_err(|_| "Invalid HTML path")?,
                Some(
                    Url::from_directory_path(path.parent().ok_or("Invalid HTML path")?)
                        .map_err(|_| "Invalid HTML folder")?,
                ),
            ),
        };
        let url = CString::new(url.as_str()).map_err(|_| "Invalid page URL")?;
        let root = root
            .map(|url| CString::new(url.as_str()))
            .transpose()
            .map_err(|_| "Invalid HTML folder")?;
        let handle = unsafe {
            draw_browser_create(
                url.as_ptr(),
                root.as_ref().map_or(ptr::null(), |root| root.as_ptr()),
            )
        };
        if handle.is_null() {
            return Err("Cannot display this page");
        }
        Ok(Self(handle))
    }

    pub fn reload(&mut self) -> Result<(), &'static str> {
        unsafe { draw_browser_reload(self.0) }
        Ok(())
    }

    pub fn take_escape(&mut self) -> bool {
        unsafe { draw_browser_take_escape(self.0) }
    }

    pub fn position(
        &mut self,
        rl: &mut RaylibHandle,
        frame: Option<Rectangle>,
        zoom: f32,
        fit: bool,
        fullscreen: bool,
    ) -> bool {
        const FIT: &str = concat!(include_str!("fit.js"), "\0");
        let rect = frame.unwrap_or_default();
        unsafe {
            draw_browser_position(
                self.0,
                rl.get_window_handle(),
                frame.is_some(),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                zoom,
                rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_LEFT),
                if fit {
                    FIT.as_ptr().cast()
                } else {
                    ptr::null()
                },
                fullscreen,
            );
        }
        true
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        unsafe { draw_browser_destroy(self.0) }
    }
}
