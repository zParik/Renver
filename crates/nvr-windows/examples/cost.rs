//! Measures how many frames a game loses while Renver records it.
//!
//!   cost [CODEC] [FPS] [LOOPS] [WIDTHxHEIGHT] [LINE OF THE CONFIG FILE]
//!
//! Opens a window that keeps the graphics card busy, and records only that
//! window, without sound. `NVR_TEST_ENCODER=intel` takes Intel's graphics on a
//! computer that has a card next to them.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use nvr_windows::hotkeys::Action;
use nvr_windows::keys::Combo;
use nvr_windows::log;
use nvr_windows::session::{Event, State, Ui, run_with};
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCSTR, Result, s, w};

const SHADER: &str = "
cbuffer Settings : register(b0) { float start; int loops; float2 unused; };
float4 vertex(uint id : SV_VertexID) : SV_Position {
    float2 at = float2((id << 1) & 2, id & 2);
    return float4(at * float2(2, -2) + float2(-1, 1), 0, 1);
}
float4 pixel(float4 at : SV_Position) : SV_Target {
    float2 q = at.xy * 0.01;
    float a = start;
    for (int i = 0; i < loops; i++) a += sin(q.x + a) * cos(q.y - a);
    return float4(frac(a), frac(a * 2), frac(a * 3), 1);
}";

/// How long the recorder is on or off, and how much of that is not counted.
const PHASE: Duration = Duration::from_secs(6);
const SETTLE: Duration = Duration::from_millis(2500);

/// Draws in a frame of the game.
const PARTS: u32 = 60;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |index: usize, usual: &str| args.get(index).cloned().unwrap_or_else(|| usual.to_string());
    if arg(0, "") == "load" {
        load(arg(1, "").parse().unwrap(), &arg(2, "")).unwrap();
    } else {
        measure(&arg(0, "h264"), &arg(1, "60"), &arg(2, "300"), &arg(3, "1920x1080"), &arg(4, ""));
    }
}

/// Keeps what the session says, for when something goes wrong.
struct Quiet(Mutex<Vec<String>>);

impl Ui for Quiet {
    fn saved(&self, _: &Path, _: Option<&str>) {}
    fn failed(&self, reason: &str) {
        self.0.lock().unwrap().push(reason.to_string());
    }
    fn tell(&self, text: &str) {
        self.0.lock().unwrap().push(text.to_string());
    }
    fn state(&self, state: &State) {
        self.0.lock().unwrap().push(state.text.clone());
    }
    fn keys(&self, _: [Option<Combo>; Action::COUNT]) {}
}

fn measure(codec: &str, fps: &str, loops: &str, size: &str, more: &str) {
    let own = std::env::current_exe().unwrap();
    let mut game = Command::new(&own).args(["load", loops, size]).stdout(Stdio::piped()).spawn().unwrap();
    let frames: Arc<Mutex<Vec<Instant>>> = Arc::default();
    let output = BufReader::new(game.stdout.take().unwrap());
    let seen = frames.clone();
    // A line for every ten frames.
    std::thread::spawn(move || output.lines().for_each(|_| seen.lock().unwrap().push(Instant::now())));

    let folder = std::env::temp_dir().join(format!("renver-cost-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    log::init(&folder.join("renver.log"));
    let config = folder.join("config.toml");
    let text = format!("duration_secs = 30\nfps = {fps}\ncodec = {codec:?}\naudio_tracks = []\noutput_dir = {:?}\ngames = [{own:?}]\n{more}\n", folder.join("clips"));
    std::fs::write(&config, text).unwrap();
    let rate = |from: Instant| {
        let frames = frames.lock().unwrap();
        let counted: Vec<_> = frames.iter().filter(|at| **at >= from).collect();
        let (first, last) = (counted.first().unwrap(), counted.last().unwrap());
        (counted.len() - 1) as f64 * 10.0 / last.duration_since(**first).as_secs_f64()
    };

    let said = Arc::new(Quiet(Mutex::default()));
    let (mut on, mut off) = (Vec::new(), Vec::new());
    for phase in 0..5 {
        let recorder = (phase % 2 == 1).then(|| {
            let (sender, receiver) = mpsc::channel();
            let (config, ui) = (config.clone(), said.clone());
            (sender, std::thread::spawn(move || run_with(&config, None, receiver, ui)))
        });
        std::thread::sleep(SETTLE);
        let from = Instant::now();
        std::thread::sleep(PHASE - SETTLE);
        if recorder.is_some() { on.push(rate(from)) } else { off.push(rate(from)) }
        if let Some((sender, thread)) = recorder {
            sender.send(Event::Quit).unwrap();
            thread.join().unwrap();
        }
    }
    let _ = game.kill();
    let _ = game.wait();
    let mean = |list: &[f64]| list.iter().sum::<f64>() / list.len() as f64;
    println!("{codec} {fps} fps, {size}: off {off:.1?}, on {on:.1?}, loss {:.1} %", 100.0 * (1.0 - mean(&on) / mean(&off)));
    println!("  {:?}", said.0.lock().unwrap());
    for line in std::fs::read_to_string(folder.join("renver.log")).unwrap_or_default().lines() {
        println!("  {line}");
    }
    let _ = std::fs::remove_dir_all(&folder);
}

#[repr(C)]
struct Settings {
    start: f32,
    loops: i32,
    unused: [f32; 2],
}

fn compile(entry: PCSTR, target: PCSTR) -> Vec<u8> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source is as long as said, and the names end in a NUL. The
    // code is copied while the blob lives.
    unsafe {
        D3DCompile(SHADER.as_ptr().cast(), SHADER.len(), PCSTR::null(), None, None, entry, target, 0, 0, &mut code, None).unwrap();
        let code = code.unwrap();
        std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize()).to_vec()
    }
}

unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: passes on what Windows gave.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Draws into a window without a frame, as fast as the graphics card can.
fn load(loops: i32, size: &str) -> Result<()> {
    let (width, height) = size.split_once('x').expect("a size like 1920x1080");
    let (width, height): (u32, u32) = (width.parse().unwrap(), height.parse().unwrap());
    let vendor = if std::env::var("NVR_TEST_ENCODER").as_deref() == Ok("intel") { 0x8086 } else { 0x10de };
    // SAFETY: every object is used on this thread while it lives, every out
    // pointer is valid, and the descriptions fit what they describe.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: w!("RenverCost"), ..Default::default() };
        RegisterClassW(&class);
        let style = WS_POPUP | WS_VISIBLE;
        let window = CreateWindowExW(WS_EX_TOPMOST, w!("RenverCost"), w!("Renver test game"), style, 0, 0, width as i32, height as i32, None, None, None, None)?;
        let factory: IDXGIFactory2 = CreateDXGIFactory1()?;
        let adapter = (0..).map_while(|index| factory.EnumAdapters1(index).ok()).find(|adapter| adapter.GetDesc1().is_ok_and(|desc| desc.VendorId == vendor));
        let adapter: IDXGIAdapter = adapter.expect("no such graphics").cast()?;
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_FLAG(0), None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))?;
        let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device.unwrap(), context.unwrap());
        let used = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?;
        eprintln!("the game runs on {}, {:x}", String::from_utf16_lossy(&used.Description).trim_end_matches('\0'), used.AdapterLuid.LowPart);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32,
            ..Default::default()
        };
        let chain = factory.CreateSwapChainForHwnd(&device, window, &desc, None, None)?;
        let (mut vertex, mut pixel, mut settings) = (None, None, None);
        device.CreateVertexShader(&compile(s!("vertex"), s!("vs_5_0")), None, Some(&mut vertex))?;
        device.CreatePixelShader(&compile(s!("pixel"), s!("ps_5_0")), None, Some(&mut pixel))?;
        let buffer = D3D11_BUFFER_DESC { ByteWidth: size_of::<Settings>() as u32, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
        device.CreateBuffer(&buffer, None, Some(&mut settings))?;
        let desc = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ScissorEnable: true.into(), DepthClipEnable: true.into(), ..Default::default() };
        let mut rasterizer = None;
        device.CreateRasterizerState(&desc, Some(&mut rasterizer))?;
        let began = Instant::now();
        let mut message = MSG::default();
        // So that a run that failed leaves no window behind.
        for frame in 0u64.. {
            if began.elapsed() > PHASE * 6 {
                break;
            }
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            let values = Settings { start: frame as f32 * 0.01, loops, unused: [0.0; 2] };
            context.UpdateSubresource(settings.as_ref().unwrap(), 0, None, (&raw const values).cast(), 0, 0);
            let back: ID3D11Texture2D = chain.GetBuffer(0)?;
            let mut target = None;
            device.CreateRenderTargetView(&back, None, Some(&mut target))?;
            context.OMSetRenderTargets(Some(&[target]), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: width as f32, Height: height as f32, MaxDepth: 1.0, ..Default::default() }]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(vertex.as_ref(), None);
            context.PSSetShader(pixel.as_ref(), None);
            context.PSSetConstantBuffers(0, Some(std::slice::from_ref(&settings)));
            // In parts, as a game has many draws and not one long one.
            context.RSSetState(rasterizer.as_ref());
            for part in 0..PARTS {
                let side = |part: u32| (part * height / PARTS) as i32;
                context.RSSetScissorRects(Some(&[RECT { left: 0, top: side(part), right: width as i32, bottom: side(part + 1) }]));
                context.Draw(3, 0);
            }
            chain.Present(0, DXGI_PRESENT_ALLOW_TEARING).ok()?;
            if frame % 10 == 0 {
                println!("{frame}");
            }
        }
    }
    Ok(())
}
