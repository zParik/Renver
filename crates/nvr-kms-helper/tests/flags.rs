use std::process::{Command, Output, Stdio};

fn helper(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nvr-kms-helper")).args(args).stdin(Stdio::null()).output().unwrap()
}

#[test]
fn version_and_help_are_printed() {
    let version = helper(&["--version"]);
    assert!(version.status.success());
    assert_eq!(String::from_utf8(version.stdout).unwrap(), concat!("nvr-kms-helper ", env!("CARGO_PKG_VERSION"), "\n"));
    let help = helper(&["--help"]);
    assert!(help.status.success());
    assert!(help.stdout.starts_with(b"usage: nvr-kms-helper"));
}

/// Rustyard and other checkers start a program without arguments to see what
/// it does. The helper then has to leave the graphics cards alone.
#[test]
fn started_by_hand_it_stops_and_names_dump() {
    let output = helper(&[]);
    assert!(!output.status.success());
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("only nvr can start this program") && text.contains("--dump"), "{text}");
}
