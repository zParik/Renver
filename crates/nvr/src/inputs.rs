//! Starts `nvr-input-helper` and listens to it.

use std::io::Read;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use nvr_input_helper::{GREETING, KEYS_FLAG, Message, NOT_ALLOWED, NOT_NVR, list};

use crate::kms::helper_path;
use nvr_core::inputs::State;

/// The program that reads the inputs. It is an optional part of an install.
const HELPER: &str = "nvr-input-helper";

/// True when the helper is on this machine.
pub fn installed() -> bool {
    let path = helper_path(HELPER);
    path.is_absolute() || std::env::var_os("PATH").is_some_and(|folders| std::env::split_paths(&folders).any(|folder| folder.join(&path).is_file()))
}

/// A running helper, and the thread that listens to it.
pub struct Reader {
    /// The helper exits when this closes.
    stdin: Option<ChildStdin>,
    thread: Option<JoinHandle<()>>,
    state: Arc<Mutex<State>>,
}

impl Reader {
    /// Has the helper report the inputs in `wanted`.
    pub fn start(wanted: u128) -> Result<Self, String> {
        let path = helper_path(HELPER);
        let mut child = Command::new(&path).args([KEYS_FLAG, &list(wanted)]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "nvr-input-helper is not installed".to_string(),
            _ => format!("cannot start {}: {error}", path.display()),
        })?;
        let stdin = child.stdin.take();
        let state = Arc::new(Mutex::new(State::default()));
        let thread = std::thread::spawn({
            let state = state.clone();
            move || listen(child, &state)
        });
        Ok(Self { stdin, thread: Some(thread), state })
    }
}

impl nvr_core::inputs::Reader for Reader {
    fn state(&self) -> &Mutex<State> {
        &self.state
    }
}

/// Takes the helper's messages until it exits.
fn listen(mut child: Child, state: &Mutex<State>) {
    let (mut greeting, mut message) = ([0u8; GREETING.len()], [0u8; Message::SIZE]);
    if let Some(mut out) = child.stdout.take() {
        if out.read_exact(&mut greeting).is_ok() && greeting != GREETING {
            // It would go on until its next message.
            let _ = child.kill();
            let _ = child.wait();
            *state.lock().unwrap() = State::failed("nvr-input-helper is from another version than nvr, both have to be updated".to_string());
            return;
        }
        while out.read_exact(&mut message).is_ok() {
            state.lock().unwrap().queue(Message::decode(message), Instant::now());
        }
    }
    let code = child.wait().ok().and_then(|status| status.code());
    let problem = match code {
        Some(code) if code == NOT_ALLOWED as i32 => "nvr-input-helper may not read the keyboard, the README has the command that allows it",
        Some(code) if code == NOT_NVR as i32 => "nvr-input-helper is not in the same folder as nvr",
        _ => "nvr-input-helper stopped",
    };
    *state.lock().unwrap() = State::failed(problem.to_string());
}

impl Drop for Reader {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
