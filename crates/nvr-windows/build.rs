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
    resources();
}

/// Puts the icon, the version and the manifest into the program.
fn resources() {
    println!("cargo:rerun-if-changed=assets/renver.ico");
    println!("cargo:rerun-if-changed=assets/renver.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        println!("cargo:warning=built without icon and version: this needs MinGW");
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.split('-').next().unwrap_or_default().replace('.', ",");
    // Windows looks for these numbers: icon 1, manifest 1 of type 24 and version
    // 1. 0x40004 is a program for Windows, 0x409 English and 1200 Unicode.
    let script = format!(
        r#"1 ICON "assets/renver.ico"
1 24 "assets/renver.manifest"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "Renver"
            VALUE "FileDescription", "Renver"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "renver"
            VALUE "LegalCopyright", "GPL-3.0-or-later"
            VALUE "OriginalFilename", "renver.exe"
            VALUE "ProductName", "Renver"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let (source, object) = (out.join("renver.rc"), out.join("renver.res.o"));
    std::fs::write(&source, script).expect("cannot write the resources");
    let done = std::process::Command::new("x86_64-w64-mingw32-windres").arg(&source).arg(&object).status();
    assert!(done.expect("cannot start x86_64-w64-mingw32-windres").success(), "windres failed");
    println!("cargo:rustc-link-arg-bins={}", object.display());
}
