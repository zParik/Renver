//! The graphics card a recording runs on, and the Direct3D 11 device that the
//! capture, the scaler and the video encoder share.

use std::marker::PhantomData;

use windows::Wdk::Graphics::Direct3D::{D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH, D3DKMTSetProcessSchedulingPriorityClass};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
    D3D11_FEATURE_D3D11_OPTIONS2, D3D11_FEATURE_DATA_D3D11_OPTIONS2, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIAdapter, IDXGIDevice, IDXGIFactory1,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::Interface;

const NVIDIA: u32 = 0x10de;
const AMD: u32 = 0x1002;
const INTEL: u32 = 0x8086;

/// Which encoder goes with the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Nvidia,
    Amd,
    Intel,
    /// No graphics card: for tests, which run where there is none.
    Software,
}

/// Which of the adapters with these vendor ids to record on. The index means
/// nothing for the software kind. Tests ask for one kind `only`.
pub fn pick(vendors: &[u32], only: Option<Kind>) -> Result<(usize, Kind), String> {
    if only == Some(Kind::Software) {
        return Ok((0, Kind::Software));
    }
    // NVIDIA first: next to the graphics of a processor it is the card that
    // the game runs on. An AMD card next to an Intel processor is too.
    [(NVIDIA, Kind::Nvidia), (AMD, Kind::Amd), (INTEL, Kind::Intel)]
        .into_iter()
        .filter(|(_, kind)| only.is_none_or(|only| only == *kind))
        .find_map(|(vendor, kind)| Some((vendors.iter().position(|&id| id == vendor)?, kind)))
        .ok_or_else(|| "Renver needs graphics from NVIDIA, AMD or Intel, and this computer has none".to_string())
}

/// A clone is the same device.
#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub kind: Kind,
    /// The graphics are a part of the processor. They share its memory and
    /// its power with the game.
    pub integrated: bool,
    /// What the adapter calls itself.
    pub name: String,
    /// Driver version, `31.0.15.3623` for example, or `unknown`.
    pub driver: String,
}

impl Gpu {
    pub fn open() -> Result<Gpu, String> {
        Self::create(match std::env::var("NVR_TEST_ENCODER").as_deref() {
            Ok("software") => Some(Kind::Software),
            // For a computer that has a card next to them.
            Ok("intel") => Some(Kind::Intel),
            _ => None,
        })
    }

