use std::fmt::Write;
use std::path::PathBuf;

/// NVIDIA's own description of the encoder library, version 12.1. A newer one
/// would refuse every driver that is older than it.
const ENCODER_HEADER: &str = "nvenc/nvEncodeAPI.h";

fn main() {
    // libglvnd dispatches these to whichever GPU driver is installed.
    println!("cargo:rustc-link-lib=EGL");
    println!("cargo:rustc-link-lib=OpenGL");

    println!("cargo:rerun-if-changed={ENCODER_HEADER}");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    bindgen::Builder::default()
        .header(ENCODER_HEADER)
        .allowlist_type("_?NV_ENC.*|_?NVENC.*|GUID")
        .allowlist_var("NVENC.*|NV_MAX_.*")
        .default_enum_style(bindgen::EnumVariation::Consts)
        .prepend_enum_name(false)
        .derive_default(true)
        .derive_partialeq(true)
        .no_partialeq("_?NV_ENCODE_API_FUNCTION_LIST")
        .layout_tests(false)
        .generate_comments(false)
        .generate()
        .expect("cannot generate the bindings of NVENC")
        .write_to_file(out.join("nvenc.rs"))
        .expect("cannot write the bindings of NVENC");
    let header = std::fs::read_to_string(ENCODER_HEADER).expect("cannot read the header of NVENC");
    std::fs::write(out.join("nvenc_constants.rs"), constants(&header)).expect("cannot write the constants of NVENC");
}

/// The identifiers and the versions of the structures in `header`, which
/// bindgen cannot translate.
fn constants(header: &str) -> String {
    let mut out = String::new();
    let (mut identifiers, mut versions) = (0, 0);
    for part in header.split("static const GUID ").skip(1) {
        let (name, rest) = part.split_once('=').expect("an identifier has a value");
        let value = rest.split_once(';').expect("an identifier ends").0;
        let numbers: Vec<&str> = value.split(['{', '}', ',']).map(str::trim).filter(|number| !number.is_empty()).collect();
        let [first, second, third, rest @ ..] = &numbers[..] else { panic!("{name} is no identifier") };
        assert_eq!(rest.len(), 8, "{name} has a strange length");
        writeln!(out, "pub const {}: GUID = GUID {{ Data1: {first}, Data2: {second}, Data3: {third}, Data4: [{}] }};", name.trim(), rest.join(", ")).unwrap();
        identifiers += 1;
    }
    for line in header.lines() {
        // `#define NAME_VER (NVENCAPI_STRUCT_VERSION(8) | ( 1u<<31 ))`, or
        // without the last part.
        let Some((name, value)) = line.strip_prefix("#define ").and_then(|line| line.trim().split_once(char::is_whitespace)) else { continue };
        let Some((_, value)) = value.split_once("NVENCAPI_STRUCT_VERSION(").filter(|_| name.ends_with("_VER")) else { continue };
        let (number, rest) = value.split_once(')').expect("a version ends");
        let flag = if rest.contains("1u<<31") { " | 1 << 31" } else { "" };
        writeln!(out, "pub const {name}: u32 = NVENCAPI_VERSION | {number} << 16 | 7 << 28{flag};").unwrap();
        versions += 1;
    }
    assert!(identifiers >= 20 && versions >= 20, "found only {identifiers} identifiers and {versions} versions");
    out
}
