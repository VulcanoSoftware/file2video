//! Puts FFmpeg in the program when `FILE2VIDEO_FFMPEG` names the file that
//! `scripts/pack_ffmpeg.py` made, as CI does. Without it the program looks for
//! FFmpeg on the computer; see `src/bundle.rs`.

use std::path::Path;

const NAME: &str = "FILE2VIDEO_FFMPEG";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed={NAME}");
    println!("cargo:rustc-check-cfg=cfg(bundled)");
    let Some(path) = std::env::var_os(NAME).filter(|path| !path.is_empty()) else {
        return;
    };
    let path = Path::new(&path)
        .canonicalize()
        .unwrap_or_else(|error| panic!("{NAME} names a file that cannot be read: {error}"));
    println!("cargo:rerun-if-changed={}", path.display());
    println!("cargo:rustc-env=FILE2VIDEO_BUNDLE={}", path.display());
    println!("cargo:rustc-cfg=bundled");
}
