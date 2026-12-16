fn main() {
    println!("cargo:rerun-if-env-changed=DRAW_APP_SHARED_RAYLIB_DIR");
    if std::env::var_os("CARGO_FEATURE_SHARED_RAYLIB").is_some() {
        let directory = std::env::var("DRAW_APP_SHARED_RAYLIB_DIR")
            .expect("set DRAW_APP_SHARED_RAYLIB_DIR to the locked shared Raylib build directory");
        assert!(std::path::Path::new(&directory).is_absolute());
        println!("cargo:rustc-link-search=native={directory}");
        println!("cargo:rustc-link-lib=dylib=raylib");
        println!("cargo:rustc-link-lib=dylib=draw_raygui");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{directory}");
    }
    println!("cargo:rerun-if-changed=src/media/av_player.m");
    println!("cargo:rerun-if-changed=src/media/browser.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    if std::env::var_os("CARGO_FEATURE_HOT_EDITOR").is_some() {
        // Objective-C registers classes process-wide. Both generations must use
        // the same resident AVPlayer adapter, not each define their own class.
        println!("cargo:rustc-link-lib=dylib=draw_media");
        return;
    }
    cc::Build::new()
        .file("src/media/av_player.m")
        .file("src/media/browser.m")
        .flag("-fobjc-arc")
        .opt_level(2)
        .compile("draw_av_player");
    for name in [
        "AVFoundation",
        "CoreMedia",
        "CoreVideo",
        "Foundation",
        "AppKit",
        "WebKit",
    ] {
        println!("cargo:rustc-link-lib=framework={name}");
    }
}
