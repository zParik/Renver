//! Generates FFmpeg bindings from the headers of the build in `FFMPEG_DIR`,
//! so they always match the DLLs the program is shipped with.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=../nvr/wrapper.h");
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    let ffmpeg = PathBuf::from(std::env::var_os("FFMPEG_DIR").expect("set FFMPEG_DIR to a shared FFmpeg build"));
    let mut builder = bindgen::Builder::default()
        .header("../nvr/wrapper.h")
        .allowlist_function("av.*")
        .allowlist_type("AV.*")
        .allowlist_var("AV.*")
        .prepend_enum_name(false)
        .layout_tests(false)
        .generate_comments(false)
        .clang_arg(format!("-I{}", ffmpeg.join("include").display()));
    // Cross-compiling with MinGW: clang has to be told where the Windows headers are.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        builder = builder.clang_arg("--target=x86_64-w64-mingw32").clang_arg("--sysroot=/usr/x86_64-w64-mingw32");
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("ffmpeg.rs");
    builder
        .generate()
        .expect("cannot generate FFmpeg bindings")
        .write_to_file(out)
        .expect("cannot write FFmpeg bindings");

    println!("cargo:rustc-link-search=native={}", ffmpeg.join("lib").display());
    for name in ["avcodec", "avformat", "avutil"] {
        println!("cargo:rustc-link-lib={name}");
    }
}
