//! Smoke test: replace rendering code without replacing Raylib's native window or GL context.
#[path = "../../src/desktop.rs"]
mod desktop;

use std::{ffi::c_void, path::Path};

use libloading::Library;
use raylib::prelude::*;

type Frame = extern "C" fn() -> *mut c_void;

struct Editor {
    frame: Frame,
    _library: Library,
}

impl Editor {
    fn open(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        // Only load locally built, trusted probe libraries. The checked version
        // documents the symbol types, and the handle outlives all calls.
        unsafe {
            let library = Library::new(path)?;
            let version = library.get::<extern "C" fn() -> u32>(b"draw_probe_version\0")?;
            if version() != 1 {
                return Err("incompatible probe ABI".into());
            }
            let frame = *library.get::<Frame>(b"draw_probe_frame\0")?;
            Ok(Self {
                frame,
                _library: library,
            })
        }
    }
}

fn assert_frame(
    editor: &Editor,
    rl: &mut RaylibHandle,
    thread: &RaylibThread,
    target: &mut RenderTexture2D,
    native_window: *mut c_void,
    expected: Color,
) {
    {
        let mut frame = rl.begin_drawing(thread);
        let _target = frame.begin_texture_mode(thread, target);
        assert_eq!((editor.frame)(), native_window);
    }
    let image = target.texture().load_image().expect("read host texture");
    assert_eq!(image.get_color(0, 0), expected);
    assert_eq!(unsafe { raylib::ffi::GetWindowHandle() }, native_window);
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [first, rejected, second] = args.as_slice() else {
        panic!("expected paths to first, incompatible, and second generations");
    };
    let mut window = desktop::DesktopWindow::open(true);
    let (rl, thread) = window.context();
    let native_window = unsafe { raylib::ffi::GetWindowHandle() };
    assert!(!native_window.is_null());
    let mut target = rl.load_render_texture(thread, 16, 16).unwrap();
    let mut editor = Editor::open(Path::new(first)).unwrap();
    assert_frame(&editor, rl, thread, &mut target, native_window, Color::RED);

    let result = Editor::open(Path::new(rejected));
    assert!(matches!(result, Err(error) if error.to_string() == "incompatible probe ABI"));
    assert_frame(&editor, rl, thread, &mut target, native_window, Color::RED);

    editor = Editor::open(Path::new(second)).unwrap();
    assert_frame(&editor, rl, thread, &mut target, native_window, Color::BLUE);
    println!(
        "Two editor generations drew into the same host window and GPU target; incompatible generation rejected."
    );
}
