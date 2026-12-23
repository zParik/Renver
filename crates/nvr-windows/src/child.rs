//! What making small copies needs from Windows: the programs that encode them,
//! behind everything else that runs, and never longer than Renver itself.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

use windows::Wdk::System::Threading::{PROCESSINFOCLASS, ProcessIoPriority};
use windows::Win32::Foundation::{ERROR_SHARING_VIOLATION, HANDLE, NTSTATUS};
use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_HIDDEN, GetFileInformationByHandle, SetFileAttributesW};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE, JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
    JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectCpuRateControlInformation, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, IDLE_PRIORITY_CLASS, SetPriorityClass};
use windows::core::PCWSTR;

use crate::config::Encoder;
use crate::log;

/// A file that takes everything and keeps nothing.
pub const NOTHING: &str = "NUL";
/// `IoPriorityVeryLow`, which the disk serves after everything else.
static IO_PRIORITY_VERY_LOW: u32 = 0;

windows_core::link!("ntdll.dll" "system" fn NtSetInformationProcess(process: HANDLE, class: PROCESSINFOCLASS, information: *const c_void, length: u32) -> NTSTATUS);

/// The folder of `renver.exe`, where the programs are. Never `PATH`: another
/// `ffmpeg` may lack what the copies need.
#[cfg(not(test))]
fn folder() -> PathBuf {
    std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)).unwrap_or_default()
}

/// Tests run from the build folder, which has none.
#[cfg(test)]
fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("FFMPEG_DIR").unwrap_or_default()).join("bin")
}

fn program(name: &str) -> PathBuf {
    folder().join(name).with_extension("exe")
}

/// The command that runs `ffmpeg` or `ffprobe`.
pub fn tool(name: &str) -> Command {
    Command::new(program(name))
}

/// Whether both programs are there.
pub fn installed() -> bool {
    ["ffmpeg", "ffprobe"].into_iter().all(|name| program(name).is_file())
}

/// A job whose programs Windows ends when the last handle to it is closed.
/// Only Renver has one and keeps it, so that is when Renver ends, however it
/// does.
fn job() -> HANDLE {
    static JOB: OnceLock<isize> = OnceLock::new();
    let job = JOB.get_or_init(|| match create_job() {
        Ok(job) => job.0 as isize,
        Err(error) => {
            log!("no job for small copies: {error}");
            0
        }
    });
    HANDLE(*job as *mut c_void)
}

fn create_job() -> windows::core::Result<HANDLE> {
    // SAFETY: each struct is the one that its class asks for, with its size.
    // The handle stays open on purpose.
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null())?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32)?;
        // Half of the processors, so that the computer stays quick however
        // many clips wait. In hundredths of a percent of all of them.
        let processors = std::thread::available_parallelism().map_or(1, |count| count.get());
        let rate = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
            ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 { CpuRate: ((processors / 2).max(1) * 10_000 / processors) as u32 },
        };
        // Without it the encode is only less considerate.
        if let Err(error) = SetInformationJobObject(job, JobObjectCpuRateControlInformation, (&raw const rate).cast(), size_of_val(&rate) as u32) {
            log!("small copies may use every processor: {error}");
        }
        Ok(job)
    }
}

/// Starts `command` without a window, behind everything else that wants the
/// processor or the disk, and in the job. `program` is its name, for messages.
/// Windows has no cores to keep free for a game, so `_game` changes nothing.
pub fn start(command: &Command, program: &str, _game: bool) -> Result<Child, String> {
    let mut quiet = Command::new(command.get_program());
    quiet.args(command.get_args()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = command.get_current_dir() {
        quiet.current_dir(dir);
    }
    quiet.creation_flags(CREATE_NO_WINDOW.0 | IDLE_PRIORITY_CLASS.0);
    let mut child = quiet.spawn().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => format!("{program} is not installed"),
        _ => format!("cannot start {program}: {error}"),
    })?;
    let process = HANDLE(child.as_raw_handle());
    // SAFETY: `child` keeps its process open, and the job is never closed.
    if let Err(error) = unsafe { AssignProcessToJobObject(job(), process) } {
        // One that is so quick needs no job.
        if !matches!(child.try_wait(), Ok(Some(_))) {
            // It could outlive Renver, so rather no copy.
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("cannot keep hold of {program}: {error}"));
        }
    }
    // Again, because Wine leaves the flag of the start out.
    // SAFETY: `child` keeps its process open.
    if let Err(error) = unsafe { SetPriorityClass(process, IDLE_PRIORITY_CLASS) } {
        log!("{program} runs at the usual priority: {error}");
    }
    // SAFETY: the class takes a `u32`, which outlives the call.
    let status = unsafe { NtSetInformationProcess(process, ProcessIoPriority, (&raw const IO_PRIORITY_VERY_LOW).cast(), size_of::<u32>() as u32) };
    if status.is_err() {
        log!("{program} runs at the usual priority for the disk: {status:?}");
    }
    Ok(child)
}

