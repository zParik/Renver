//! What plays on this computer, and streams that record it: the sound of one
//! program, or a microphone.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{ERROR_NOT_FOUND, HANDLE, S_OK, WAIT_FAILED};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    ActivateAudioInterfaceAsync, AudioSessionStateActive, DEVICE_STATE_ACTIVE, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0, PropVariantClear, PropVariantToStringAlloc,
};
use windows::Win32::System::Com::{BLOB, CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{Error, HRESULT, HSTRING, IUnknown, Interface, Owned, Ref, implement};

use crate::mux::AUDIO_SAMPLE_RATE;
use crate::video::Apartment;

const RATE: i64 = AUDIO_SAMPLE_RATE as i64;
pub(crate) const CHANNELS: usize = 2;

/// The counter's times are given in units of 100 ns.
const TICKS: i64 = 10_000_000;

/// A block's own time counts only this close to its delivery, in sample frames.
const PLAUSIBLE: u64 = 2 * RATE as u64;

/// How long a stream waits before it looks whether it should stop.
const WAIT: Duration = Duration::from_millis(100);

/// How long Windows may take to open the loopback of a program.
const ACTIVATION: Duration = Duration::from_secs(5);

/// `E_NOTFOUND` of `mmdeviceapi.h`: a failure (1) of the Windows API (7).
const NO_DEVICE: HRESULT = HRESULT::from_components(1, 7, ERROR_NOT_FOUND.0);

const FORMAT: WAVEFORMATEX = WAVEFORMATEX {
    // WAVE_FORMAT_IEEE_FLOAT. `mmreg.h` has it, but that is a large feature
    // for one number.
    wFormatTag: 3,
    nChannels: CHANNELS as u16,
    nSamplesPerSec: AUDIO_SAMPLE_RATE,
    nAvgBytesPerSec: AUDIO_SAMPLE_RATE * 8,
    nBlockAlign: 8,
    wBitsPerSample: 32,
    cbSize: 0,
};

/// What a stream records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A process and all it started. The creation time tells it from a later
    /// process with the same id.
    Program { pid: u32, created: u64 },
    /// The input device with this id.
    Microphone { device: String },
}

/// Turns the times of sound into positions: sample frames since the recording
/// started.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    start: Instant,
    /// The performance counter at `start`.
    zero: i64,
}

impl Clock {
    pub fn new(start: Instant) -> Self {
        Self { start, zero: counter() - (start.elapsed().as_nanos() / 100) as i64 }
    }

    pub fn now(&self) -> i64 {
        (self.start.elapsed().as_nanos() * RATE as u128 / 1_000_000_000) as i64
    }

    /// The position where a block of `frames` ends whose first sample was
    /// recorded at counter time `first`. It is `now`, the time of delivery,
    /// when that time is `wrong` or cannot be right.
    fn block_end(&self, first: u64, wrong: bool, frames: i64, now: i64) -> i64 {
        let since_start = i128::from(first) - i128::from(self.zero);
        let end = (since_start * i128::from(RATE)).div_euclid(i128::from(TICKS)) + i128::from(frames);
        if wrong || first == 0 || (end - i128::from(now)).unsigned_abs() > u128::from(PLAUSIBLE) { now } else { end as i64 }
    }
}

/// The performance counter, in units of 100 ns as WASAPI gives it.
fn counter() -> i64 {
    let (mut count, mut frequency) = (0, 0);
    // SAFETY: both write one number, and cannot fail since Windows XP.
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (i128::from(count) * i128::from(TICKS) / i128::from(frequency.max(1))) as i64
}

/// Puts what was tried before the error.
fn failed(what: &str) -> impl Fn(Error) -> String {
    move |error| format!("{what}: {error}")
}

/// The caller's thread has entered an `Apartment`.
fn devices() -> Result<IMMDeviceEnumerator, String> {
    // SAFETY: COM is initialised.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(failed("cannot list the audio devices"))
}

