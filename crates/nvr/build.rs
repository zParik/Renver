//! Generates FFmpeg bindings from the system headers, so they always match the
//! installed FFmpeg version.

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
    for name in ["libavcodec", "libavformat", "libavutil"] {
        let library = pkg_config::probe_library(name).expect("FFmpeg development files are required");
        for path in library.include_paths {
            builder = builder.clang_arg(format!("-I{}", path.display()));
        }
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("ffmpeg.rs");
    builder
        .generate()
        .expect("cannot generate FFmpeg bindings")
        .write_to_file(out)
        .expect("cannot write FFmpeg bindings");

    // libglvnd dispatches these to whichever GPU driver is installed.
    println!("cargo:rustc-link-lib=EGL");
    println!("cargo:rustc-link-lib=OpenGL");
}