/// The memory in KiB that programs can still get.
pub fn memory() -> Option<u64> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the struct says how large it is.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.ullAvailPhys / 1024)
}

/// Whether a game may run, for copies that nobody has wait. Finding out takes
/// a look at every store, so these always leave most of the processor alone.
pub fn game_runs() -> bool {
    true
}

/// A number that belongs to this file, whatever it is called.
pub fn file_id(path: &Path) -> io::Result<u64> {
    let file = File::open(path)?;
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` is open, and the struct outlives the call.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut information) }?;
    Ok(u64::from(information.nFileIndexHigh) << 32 | u64::from(information.nFileIndexLow))
}

/// Locks a folder through a file in it that nobody else can open meanwhile,
/// because Windows has no locks on folders. `None` when another process has
/// it. An open file also keeps the folder from being removed.
pub fn lock(path: &Path) -> io::Result<Option<File>> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // A dot does not hide a folder here. One that shows does no harm.
    // SAFETY: the path ends with a zero and outlives the call.
    let _ = unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_ATTRIBUTE_HIDDEN) };
    match File::options().write(true).create(true).truncate(false).share_mode(0).open(path.join("lock")) {
        Ok(lock) => Ok(Some(lock)),
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Returns once the file is on the disk. Windows asks for the right to write.
pub fn sync(path: &Path) -> io::Result<()> {
    File::options().write(true).open(path)?.sync_all()
}

/// What really encodes. Tests on computers without a graphics card ask for
/// the processor.
pub fn encoder(chosen: Encoder) -> Encoder {
    if std::env::var("NVR_TEST_ENCODER").is_ok_and(|value| value == "software") { Encoder::Cpu } else { chosen }
}

#[cfg(test)]
mod tests {
    use windows::Wdk::System::Threading::NtQueryInformationProcess;
    use windows::Win32::System::JobObjects::IsProcessInJob;
    use windows::Win32::System::Threading::GetPriorityClass;

    use super::*;

    #[test]
    fn an_encode_is_in_the_job_and_behind_everything_else() {
        let mut command = tool("ffmpeg");
        command.args(["-v", "error", "-nostdin", "-re", "-f", "lavfi", "-i", "color=s=16x16:r=1", "-f", "null", NOTHING]);
        let mut child = start(&command, "ffmpeg.exe", false).unwrap();
        let process = HANDLE(child.as_raw_handle());
        let (mut inside, mut disk) = (false.into(), u32::MAX);
        // SAFETY: `child` keeps its process open, and each value has the size
        // that is passed.
        let class = unsafe {
            IsProcessInJob(process, Some(job()), &mut inside).unwrap();
            let _ = NtQueryInformationProcess(process, ProcessIoPriority, (&raw mut disk).cast(), 4, std::ptr::null_mut());
            GetPriorityClass(process)
        };
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(inside.as_bool());
        assert_eq!(class, IDLE_PRIORITY_CLASS.0);
        // Wine does not know it; `tests/copies.rs` checks it on Windows.
        assert!(disk == IO_PRIORITY_VERY_LOW || disk == u32::MAX, "{disk}");
    }

    #[test]
    fn a_locked_folder_is_free_again_once_it_is_let_go() {
        let dir = std::env::temp_dir().join(format!("renver-lock-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let held = lock(&dir).unwrap();
        assert!(held.is_some() && lock(&dir).unwrap().is_none());
        drop(held);
        assert!(lock(&dir).unwrap().is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