    pub(crate) fn create(only: Option<Kind>) -> Result<Gpu, String> {
        let adapters = if only == Some(Kind::Software) { Vec::new() } else { adapters()? };
        let vendors: Vec<u32> = adapters.iter().map(|(_, vendor)| *vendor).collect();
        let (index, kind) = pick(&vendors, only)?;
        let (adapter, driver_type, flags) = match kind {
            // WARP has no video support, and nothing asks it for any.
            Kind::Software => (None, D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT),
            // FFmpeg asks the device for `ID3D11VideoDevice`. A device for a
            // given adapter has to be of the unknown driver type.
            Kind::Nvidia | Kind::Amd | Kind::Intel => (
                Some(&adapters[index].0),
                D3D_DRIVER_TYPE_UNKNOWN,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            ),
        };
        let (mut device, mut context) = (None, None);
        // SAFETY: the adapter is alive and the out pointers are valid.
        unsafe {
            D3D11CreateDevice(
                adapter,
                driver_type,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(|error| format!("cannot open the graphics card: {error}"))?;
        let device: ID3D11Device = device.ok_or("no Direct3D device returned")?;
        let context: ID3D11DeviceContext = context.ok_or("no Direct3D context returned")?;
        // The capture hands out pictures on threads of its own.
        let multithread: ID3D11Multithread =
            context.cast().map_err(|error| format!("cannot share the graphics device between threads: {error}"))?;
        // SAFETY: a plain setting of a live context. It returns the old one.
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
        let (name, driver) = describe(&device).map_err(|error| format!("cannot describe the graphics card: {error}"))?;
        let integrated = kind != Kind::Software && shares_memory(&device);
        if integrated {
            go_first(&device);
        }
        Ok(Gpu { device, context, kind, integrated, name, driver })
    }
}

/// Has the graphics do Renver's work before that of the game, which would keep
/// them busy without a gap otherwise: a clip then has a third of its frames.
/// It is not much work, and without a higher priority the rest still works.
fn go_first(device: &ID3D11Device) {
    // SAFETY: the function takes these two numbers, and Windows knows it since
    // version 7. The first stands for this process.
    unsafe {
        let own = GetCurrentProcess();
        let _ = D3DKMTSetProcessSchedulingPriorityClass(own, D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH);
        let _ = device.cast::<IDXGIDevice>().and_then(|device| device.SetGPUThreadPriority(7));
    }
}

/// Whether the graphics behind `device` use the memory of the processor. A
/// driver that does not know the question is taken for that of a card.
fn shares_memory(device: &ID3D11Device) -> bool {
    let mut options = D3D11_FEATURE_DATA_D3D11_OPTIONS2::default();
    let size = size_of_val(&options) as u32;
    // SAFETY: the answer goes into a value of the type that belongs to the
    // question.
    let answer = unsafe { device.CheckFeatureSupport(D3D11_FEATURE_D3D11_OPTIONS2, (&raw mut options).cast(), size) };
    answer.is_ok() && options.UnifiedMemoryArchitecture.as_bool()
}

/// The adapters that are hardware, with their vendor ids.
fn adapters() -> Result<Vec<(IDXGIAdapter, u32)>, String> {
    let fail = |error: windows::core::Error| format!("cannot list the graphics cards: {error}");
    // SAFETY: no arguments to get wrong.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(fail)?;
    let mut found = Vec::new();
    loop {
        // SAFETY: an index past the end is answered with an error.
        let adapter = match unsafe { factory.EnumAdapters1(found.len() as u32) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(fail(error)),
        };
        // SAFETY: the adapter is alive.
        let desc = unsafe { adapter.GetDesc1() }.map_err(fail)?;
        found.push((adapter, desc));
    }
    Ok(found
        .into_iter()
        .filter(|(_, desc)| desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
        .map(|(adapter, desc)| (adapter.into(), desc.VendorId))
        .collect())
}

/// Keeps other threads off a device's context until it is dropped. The
/// protection that `create` turns on covers single calls, not a sequence.
/// The thread that took it has to give it back, so it cannot be sent.
pub struct Exclusive(ID3D11Multithread, PhantomData<*const ()>);

impl Exclusive {
    pub fn new(context: &ID3D11DeviceContext) -> Result<Self, String> {
        let multithread: ID3D11Multithread =
            context.cast().map_err(|error| format!("cannot lock the graphics device: {error}"))?;
        // SAFETY: the context is alive. The drop leaves what is entered here.
        unsafe { multithread.Enter() };
        Ok(Self(multithread, PhantomData))
    }
}

impl Drop for Exclusive {
    fn drop(&mut self) {
        // SAFETY: entered once in `new`, on this thread.
        unsafe { self.0.Leave() }
    }
}

/// The graphics cards with their drivers, for a report.
pub fn names() -> Result<Vec<String>, String> {
    let cards = adapters()?.into_iter().map(|(adapter, _)| described(&adapter));
    Ok(cards.map(|card| card.map_or_else(|error| format!("unknown: {error}"), |(name, driver)| format!("{name}, driver {driver}"))).collect())
}

/// Name and driver version of the adapter behind `device`.
fn describe(device: &ID3D11Device) -> windows::core::Result<(String, String)> {
    // SAFETY: the device is alive.
    described(&unsafe { device.cast::<IDXGIDevice>()?.GetAdapter() }?)
}

fn described(adapter: &IDXGIAdapter) -> windows::core::Result<(String, String)> {
    // SAFETY: the adapter is alive.
    let desc = unsafe { adapter.GetDesc() }?;
    let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
    // SAFETY: as above; the id is that of an interface.
    let driver = driver_version(unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) });
    Ok((String::from_utf16_lossy(&desc.Description[..end]), driver))
}

/// The four parts of a driver's version. It only informs, so no answer is no
/// reason to give up.
fn driver_version(answer: windows::core::Result<i64>) -> String {
    let Ok(version) = answer else { return "unknown".to_string() };
    let part = |shift: u32| (version >> shift) & 0xffff;
    format!("{}.{}.{}.{}", part(48), part(32), part(16), part(0))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_UNSUPPORTED;

    use super::*;

    #[test]
    fn nvidia_wins_then_amd_then_intel() {
        assert_eq!(pick(&[0x8086, 0x10de], None).unwrap(), (1, Kind::Nvidia));
        assert_eq!(pick(&[0x1002, 0x8086], None).unwrap(), (0, Kind::Amd));
        assert_eq!(pick(&[0x1002, 0x10de], None).unwrap(), (1, Kind::Nvidia));
        assert_eq!(pick(&[0x8086], None).unwrap(), (0, Kind::Intel));
        assert!(pick(&[0x15ad], None).unwrap_err().contains("NVIDIA, AMD or Intel"));
        assert_eq!(pick(&[0x8086], Some(Kind::Software)).unwrap().1, Kind::Software);
        assert_eq!(pick(&[0x10de, 0x8086], Some(Kind::Intel)).unwrap(), (1, Kind::Intel));
    }

    #[test]
    fn a_driver_that_does_not_answer_is_unknown() {
        assert_eq!(driver_version(Ok(0x001f_0000_000f_0e27)), "31.0.15.3623");
        assert_eq!(driver_version(Err(DXGI_ERROR_UNSUPPORTED.into())), "unknown");
    }

    /// Whether another thread gets at the context within `wait`.
    fn free(gpu: &Gpu, wait: Duration) -> bool {
        let (context, (sender, receiver)) = (gpu.context.clone(), mpsc::channel());
        std::thread::spawn(move || {
            let _exclusive = Exclusive::new(&context).unwrap();
            let _ = sender.send(());
        });
        receiver.recv_timeout(wait).is_ok()
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn a_context_is_exclusive_until_the_guard_goes() {
        // Long, as Wine has one lock for all devices and other tests use it.
        const LONG: Duration = Duration::from_secs(30);
        let gpu = Gpu::create(Some(Kind::Software)).unwrap();
        let exclusive = Exclusive::new(&gpu.context).unwrap();
        assert!(!free(&gpu, Duration::from_millis(300)));
        drop(exclusive);
        assert!(free(&gpu, LONG));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _exclusive = Exclusive::new(&gpu.context).unwrap();
            panic!("on purpose");
        }));
        assert!(panicked.is_err() && free(&gpu, LONG));
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn the_software_device_says_what_it_is() {
        let gpu = Gpu::create(Some(Kind::Software)).unwrap();
        assert_eq!(gpu.kind, Kind::Software);
        assert!(!gpu.name.is_empty());
        assert_eq!(gpu.driver.split('.').filter(|part| part.parse::<u16>().is_ok()).count(), 4);
    }
}
