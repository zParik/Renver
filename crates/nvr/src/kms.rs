//! Client side of the privileged KMS helper: starts it and asks it for frames.

use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use nvr_kms_helper::{channel, decode_frame, decode_start, recv, send, Hello, Plane};

pub struct Capture {
    socket: OwnedFd,
    child: Child,
    pub hello: Hello,
}

/// The helper `name` that sits next to this executable, else the one on
/// `PATH`.
pub fn helper_path(name: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
        .filter(|path| path.exists())
        .unwrap_or_else(|| PathBuf::from(name))
}

impl Capture {
    /// Starts the helper for `monitor`, or for the largest active output.
    pub fn start(monitor: Option<&str>) -> Result<Self, String> {
        let (socket, theirs) = channel().map_err(|e| format!("cannot create helper socket: {e}"))?;
        let path = helper_path("nvr-kms-helper");
        let mut command = Command::new(&path);
        command.args(monitor).stdin(Stdio::from(theirs)).stdout(Stdio::null());
        let mut child = command.spawn().map_err(|e| format!("cannot start {}: {e}", path.display()))?;

        let mut buf = [0u8; 1024];
        let hello = match recv(socket.as_fd(), &mut buf) {
            Ok((len, _)) if len > 0 => decode_start(&buf[..len]).map_err(|e| e.to_string()).and_then(|start| start),
            _ => Err("screen capture helper exited without a message".to_string()),
        };
        match hello {
            Ok(hello) => Ok(Self { socket, child, hello }),
            Err(e) => {
                let _ = child.wait();
                Err(e)
            }
        }
    }

    /// Fetches the planes currently shown on the output. An empty list means
    /// the output has nothing to show right now.
    pub fn frame(&mut self) -> Result<Vec<Plane>, String> {
        let mut buf = [0u8; 4096];
        send(self.socket.as_fd(), &[1], &[]).map_err(|e| format!("screen capture helper is gone: {e}"))?;
        let (len, fds) = recv(self.socket.as_fd(), &mut buf).map_err(|e| format!("screen capture helper is gone: {e}"))?;
        if len == 0 {
            return Err("screen capture helper exited".to_string());
        }
        decode_frame(&buf[..len], fds).map_err(|e| e.to_string())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // The helper exits when its socket closes. It cannot be signalled,
        // because its capability makes it a more privileged process.
        let _ = shutdown(&self.socket);
        let _ = self.child.wait();
    }
}

fn shutdown(socket: &OwnedFd) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: `socket` is an open socket owned by the caller.
    if unsafe { libc::shutdown(socket.as_raw_fd(), libc::SHUT_RDWR) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