/// The names of the outputs and of the microphones, for a report. Needs an
/// `Apartment` on this thread.
pub fn names() -> Result<[Vec<String>; 2], String> {
    let devices = devices()?;
    let list = |flow| {
        let failed = failed("cannot list the audio devices");
        // SAFETY: the interfaces are alive.
        let found = unsafe { devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }.map_err(&failed)?;
        // SAFETY: as above.
        let count = unsafe { found.GetCount() }.map_err(&failed)?;
        // SAFETY: as above, and the index is below the count.
        let names = (0..count).map(|index| unsafe { found.Item(index) }.and_then(|device| name(&device)));
        Ok::<_, String>(names.map(|name| name.unwrap_or_else(|error| format!("unknown: {error}"))).collect())
    };
    Ok([list(eRender)?, list(eCapture)?])
}

fn name(device: &IMMDevice) -> windows::core::Result<String> {
    // SAFETY: the device is alive. The value and the text made from it are
    // freed once, after their last use.
    unsafe {
        let mut value = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?;
        let text = PropVariantToStringAlloc(&value);
        let _ = PropVariantClear(&mut value);
        let text = text?;
        let name = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0.cast()));
        Ok(name)
    }
}

/// The processes that play sound at the moment, on any output device, and why
/// some of the devices did not answer. Windows' own sounds are left out. Needs
/// an `Apartment` on this thread.
pub fn playing() -> Result<(Vec<u32>, Vec<String>), String> {
    let devices = devices()?;
    let (mut found, mut errors) = (Vec::new(), Vec::new());
    // SAFETY: COM is initialised, and every index is below the count.
    unsafe {
        let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).map_err(failed("cannot list the output devices"))?;
        for index in 0..outputs.GetCount().map_err(failed("cannot count the output devices"))? {
            // The others still play.
            match outputs.Item(index) {
                Ok(device) => {
                    if let Err(error) = add_playing(&device, &mut found) {
                        let name = id(&device).unwrap_or_else(|_| "without an id".to_string());
                        errors.push(format!("cannot see what plays on the output device {name}: {error}"));
                    }
                }
                Err(error) => errors.push(format!("cannot open an output device: {error}")),
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    Ok((found, errors))
}

/// Adds the processes that play on `device`.
fn add_playing(device: &IMMDevice, found: &mut Vec<u32>) -> windows::core::Result<()> {
    // SAFETY: COM is initialised by the caller, and every index is below the
    // count.
    unsafe {
        let sessions = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
        for index in 0..sessions.GetCount()? {
            // One that has just ended must not hide the rest.
            let Ok(session) = sessions.GetSession(index).and_then(|session| session.cast::<IAudioSessionControl2>()) else { continue };
            let active = session.GetState().is_ok_and(|state| state == AudioSessionStateActive);
            if active && session.IsSystemSoundsSession() != S_OK {
                found.extend(session.GetProcessId().ok().filter(|&pid| pid != 0));
            }
        }
    }
    Ok(())
}

/// The id of the default microphone, `None` without one. Needs an `Apartment`
/// on this thread.
pub fn microphone() -> Result<Option<String>, String> {
    let devices = devices()?;
    // SAFETY: COM is initialised.
    let device = existing(unsafe { devices.GetDefaultAudioEndpoint(eCapture, eConsole) });
    device.and_then(|device| device.as_ref().map(id).transpose()).map_err(failed("cannot look for the microphone"))
}

/// `None` when Windows says that there is no such device.
fn existing<T>(device: windows::core::Result<T>) -> windows::core::Result<Option<T>> {
    match device {
        Ok(device) => Ok(Some(device)),
        Err(error) if error.code() == NO_DEVICE => Ok(None),
        Err(error) => Err(error),
    }
}

fn id(device: &IMMDevice) -> windows::core::Result<String> {
    // SAFETY: the id is a string that is ours to free, and is not used after.
    unsafe {
        let id = device.GetId()?;
        let text = id.to_string();
        CoTaskMemFree(Some(id.0.cast()));
        Ok(text?)
    }
}

/// Records `source` until `stop` is set, and gives `sound` each block of
/// interleaved stereo with the position where it ends. Returns early only with
/// the reason why it cannot go on.
pub fn record(source: &Source, clock: Clock, stop: &AtomicBool, sound: &mut dyn FnMut(i64, Vec<f32>)) -> Result<(), String> {
    // First, so that it is dropped last.
    let _apartment = Apartment::enter()?;
    // SAFETY: the event has no name and is closed when dropped, which is after
    // the client that signals it.
    let event: Owned<HANDLE> = unsafe { CreateEventW(None, false, false, None).map(|event| Owned::new(event)) }.map_err(failed("cannot create an event"))?;
    let (client, flags) = match source {
        Source::Program { pid, .. } => match open_program(*pid, stop)? {
            Some(client) => (client, AUDCLNT_STREAMFLAGS_LOOPBACK),
            None => return Ok(()),
        },
        Source::Microphone { device } => {
            (open_microphone(device)?, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY)
        }
    };
    // SAFETY: the format lives through the call, and the event until after the
    // client.
    let blocks: IAudioCaptureClient = unsafe {
        // A buffer of 200 ms, for a thread that gets no processor for a while.
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK, TICKS / 5, 0, &FORMAT, None)
            .map_err(failed("cannot set up the stream"))?;
        client.SetEventHandle(*event).map_err(failed("cannot set the stream's event"))?;
        let blocks = client.GetService().map_err(failed("cannot read the stream"))?;
        client.Start().map_err(failed("cannot start the stream"))?;
        blocks
    };
    while !stop.load(Ordering::Relaxed) {
        // Looks for sound also after a wait in vain: a device that is gone
        // signals nothing, but then the next call says so.
        // SAFETY: the event is open.
        if unsafe { WaitForSingleObject(*event, WAIT.as_millis() as u32) } == WAIT_FAILED {
            return Err(failed("cannot wait for sound")(Error::from_thread()));
        }
        read(&blocks, clock, sound).map_err(failed("the stream broke off"))?;
    }
    // SAFETY: the stream runs.
    let _ = unsafe { client.Stop() };
    Ok(())
}

/// Hands on all blocks that are ready.
fn read(blocks: &IAudioCaptureClient, clock: Clock, sound: &mut dyn FnMut(i64, Vec<f32>)) -> windows::core::Result<()> {
    // SAFETY: a buffer holds the frames it is said to, of the format that was
    // asked for, until it is released.
    unsafe {
        while blocks.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags, mut first) = (std::ptr::null_mut(), 0, 0, 0);
            blocks.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut first))?;
            if frames == 0 {
                break;
            }
            let len = frames as usize * CHANNELS;
            let flagged = |flag: i32| flags & flag as u32 != 0;
            // What is in a silent buffer is not defined.
            let samples = if data.is_null() || flagged(AUDCLNT_BUFFERFLAGS_SILENT.0) {
                vec![0.0; len]
            } else {
                std::slice::from_raw_parts(data.cast::<f32>(), len).to_vec()
            };
            blocks.ReleaseBuffer(frames)?;
            sound(clock.block_end(first, flagged(AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0), i64::from(frames), clock.now()), samples);
        }
    }
    Ok(())
}

