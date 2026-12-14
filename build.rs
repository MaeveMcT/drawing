fn main() {
    println!("cargo:rerun-if-changed=src/media/av_player.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    cc::Build::new()
        .file("src/media/av_player.m")
        .flag("-fobjc-arc")
        .opt_level(2)
        .compile("draw_av_player");
    for name in ["AVFoundation", "CoreMedia", "CoreVideo", "Foundation"] {
        println!("cargo:rustc-link-lib=framework={name}");
    }
}
