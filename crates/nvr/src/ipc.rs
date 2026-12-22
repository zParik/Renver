//! The socket the daemon listens on, and the client side of it. A client
//! sends one command line and reads the reply until the daemon closes the
//! connection.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

/// The user's runtime folder, where sockets live.
pub fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

pub fn socket_path() -> PathBuf {
    runtime_dir().join("nvr.sock")
}

/// Sends `request` to the Unix socket at `path` and returns everything it
/// answers.
pub fn exchange(path: &std::path::Path, request: &str) -> std::io::Result<String> {
    let mut stream = UnixStream::connect(path)?;
    stream.write_all(request.as_bytes())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    Ok(reply)
}

/// What `request` fails with when no daemon listens.
pub const NOT_RUNNING: &str = "the daemon is not running. Start it with: nvr daemon";

/// Sends one command to the daemon and returns its reply.
pub fn request(command: &str) -> Result<String, String> {
    let reply = exchange(&socket_path(), &format!("{command}\n")).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => NOT_RUNNING.to_string(),
        _ => e.to_string(),
    })?;
    let reply = reply.trim();
    match reply.strip_prefix("error: ") {
        Some(error) => Err(error.to_string()),
        None => Ok(reply.to_string()),
    }
}