fn open_microphone(device: &str) -> Result<IAudioClient, String> {
    let devices = devices()?;
    // SAFETY: COM is initialised by the caller.
    unsafe { devices.GetDevice(&HSTRING::from(device)).and_then(|device| device.Activate(CLSCTX_ALL, None)) }.map_err(failed("cannot open the microphone"))
}

/// Signals that an activation has completed. `implement` makes it agile, which
/// the activation insists on.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        // Nobody waits any more after a timeout.
        let _ = self.0.send(());
        Ok(())
    }
}

/// Opens the sound of a process and all it started. `None` when `stop` was set
/// before Windows had answered.
fn open_program(pid: u32, stop: &AtomicBool) -> Result<Option<IAudioClient>, String> {
    // An activation that is given up is still pending and may read both of
    // these later, so they are freed only once it has completed.
    let params = Box::into_raw(Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    }));
    // ManuallyDrop, because dropping a PROPVARIANT frees its blob with
    // CoTaskMemFree, and this blob is not from that allocator.
    let property = Box::into_raw(Box::new(ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB { cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, pBlobData: params.cast() },
                },
                ..Default::default()
            }),
        },
    })));
    let (sender, done) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(sender).into();
    // SAFETY: `property` and the parameters it points at stay until the
    // activation has completed.
    let operation = unsafe { ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&**property), &handler) }
        .map_err(failed("cannot ask for the program's sound"))?;
    let asked = Instant::now();
    loop {
        match done.recv_timeout(WAIT) {
            Ok(()) => break,
            Err(RecvTimeoutError::Disconnected) => return Err("Windows gave no answer about the program's sound".to_string()),
            Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Relaxed) => return Ok(None),
            Err(RecvTimeoutError::Timeout) if asked.elapsed() >= ACTIVATION => {
                return Err(format!("Windows did not open the program's sound within {} s", ACTIVATION.as_secs()));
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    // SAFETY: both came from a box, and the activation has completed.
    unsafe {
        drop(Box::from_raw(property));
        drop(Box::from_raw(params));
    }
    let mut result = Default::default();
    let mut interface: Option<IUnknown> = None;
    // SAFETY: both pointers are valid, and the operation has completed.
    unsafe { operation.GetActivateResult(&mut result, &mut interface) }.map_err(failed("cannot open the program's sound"))?;
    result.ok().map_err(failed("cannot open the program's sound"))?;
    let client = interface.ok_or("Windows opened the program's sound without a stream")?;
    client.cast().map(Some).map_err(failed("cannot use the program's sound"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = RATE;

    /// A clock whose recording started when the counter was at 500 s.
    fn clock() -> Clock {
        Clock { start: Instant::now(), zero: 5_000_000_000 }
    }

    #[test]
    fn a_block_ends_its_length_after_the_time_of_its_first_sample() {
        // 3 s after the start of the recording.
        assert_eq!(clock().block_end(5_030_000_000, false, 480, 3 * SECOND + 700), 3 * SECOND + 480);
        // A computer that has run for a year.
        let clock = Clock { start: Instant::now(), zero: 365 * 86_400 * 10_000_000 };
        assert_eq!(clock.block_end(365 * 86_400 * 10_000_000 + 10_000_000, false, 480, SECOND), SECOND + 480);
    }

    #[test]
    fn a_block_without_a_usable_time_ends_when_it_is_delivered() {
        let now = 3 * SECOND;
        assert_eq!(clock().block_end(5_030_000_000 - 1_000_000, true, 480, now), now, "flagged");
        assert_eq!(clock().block_end(0, false, 480, now), now, "zero");
        assert_eq!(clock().block_end(5_000_000_000, false, 480, now), now, "3 s ago");
        assert_eq!(clock().block_end(5_060_000_000, false, 480, now), now, "3 s ahead");
        assert_eq!(clock().block_end(u64::MAX, false, 480, now), now, "nonsense");
        assert_eq!(clock().block_end(5_015_000_000, false, 480, now), now - 3 * SECOND / 2 + 480, "1.5 s ago");
    }

    #[test]
    fn only_not_found_means_that_there_is_no_device() {
        let failed = |code: u32| existing::<()>(Err(HRESULT(code as i32).into()));
        assert_eq!(existing(Ok(7)).unwrap(), Some(7));
        assert_eq!(failed(0x8007_0490).unwrap(), None, "E_NOTFOUND");
        assert!(failed(0x8007_0005).is_err(), "access denied");
        assert!(failed(0x8889_0010).is_err(), "the audio service does not run");
    }

    #[test]
    fn the_counter_and_the_clock_of_the_recording_agree() {
        let clock = Clock::new(Instant::now() - Duration::from_secs(10));
        let first = counter() as u64;
        let now = clock.now();
        assert!((10 * SECOND..11 * SECOND).contains(&now), "{now}");
        let end = clock.block_end(first, false, 0, now);
        assert!((now - end).abs() < SECOND / 10, "{end}, not {now}");
    }
}
