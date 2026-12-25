//! What making small copies needs from Linux.

use std::ffi::OsStr;
use std::fs::{File, TryLockError};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use super::{half, processor_count};
use crate::config;

/// A file that takes everything and keeps nothing.
pub(super) const NOTHING: &str = "/dev/null";

/// Variables of the environment that this process set for itself alone.
static OWN_SETTINGS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Notes that this process set `variable` for itself. The programs that make
/// the copies start without it, as they did before it was set.
pub fn keep_from_tools(variable: &'static str) {
    OWN_SETTINGS.lock().unwrap().push(variable);
}

/// Takes what `keep_from_tools` was told out of the environment of `command`.
fn without_own_settings(mut command: Command) -> Command {
    for variable in OWN_SETTINGS.lock().unwrap().iter() {
        command.env_remove(variable);
    }
    command
}

/// The command that runs `ffmpeg` or `ffprobe`.
pub(super) fn tool(name: impl AsRef<OsStr>) -> Command {
    without_own_settings(Command::new(name))
}

/// Where the daemon keeps the list of waiting clips.
pub fn list_path() -> PathBuf {
    config::xdg_dir("XDG_STATE_HOME", ".local/state").join("nvr/small-copies")
}

/// Lists the efficiency cores of a processor that has two kinds of cores.
pub(super) const EFFICIENT_CORES: &str = "/sys/devices/cpu_atom/cpus";

/// Reads a list of processors as the kernel writes it, such as `0,2-3`.
pub(super) fn processors(list: &str) -> Vec<usize> {
    let range = |part: &str| {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        Some(first.parse::<usize>().ok()?..=last.parse().ok()?)
    };
    list.trim().split(',').filter_map(range).flatten().collect()
}

/// Puts a program into a group of its own that gets only the processor time
/// that every other group leaves. A nice value alone does not do that: it
/// counts only inside a group, and systemd gives the game another one.
pub(super) const IDLE_GROUP: [&str; 9] = ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--no-ask-password", "--slice=-.slice", "-p", "CPUWeight=idle"];

/// Whether this system can make such a group.
pub(super) fn idle_group() -> bool {
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(|| {
        let mut group = Command::new(IDLE_GROUP[0]);
        group.args(&IDLE_GROUP[1..]).arg("true").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        group.status().is_ok_and(|status| status.success())
    })
}

/// Reads the memory in KiB that programs can still get from `/proc/meminfo`.
pub(super) fn free_memory(text: &str) -> Option<u64> {
    text.lines().find_map(|line| line.strip_prefix("MemAvailable:"))?.split_whitespace().next()?.parse().ok()
}

pub(super) fn memory() -> Option<u64> {
    std::fs::read_to_string("/proc/meminfo").ok().and_then(|text| free_memory(&text))
}

/// `command` behind everything else that wants the processor, and during a
/// `game` also off the performance cores, if there are others. It ends with the thread that starts it, even when this process is killed.
pub(super) fn low_priority(command: &Command, game: bool) -> Command {
    let nice = if idle_group() {
        let mut group = Command::new(IDLE_GROUP[0]);
        group.args(&IDLE_GROUP[1..]).args(["-p", &format!("CPUQuota={}%", half(processor_count()) * 100), "nice"]);
        group
    } else {
        Command::new("nice")
    };
    // The environment of `command` is not taken over, so this is said again.
    let mut nice = without_own_settings(nice);
    nice.args(["-n", "19"]).arg(command.get_program()).args(command.get_args());
    if let Some(dir) = command.get_current_dir() {
        nice.current_dir(dir);
    }
    // In a process group of its own, Ctrl+C in a terminal reaches only the
    // daemon, which then ends the program itself.
    nice.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    // SAFETY: an all-zero set is an empty one, and `CPU_SET` checks its bounds.
    let cores = game.then(|| std::fs::read_to_string(EFFICIENT_CORES).ok()).flatten().map(|list| processors(&list)).filter(|cores| !cores.is_empty()).map(|cores| unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        cores.into_iter().filter(|core| *core < libc::CPU_SETSIZE as usize).for_each(|core| libc::CPU_SET(core, &mut set));
        set
    });
    // SAFETY: both calls are async-signal-safe and only read `cores`.
    unsafe {
        nice.pre_exec(move || {
            if let Some(cores) = &cores {
                // Without it the encode is only less considerate.
                libc::sched_setaffinity(0, size_of::<libc::cpu_set_t>(), cores);
            }
            match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        })
    };
    nice
}

/// Starts `command` that way. `program` is its name, for messages.
pub(super) fn start(command: &Command, program: &str, game: bool) -> Result<Child, String> {
    low_priority(command, game).spawn().map_err(|e| format!("cannot start {program}: {e}"))
}

/// A number that belongs to this file, whatever it is called.
pub(super) fn file_id(path: &Path) -> io::Result<u64> {
    Ok(std::fs::metadata(path)?.ino())
}

/// Locks a folder. `None` when another process has it.
pub(super) fn lock(path: &Path) -> io::Result<Option<File>> {
    let lock = File::open(path)?;
    match lock.try_lock() {
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(e)) => return Err(e),
        Ok(()) => {}
    }
    // The process that had the lock may have removed the folder since.
    let opened = lock.metadata()?.ino();
    Ok(std::fs::symlink_metadata(path).is_ok_and(|now| now.ino() == opened).then_some(lock))
}

/// Returns once the file is on the disk.
pub(super) fn sync(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}
