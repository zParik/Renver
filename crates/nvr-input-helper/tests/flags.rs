use std::process::{Command, Output, Stdio};

fn helper(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nvr-input-helper")).args(args).stdin(Stdio::null()).output().unwrap()
}

#[test]
fn version_and_help_are_printed() {
    let version = helper(&["--version"]);
    assert!(version.status.success());
    assert_eq!(String::from_utf8(version.stdout).unwrap(), concat!("nvr-input-helper ", env!("CARGO_PKG_VERSION"), "\n"));
    let help = helper(&["--help"]);
    assert!(help.status.success());
    assert!(help.stdout.starts_with(b"usage: nvr-input-helper"));
}
