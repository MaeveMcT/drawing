//! Silent decode/seek smoke test with the real hidden Raylib event loop (macOS).
#[cfg(target_os = "macos")]
#[path = "../src/media/native.rs"]
mod native;

#[cfg(target_os = "macos")]
fn main() {
    use raylib::{ffi, prelude::*};
    use std::{
        path::Path,
        time::{Duration, Instant},
    };

    unsafe extern "C" {
        fn glfwInitHint(hint: i32, value: i32);
    }
    unsafe {
        glfwInitHint(0x0005_1002, 0); // GLFW_COCOA_MENUBAR
        ffi::SetConfigFlags(
            ffi::ConfigFlags::FLAG_WINDOW_HIDDEN as u32
                | ffi::ConfigFlags::FLAG_WINDOW_UNFOCUSED as u32,
        );
    }
    let (mut rl, thread) = raylib::init()
        .size(128, 128)
        .title("Silent media smoke test")
        .build();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media/colors.mp4");
    const { assert!(native::AVAILABLE) };
    let player = native::Player::open(&path, true).unwrap();
    let mut pixels = vec![0; 1280 * 720 * 4];
    let mut wait_for_color = |channel: usize| {
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            if let Some(size) = player.copy_frame(&mut pixels) {
                assert_eq!(size, (32, 24));
                if pixels[channel] > 200 && pixels[2 - channel] < 55 {
                    return;
                }
            }
            rl.begin_drawing(&thread).clear_background(Color::BLACK);
            std::thread::sleep(Duration::from_millis(10));
        }
        let clock = player.clock();
        panic!(
            "missing channel {channel}: {:?} at {}/{}s",
            clock.status, clock.position, clock.duration
        );
    };
    player.play(true);
    wait_for_color(0);
    player.play(false);
    assert!((player.clock().duration - 2.).abs() < 0.1);
    player.seek(1.5);
    wait_for_color(2);
    assert!((player.clock().position - 1.5).abs() < 0.1);
    println!("Decoded red; paused and sought to blue at 1.5s");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("Inline media smoke test is macOS-only");
}
