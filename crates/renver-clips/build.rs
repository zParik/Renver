use std::path::PathBuf;

fn main() {
    slint_build::compile("ui/app.slint").expect("the window compiles");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        resources();
    }
}

/// Puts the icon and the version into the program for Windows.
fn resources() {
    println!("cargo:rerun-if-changed=../nvr-windows/assets/renver.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        println!("cargo:warning=built without icon and version: this needs MinGW");
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.split('-').next().unwrap_or_default().replace('.', ",");
    // 0x40004 is a program for Windows, 0x409 English and 1200 Unicode.
    let script = format!(
        r#"1 ICON "../nvr-windows/assets/renver.ico"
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
            VALUE "FileDescription", "Renver Clips"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "renver-clips"
            VALUE "LegalCopyright", "GPL-3.0-or-later"
            VALUE "OriginalFilename", "renver-clips.exe"
            VALUE "ProductName", "Renver Clips"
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
    let (source, object) = (out.join("clips.rc"), out.join("clips.res.o"));
    std::fs::write(&source, script).expect("cannot write the resources");
    let done = std::process::Command::new("x86_64-w64-mingw32-windres").arg(&source).arg(&object).status();
    assert!(done.expect("cannot start x86_64-w64-mingw32-windres").success(), "windres failed");
    println!("cargo:rustc-link-arg-bins={}", object.display());
}
