//! Generates FFmpeg bindings from the headers of the FFmpeg that the program
//! is linked to: the installed one on Linux, the build in `FFMPEG_DIR` for
//! Windows.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=wrapper.h");
    let mut builder = bindgen::Builder::default()
        .header("wrapper.h")
        .allowlist_function("av.*")
        .allowlist_type("AV.*")
        .allowlist_var("AV.*")
        .prepend_enum_name(false)
        .layout_tests(false)
        .generate_comments(false);
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    for argument in if windows { from_folder() } else { installed() } {
        builder = builder.clang_arg(argument);
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("ffmpeg.rs");
    builder
        .generate()
        .expect("cannot generate FFmpeg bindings")
        .write_to_file(out)
        .expect("cannot write FFmpeg bindings");
}

/// Links the installed FFmpeg. Returns what clang needs to find its headers.
fn installed() -> Vec<String> {
    let mut arguments = Vec::new();
    for name in ["libavcodec", "libavformat", "libavutil"] {
        let library = pkg_config::probe_library(name).expect("FFmpeg development files are required");
        arguments.extend(library.include_paths.iter().map(|path| format!("-I{}", path.display())));
    }
    arguments
}

/// Links the FFmpeg in `FFMPEG_DIR`, whose DLLs the program is shipped with.
/// Returns what clang needs to find its headers.
fn from_folder() -> Vec<String> {
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    let ffmpeg = PathBuf::from(std::env::var_os("FFMPEG_DIR").expect("set FFMPEG_DIR to a shared FFmpeg build"));
    println!("cargo:rustc-link-search=native={}", ffmpeg.join("lib").display());
    for name in ["avcodec", "avformat", "avutil"] {
        println!("cargo:rustc-link-lib={name}");
    }
    let mut arguments = vec![format!("-I{}", ffmpeg.join("include").display())];
    // Cross-compiling with MinGW: clang has to be told where the Windows headers are.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        arguments.extend(["--target=x86_64-w64-mingw32", "--sysroot=/usr/x86_64-w64-mingw32"].map(String::from));
    }
    arguments
}
