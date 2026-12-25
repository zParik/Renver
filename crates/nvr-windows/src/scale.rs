//! Turns the picture of a window into a frame for the video encoder: scaled to
//! fit, centred on black, and in NV12 with the limited range of BT.709. The
//! input overlay is laid over it.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D11_SRV_DIMENSION_TEXTURE2D, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::core::{PCSTR, s};

use crate::convert::Converter;
use crate::gpu::{Exclusive, Gpu, Kind};
use crate::log;
use crate::window::fit;

const SHADER: &str = include_str!("scale.hlsl");

/// Black in the limited range.
const BLACK_LUMA: [f32; 4] = [16.0 / 255.0; 4];
const BLACK_CHROMA: [f32; 4] = [128.0 / 255.0; 4];

/// The size of the video for a monitor of `monitor` pixels: its own, made even
/// as NV12 needs, and scaled down where the codec's encoders take no more.
pub fn clip_size(monitor: (u32, u32), codec: &str) -> (u32, u32) {
    let limit: u64 = if codec == "h264" { 4096 } else { 8192 };
    let longest = u64::from(monitor.0.max(monitor.1));
    let side = |length: u32| {
        let length = u64::from(length);
        let scaled = if longest > limit { (length * limit + longest / 2) / longest } else { length };
        (scaled as u32 & !1).max(2)
    };
    (side(monitor.0), side(monitor.1))
}

/// Where a frame is drawn: the two planes of an NV12 picture.
pub struct Nv12 {
    size: (u32, u32),
    luma: ID3D11RenderTargetView,
    chroma: ID3D11RenderTargetView,
    /// The textures of the planes, when they are textures of their own.
    planes: Option<[ID3D11Texture2D; 2]>,
    /// The texture that has both.
    texture: Option<ID3D11Texture2D>,
}

impl Nv12 {
    /// The planes of one NV12 texture, which is what the hardware encoders
    /// take. The views keep the texture alive.
    pub fn from_texture(gpu: &Gpu, texture: ID3D11Texture2D, size: (u32, u32)) -> Result<Self, String> {
        // The format of a view says which plane it shows.
        Ok(Self {
            size,
            luma: target_view(gpu, &texture, DXGI_FORMAT_R8_UNORM)?,
            chroma: target_view(gpu, &texture, DXGI_FORMAT_R8G8_UNORM)?,
            planes: None,
            texture: Some(texture),
        })
    }

    /// A texture for each plane, which the software encoder reads back.
    pub fn planes(gpu: &Gpu, size: (u32, u32)) -> Result<Self, String> {
        // `read` counts on a chroma row being as long as a luma row.
        if size.0 % 2 != 0 || size.1 % 2 != 0 {
            return Err(format!("a video frame cannot be {} by {} pixels: both must be even", size.0, size.1));
        }
        let plane = |(width, height), format| {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            texture(gpu, &desc)
        };
        let luma = plane(size, DXGI_FORMAT_R8_UNORM)?;
        let chroma = plane((size.0 / 2, size.1 / 2), DXGI_FORMAT_R8G8_UNORM)?;
        Ok(Self {
            size,
            luma: target_view(gpu, &luma, DXGI_FORMAT_R8_UNORM)?,
            chroma: target_view(gpu, &chroma, DXGI_FORMAT_R8G8_UNORM)?,
            planes: Some([luma, chroma]),
            texture: None,
        })
    }

    /// The luma and the chroma plane, rows without padding. Only for a frame
    /// made by `planes`.
    pub fn read(&self, gpu: &Gpu) -> Result<(Vec<u8>, Vec<u8>), String> {
        let [luma, chroma] = self.planes.as_ref().ok_or("an NV12 texture is not read back")?;
        // Two bytes to a chroma pixel: both planes are as wide in bytes.
        let width = self.size.0 as usize;
        Ok((read_plane(gpu, luma, width)?, read_plane(gpu, chroma, width)?))
    }
}

fn texture(gpu: &Gpu, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, String> {
    let mut texture = None;
    // SAFETY: the description and the out pointer are valid.
    unsafe { gpu.device.CreateTexture2D(desc, None, Some(&mut texture)) }
        .map_err(|error| format!("cannot make a video frame: {error}"))?;
    texture.ok_or_else(|| "no texture returned".to_string())
}

fn target_view(gpu: &Gpu, texture: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<ID3D11RenderTargetView, String> {
    let desc = D3D11_RENDER_TARGET_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    let mut view = None;
    // SAFETY: the description and the out pointer are valid; a format that the
    // texture cannot show is answered with an error.
    unsafe { gpu.device.CreateRenderTargetView(texture, Some(&desc), Some(&mut view)) }
        .map_err(|error| format!("cannot draw into a video frame: {error}"))?;
    view.ok_or_else(|| "no render target returned".to_string())
}

/// Copies a plane to memory the processor can read.
fn read_plane(gpu: &Gpu, plane: &ID3D11Texture2D, width: usize) -> Result<Vec<u8>, String> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: the texture is alive and the description writable.
    unsafe { plane.GetDesc(&mut desc) };
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    let staging = texture(gpu, &desc)?;
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: the textures differ only in usage and belong to this device; a
    // staging texture made for reading can be mapped.
    unsafe {
        gpu.context.CopyResource(&staging, plane);
        gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
    }
    .map_err(|error| format!("cannot read a video frame: {error}"))?;
    let mut bytes = Vec::with_capacity(width * desc.Height as usize);
    for row in 0..desc.Height as usize {
        // SAFETY: the mapping holds `Height` rows, `RowPitch` apart, of at
        // least `width` bytes each, until the unmap below.
        let line = unsafe {
            std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(row * mapped.RowPitch as usize), width)
        };
        bytes.extend_from_slice(line);
    }
    // SAFETY: mapped above, and no slice of it is left.
    unsafe { gpu.context.Unmap(&staging, 0) };
    Ok(bytes)
}

/// The part of the source texture that the shader samples, as `scale.hlsl`
/// declares it.
#[repr(C)]
struct Content {
    /// The content's size as a share of the texture's.
    span: [f32; 2],
    /// The middle of its last pixel: linear sampling further out would mix in
    /// what lies next to the content.
    last: [f32; 2],
}

/// What it takes to blend a picture into the planes of a frame.
struct Ink {
    luma: ID3D11PixelShader,
    chroma: ID3D11PixelShader,
    blend: ID3D11BlendState,
}

impl Ink {
    fn new(device: &ID3D11Device) -> Result<Self, String> {
        let fail = |error: windows::core::Error| format!("cannot prepare the input overlay: {error}");
        let (luma_code, chroma_code) = (compile(SHADER, s!("over_luma"), s!("ps_5_0"))?, compile(SHADER, s!("over_chroma"), s!("ps_5_0"))?);
        let mut desc = D3D11_BLEND_DESC::default();
        desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let (mut luma, mut chroma, mut blend) = (None, None, None);
        // SAFETY: the shader code is what the compiler returned, the
        // description is complete and the out pointers valid.
        unsafe {
            device.CreatePixelShader(&luma_code, None, Some(&mut luma)).map_err(fail)?;
            device.CreatePixelShader(&chroma_code, None, Some(&mut chroma)).map_err(fail)?;
            device.CreateBlendState(&desc, Some(&mut blend)).map_err(fail)?;
        }
        let missing = "the graphics driver returned no object for the input overlay";
        Ok(Self { luma: luma.ok_or(missing)?, chroma: chroma.ok_or(missing)?, blend: blend.ok_or(missing)? })
    }
}

/// The picture that `Scaler::draw_over` lays over frames.
struct Layer {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    size: (u32, u32),
}

pub struct Scaler {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    pub size: (u32, u32),
    /// Empty until something is first laid over a frame. A failure stays, since
    /// the next try would compile the same shaders in the middle of a game.
    ink: Option<Result<Ink, String>>,
    layer: Option<Layer>,
    /// Where the layer goes in the next frame, if it does.
    over: Option<(u32, u32)>,
    /// The layer is another one than in the last frame.
    pub relaid: bool,
    /// Why nothing could be laid over the frame.
    pub problem: Option<String>,
    vertex: ID3D11VertexShader,
    luma: ID3D11PixelShader,
    chroma: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    content: ID3D11Buffer,
    /// Does the work of the two shaders above where that is known to help.
    converter: Option<Converter>,
}

impl Scaler {
    /// A scaler for frames of `size` pixels, both sides even.
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self, String> {
        let fail = |error: windows::core::Error| format!("cannot prepare the scaler: {error}");
        let vertex_code = compile(SHADER, s!("corner"), s!("vs_5_0"))?;
        let luma_code = compile(SHADER, s!("luma"), s!("ps_5_0"))?;
        let chroma_code = compile(SHADER, s!("chroma"), s!("ps_5_0"))?;

        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MipLODBias: 0.0,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: D3D11_FLOAT32_MAX,
        };
        let buffer_desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Content>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let (mut vertex, mut luma, mut chroma, mut sampler, mut content) = (None, None, None, None, None);
        let device = &gpu.device;
        // SAFETY: the shader code is what the compiler returned, the
        // descriptions are complete and the out pointers valid.
        unsafe {
            device.CreateVertexShader(&vertex_code, None, Some(&mut vertex)).map_err(fail)?;
            device.CreatePixelShader(&luma_code, None, Some(&mut luma)).map_err(fail)?;
            device.CreatePixelShader(&chroma_code, None, Some(&mut chroma)).map_err(fail)?;
            device.CreateSamplerState(&sampler_desc, Some(&mut sampler)).map_err(fail)?;
            device.CreateBuffer(&buffer_desc, None, Some(&mut content)).map_err(fail)?;
        }
        let missing = "the graphics driver returned no object for the scaler";
        Ok(Self {
            device: gpu.device.clone(),
            context: gpu.context.clone(),
            size,
            ink: None,
            layer: None,
            over: None,
            relaid: false,
            problem: None,
            vertex: vertex.ok_or(missing)?,
            luma: luma.ok_or(missing)?,
            chroma: chroma.ok_or(missing)?,
            sampler: sampler.ok_or(missing)?,
            content: content.ok_or(missing)?,
            converter: if gpu.kind == Kind::Intel { Converter::new(device, &gpu.context, size).ok() } else { None },
        })
    }

    /// Has the next picture try again what failed.
    pub fn forget_failure(&mut self) {
        self.problem = None;
        self.ink.take_if(|ink| ink.is_err());
    }

    /// Gives the layer the `part` of `pixels` that differs from what it holds.
    fn upload(&mut self, pixels: &[u32], size: (u32, u32), mut part: [usize; 4]) -> Result<(), String> {
        if pixels.len() != size.0 as usize * size.1 as usize {
            return Err(format!("the input overlay has {} pixels instead of {} by {}", pixels.len(), size.0, size.1));
        }
        self.ink.get_or_insert_with(|| Ink::new(&self.device)).as_ref().map_err(String::clone)?;
        if self.layer.as_ref().is_none_or(|layer| layer.size != size) {
            self.layer = Some(self.new_layer(size)?);
            // A new layer holds nothing yet.
            part = [0, 0, size.0 as usize, size.1 as usize];
        }
        let Some(layer) = &self.layer else { return Ok(()) };
        let [left, top, width, height] = part;
        if left + width > size.0 as usize || top + height > size.1 as usize {
            return Err(format!("the input overlay changed at {part:?}, outside its {} by {} pixels", size.0, size.1));
        }
        let area = D3D11_BOX { left: left as u32, top: top as u32, front: 0, right: (left + width) as u32, bottom: (top + height) as u32, back: 1 };
        let first = pixels[top * size.0 as usize + left..].as_ptr();
        let _exclusive = Exclusive::new(&self.context)?;
        // SAFETY: the texture has `size`, the first check says that `pixels`
        // has as many rows of that length, and the second one that `area` is
        // inside them. The rows of `area` lie as far apart as those of `pixels`.
        unsafe { self.context.UpdateSubresource(&layer.texture, 0, Some(&area), first.cast(), size.0 * 4, 0) };
        Ok(())
    }

    fn new_layer(&self, size: (u32, u32)) -> Result<Layer, String> {
        let fail = |error: windows::core::Error| format!("cannot keep the input overlay on the graphics card: {error}");
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let (mut texture, mut view) = (None, None);
        let missing = "the graphics driver returned no texture for the input overlay";
        // SAFETY: the description and the out pointers are valid.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.map_err(fail)?;
        let texture = texture.ok_or(missing)?;
        // SAFETY: as above. The view is of the whole texture.
        unsafe { self.device.CreateShaderResourceView(&texture, None, Some(&mut view)) }.map_err(fail)?;
        Ok(Layer { texture, view: view.ok_or(missing)?, size })
    }

    /// Draws one frame. `content` is the part of `source`, from its top left
    /// corner, that holds the picture. Without a picture the frame is black.
    pub fn draw(&mut self, source: Option<&ID3D11Texture2D>, content: (u32, u32), target: &Nv12) -> Result<(), String> {
        let over = self.over.take();
        self.relaid = false;
        let context = &self.context;
        // Until the state is cleared again. A driver may have threads that use
        // the context, and one call of theirs in between spoils the frame.
        let _exclusive = Exclusive::new(context)?;
        // SAFETY: the context is alive. The encoder leaves its own state on the
        // shared context, so all of it goes before and after.
        unsafe {
            context.ClearState();
        }
        // SAFETY: the views belong to this context's device and the colours are
        // four floats.
        let black = || unsafe {
            context.ClearRenderTargetView(&target.luma, &BLACK_LUMA);
            context.ClearRenderTargetView(&target.chroma, &BLACK_CHROMA);
        };
        let Some(source) = source else {
            black();
            return Ok(());
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the texture is alive and the description writable.
        unsafe { source.GetDesc(&mut desc) };
        let content = (content.0.min(desc.Width), content.1.min(desc.Height));
        if content.0 == 0 || content.1 == 0 {
            black();
            return Ok(());
        }

        // Even edges, so that each chroma pixel is wholly picture or black.
        let (x, y, width, height) = fit(content, self.size);
        let (x, y) = (x & !1, y & !1);
        let (width, height) = ((width & !1).max(2), (height & !1).max(2));
        let mut converted = false;
        if let (Some(converter), Some(texture)) = (&mut self.converter, &target.texture) {
            match converter.convert(source, (desc.Width, desc.Height), content, (x as u32, y as u32, width, height), texture) {
                // Anything more would have the units that draw the game wait
                // for the converter, and the capture for both.
                Ok(()) if over.is_none() => return Ok(()),
                Ok(()) => converted = true,
                Err(error) => {
                    log!("the video converter of the graphics does not work, shaders take over: {error}");
                    self.converter = None;
                }
            }
        }
        // A picture that fills the frame hides it all.
        if !converted && (width, height) != self.size {
            black();
        }
        let viewport = |scale: f32| D3D11_VIEWPORT {
            TopLeftX: x as f32 * scale,
            TopLeftY: y as f32 * scale,
            Width: width as f32 * scale,
            Height: height as f32 * scale,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        // Made anew each time, as the capture's textures change.
        let view_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 },
            },
        };
        let mut view = None;
        // SAFETY: the description and the out pointer are valid.
        unsafe { self.device.CreateShaderResourceView(source, Some(&view_desc), Some(&mut view)) }
            .map_err(|error| format!("cannot read the window's picture: {error}"))?;

        let sampled = Content {
            span: [content.0 as f32 / desc.Width as f32, content.1 as f32 / desc.Height as f32],
            last: [(content.0 as f32 - 0.5) / desc.Width as f32, (content.1 as f32 - 0.5) / desc.Height as f32],
        };
        // SAFETY: every object belongs to this context's device, and the data
        // for the buffer is as large as the buffer.
        unsafe {
            context.UpdateSubresource(&self.content, 0, None, (&raw const sampled).cast(), 0, 0);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.content.clone())]));
            context.PSSetShaderResources(0, Some(&[view]));
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            let planes = [(&target.luma, &self.luma, 1.0), (&target.chroma, &self.chroma, 0.5)];
            for (plane, shader, scale) in planes.into_iter().filter(|_| !converted) {
                context.OMSetRenderTargets(Some(&[Some(plane.clone())]), None);
                context.RSSetViewports(Some(&[viewport(scale)]));
                context.PSSetShader(shader, None);
                context.Draw(3, 0);
            }
            if let (Some(at), Some(layer), Some(Ok(ink))) = (over, &self.layer, &self.ink) {
                context.PSSetShaderResources(0, Some(&[Some(layer.view.clone())]));
                context.OMSetBlendState(&ink.blend, None, u32::MAX);
                for (plane, shader, scale) in [(&target.luma, &ink.luma, 1.0), (&target.chroma, &ink.chroma, 0.5)] {
                    let place = D3D11_VIEWPORT {
                        TopLeftX: at.0 as f32 * scale,
                        TopLeftY: at.1 as f32 * scale,
                        Width: layer.size.0 as f32 * scale,
                        Height: layer.size.1 as f32 * scale,
                        MinDepth: 0.0,
                        MaxDepth: 1.0,
                    };
                    context.OMSetRenderTargets(Some(&[Some(plane.clone())]), None);
                    context.RSSetViewports(Some(&[place]));
                    context.PSSetShader(shader, None);
                    context.Draw(3, 0);
                }
            }
            // Lets go of the source and the frame.
            context.ClearState();
        }
        Ok(())
    }
}

impl nvr_core::inputs::Compositor for Scaler {
    /// Lays a picture of `size` pixels over the next frame, with its top left
    /// corner at `at`. `pixels` are premultiplied, with blue in the lowest
    /// byte. Without them the picture of the last call is used again. With
    /// them comes the part that differs from it. What goes wrong is left in
    /// `problem`, and the frame comes without the picture.
    fn draw_over(&mut self, pixels: Option<(&Vec<u32>, [usize; 4])>, size: (i32, i32), at: (i32, i32)) {
        if let Some((pixels, part)) = pixels {
            self.relaid = true;
            self.problem = self.upload(pixels, (size.0 as u32, size.1 as u32), part).err();
            if self.problem.is_some() {
                self.layer = None;
            }
        }
        // An even corner, so that a chroma pixel covers four of the layer.
        self.over = self.layer.as_ref().map(|_| (at.0.max(0) as u32 & !1, at.1.max(0) as u32 & !1));
    }
}

/// Compiles one function of `source`, or says what the compiler has against it.
fn compile(source: &str, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>, String> {
    let (mut code, mut messages) = (None, None);
    // SAFETY: the source is readable for the length given, the names end in a
    // NUL and the out pointers are valid.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut messages),
        )
    };
    let bytes = |blob: ID3DBlob| {
        // SAFETY: a blob's pointer and size describe its contents, which are
        // copied while it lives.
        unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }.to_vec()
    };
    if let Err(error) = compiled {
        let text = messages.map(bytes).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        return Err(format!("cannot compile the shader: {error} {}", text.trim_end_matches('\0').trim_end()));
    }
    code.map(bytes).ok_or_else(|| "the shader compiler returned nothing".to_string())
}

#[cfg(test)]
mod tests {
    use nvr_core::inputs::Compositor;

    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;

    use super::*;

    // Blue, green, red, alpha, as the capture's textures hold them.
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];

    #[test]
    fn a_clip_is_even_and_no_wider_than_h264_encoders_take() {
        assert_eq!(clip_size((2560, 1440), "h264"), (2560, 1440));
        assert_eq!(clip_size((5120, 1440), "h264"), (4096, 1152));
        assert_eq!(clip_size((5120, 1440), "hevc"), (5120, 1440));
        assert_eq!(clip_size((1366, 767), "h264"), (1366, 766));
    }

    #[test]
    fn a_clip_keeps_its_shape_within_both_limits_and_is_never_empty() {
        assert_eq!(clip_size((1440, 5120), "h264"), (1152, 4096));
        assert_eq!(clip_size((16384, 4320), "av1"), (8192, 2160));
        assert_eq!(clip_size((0, 0), "h264"), (2, 2));
        assert_eq!(clip_size((100_000, 1), "h264"), (4096, 2));
    }

    #[test]
    fn a_shader_that_does_not_compile_says_why() {
        let error = compile("float4 luma() : SV_Target { return nothing; }", s!("luma"), s!("ps_5_0")).unwrap_err();
        assert!(error.contains("nothing"), "{error}");
    }

    fn software() -> Gpu {
        Gpu::create(Some(Kind::Software)).unwrap()
    }

    /// A texture as the capture hands one out, with the colour `pixel` gives
    /// for each place.
    fn source(gpu: &Gpu, size: (u32, u32), pixel: impl Fn(u32, u32) -> [u8; 4]) -> ID3D11Texture2D {
        let pixels: Vec<u8> = (0..size.1).flat_map(|y| (0..size.0).map(move |x| (x, y))).flat_map(|(x, y)| pixel(x, y)).collect();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: size.0 * 4, SysMemSlicePitch: 0 };
        let mut texture = None;
        // SAFETY: `pixels` holds every row the description and the pitch name.
        unsafe { gpu.device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.unwrap();
        texture.unwrap()
    }

    /// Checks every pixel of a frame: `expected` gives Y, U and V for a place
    /// in the luma plane.
    #[track_caller]
    fn check((luma, chroma): &(Vec<u8>, Vec<u8>), size: (u32, u32), expected: impl Fn(u32, u32) -> [u8; 3]) {
        let near = |got: u8, want: u8| got.abs_diff(want) <= 1;
        assert_eq!(luma.len() as u32, size.0 * size.1);
        assert_eq!(chroma.len() as u32, size.0 * size.1 / 2);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let [want, u, v] = expected(x, y);
                let got = luma[(y * size.0 + x) as usize];
                assert!(near(got, want), "Y at {x},{y}: {got}, not {want}");
                let at = (y / 2 * size.0 + x / 2 * 2) as usize;
                assert!(near(chroma[at], u) && near(chroma[at + 1], v), "UV at {x},{y}: {:?}, not {u},{v}", &chroma[at..at + 2]);
            }
        }
    }

    const BLACK_YUV: [u8; 3] = [16, 128, 128];
    const WHITE_YUV: [u8; 3] = [235, 128, 128];
    const RED_YUV: [u8; 3] = [63, 102, 240];
    const GREEN_YUV: [u8; 3] = [173, 42, 26];
    const BLUE_YUV: [u8; 3] = [32, 240, 118];

    /// Draws into planes of `size` and reads them back.
    fn drawn(gpu: &Gpu, scaler: &mut Scaler, size: (u32, u32), texture: Option<&ID3D11Texture2D>, content: (u32, u32)) -> (Vec<u8>, Vec<u8>) {
        let target = Nv12::planes(gpu, size).unwrap();
        scaler.draw(texture, content, &target).unwrap();
        target.read(gpu).unwrap()
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn colours_become_limited_range_bt709() {
        let gpu = software();
        let mut scaler = Scaler::new(&gpu, (64, 32)).unwrap();
        for (colour, yuv) in [(WHITE, WHITE_YUV), ([0, 0, 0, 255], BLACK_YUV), (RED, RED_YUV)] {
            let texture = source(&gpu, (64, 32), |_, _| colour);
            check(&drawn(&gpu, &mut scaler, (64, 32), Some(&texture), (64, 32)), (64, 32), |_, _| yuv);
        }
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn a_narrow_picture_stands_between_black_bars() {
        let gpu = software();
        let mut scaler = Scaler::new(&gpu, (200, 100)).unwrap();
        let white = source(&gpu, (100, 100), |_, _| WHITE);
        let frame = drawn(&gpu, &mut scaler, (200, 100), Some(&white), (100, 100));
        check(&frame, (200, 100), |x, _| if (50..150).contains(&x) { WHITE_YUV } else { BLACK_YUV });
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn a_picture_is_neither_flipped_nor_mirrored() {
        let gpu = software();
        let mut scaler = Scaler::new(&gpu, (64, 32)).unwrap();
        let corner = |x: u32, y: u32| usize::from(x >= 32) + 2 * usize::from(y >= 16);
        let texture = source(&gpu, (64, 32), |x, y| [RED, GREEN, BLUE, WHITE][corner(x, y)]);
        let frame = drawn(&gpu, &mut scaler, (64, 32), Some(&texture), (64, 32));
        check(&frame, (64, 32), |x, y| [RED_YUV, GREEN_YUV, BLUE_YUV, WHITE_YUV][corner(x, y)]);
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn bars_of_an_odd_height_become_even() {
        let gpu = software();
        assert_eq!(fit((64, 38), (64, 64)), (0, 13, 64, 38));
        let mut scaler = Scaler::new(&gpu, (64, 64)).unwrap();
        let white = source(&gpu, (64, 38), |_, _| WHITE);
        let frame = drawn(&gpu, &mut scaler, (64, 64), Some(&white), (64, 38));
        check(&frame, (64, 64), |_, y| if (12..50).contains(&y) { WHITE_YUV } else { BLACK_YUV });
    }

    /// A graphics driver may use the context on a thread of its own.
    #[test]
    #[ignore = "needs Direct3D"]
    fn another_thread_does_not_disturb_a_drawing() {
        let gpu = software();
        let mut scaler = Scaler::new(&gpu, (64, 32)).unwrap();
        let red = source(&gpu, (64, 32), |_, _| RED);
        std::thread::scope(|scope| {
            let other = scope.spawn(|| {
                for _ in 0..50_000 {
                    // SAFETY: a call without arguments on a live context.
                    unsafe { gpu.context.ClearState() };
                }
            });
            while !other.is_finished() {
                let frame = drawn(&gpu, &mut scaler, (64, 32), Some(&red), (64, 32));
                check(&frame, (64, 32), |_, _| RED_YUV);
            }
        });
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn planes_of_an_odd_size_are_refused() {
        let gpu = software();
        for size in [(63, 32), (64, 31)] {
            assert!(Nv12::planes(&gpu, size).is_err(), "{size:?}");
        }
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn no_picture_is_black_also_after_a_picture() {
        let gpu = software();
        let mut scaler = Scaler::new(&gpu, (64, 32)).unwrap();
        let target = Nv12::planes(&gpu, (64, 32)).unwrap();
        let white = source(&gpu, (64, 32), |_, _| WHITE);
        for (texture, content) in [(None, (64, 32)), (Some(&white), (0, 32)), (Some(&white), (64, 0))] {
            scaler.draw(Some(&white), (64, 32), &target).unwrap();
            scaler.draw(texture, content, &target).unwrap();
            check(&target.read(&gpu).unwrap(), (64, 32), |_, _| BLACK_YUV);
        }
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn nothing_outside_the_content_shows() {
        let gpu = software();
        // Stretched, so that the last pixels of the frame fall between the
        // last pixel of the content and the first one past it.
        let mut scaler = Scaler::new(&gpu, (128, 64)).unwrap();
        let texture = source(&gpu, (40, 24), |x, y| if x < 16 && y < 8 { WHITE } else { RED });
        let frame = drawn(&gpu, &mut scaler, (128, 64), Some(&texture), (16, 8));
        check(&frame, (128, 64), |_, _| WHITE_YUV);
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn a_layer_is_blended_where_it_belongs_and_for_one_frame() {
        let gpu = software();
        let mut scaler = Scaler::new(&gpu, (64, 32)).unwrap();
        let texture = source(&gpu, (64, 32), |_, _| RED);
        // Solid white, nothing, and half black: each four pixels wide.
        let layer: Vec<u32> = (0..12 * 6).map(|at| [0xffff_ffff, 0, 0x8000_0000][at % 12 / 4]).collect();
        // Half of the red that the test for red alone expects.
        let dark = [16 + (63 - 16) / 2, 128 - (128 - 102) / 2, 128 + (240 - 128) / 2];
        let expected = |x: u32, y: u32| match x.wrapping_sub(20) / 4 {
            _ if !(10..16).contains(&y) => RED_YUV,
            0 => WHITE_YUV,
            2 => dark,
            _ => RED_YUV,
        };
        scaler.draw_over(Some((&layer, [0, 0, 12, 6])), (12, 6), (20, 10));
        check(&drawn(&gpu, &mut scaler, (64, 32), Some(&texture), (64, 32)), (64, 32), expected);
        // Without a call there is no layer, and with one it is still known.
        check(&drawn(&gpu, &mut scaler, (64, 32), Some(&texture), (64, 32)), (64, 32), |_, _| RED_YUV);
        scaler.draw_over(None, (12, 6), (20, 10));
        check(&drawn(&gpu, &mut scaler, (64, 32), Some(&texture), (64, 32)), (64, 32), expected);
        // Of other pixels only the part that is named gets to the layer: white
        // in the lower rows of what was nothing.
        let other: Vec<u32> = (0..12 * 6).map(|at| if (4..8).contains(&(at % 12)) && at / 12 >= 2 { 0xffff_ffff } else { 0x8000_0000 }).collect();
        scaler.draw_over(Some((&other, [4, 2, 4, 4])), (12, 6), (20, 10));
        let partly = |x: u32, y: u32| if (24..28).contains(&x) && (12..16).contains(&y) { WHITE_YUV } else { expected(x, y) };
        check(&drawn(&gpu, &mut scaler, (64, 32), Some(&texture), (64, 32)), (64, 32), partly);
        // A part that is not in the picture is an error.
        scaler.draw_over(Some((&other, [4, 2, 9, 4])), (12, 6), (20, 10));
        assert!(scaler.problem.take().is_some() && scaler.over.is_none());
        // What comes after it is a new layer, which takes all the pixels.
        scaler.draw_over(Some((&layer, [4, 2, 4, 4])), (12, 6), (20, 10));
        check(&drawn(&gpu, &mut scaler, (64, 32), Some(&texture), (64, 32)), (64, 32), expected);
        assert_eq!(scaler.problem, None);
    }

    /// Says how long the input overlay takes to get to the graphics card, with
    /// `cargo test -- --ignored`.
    #[test]
    #[ignore = "measures"]
    fn laying_a_layer_is_measured() {
        let gpu = software();
        let mut scaler = Scaler::new(&gpu, (1920, 1080)).unwrap();
        // The built-in overlay in videos of 1080, 1440 and 2160 lines.
        for size in [(440, 220), (587, 294), (880, 440)] {
            let layer = vec![0x8000_0000u32; (size.0 * size.1) as usize];
            let (whole, mouse) = ([0, 0, size.0 as usize, size.1 as usize], [size.0 as usize * 5 / 7, size.1 as usize / 3, size.0 as usize * 2 / 7, size.1 as usize * 2 / 3]);
            scaler.draw_over(Some((&layer, whole)), size, (0, 0));
            let took = [whole, mouse].map(|part| {
                let start = std::time::Instant::now();
                (0..200).for_each(|_| scaler.draw_over(Some((&layer, part)), size, (0, 0)));
                start.elapsed() / 200
            });
            eprintln!("{size:?}: {:?} a layer, {:?} for the part with the mouse's movement", took[0], took[1]);
            assert_eq!(scaler.problem, None);
        }
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn a_failed_overlay_is_tried_again_only_when_asked() {
        let gpu = software();
        let mut scaler = Scaler::new(&gpu, (64, 32)).unwrap();
        scaler.ink = Some(Err("no shader".to_string()));
        let layer = [u32::MAX; 4];
        for _ in 0..2 {
            scaler.draw_over(Some((&layer.to_vec(), [0, 0, 2, 2])), (2, 2), (0, 0));
            assert_eq!((scaler.problem.as_deref(), scaler.over), (Some("no shader"), None));
        }
        scaler.forget_failure();
        scaler.draw_over(Some((&layer.to_vec(), [0, 0, 2, 2])), (2, 2), (0, 0));
        assert_eq!((scaler.problem.as_deref(), scaler.over), (None, Some((0, 0))));
        // Too few pixels are an error and not the end of the recording.
        scaler.draw_over(Some((&layer.to_vec(), [0, 0, 4, 4])), (4, 4), (0, 0));
        assert!(scaler.problem.is_some() && scaler.over.is_none());
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn a_frame_without_an_overlay_prepares_nothing_for_it() {
        let gpu = software();
        let mut scaler = Scaler::new(&gpu, (64, 32)).unwrap();
        let texture = source(&gpu, (64, 32), |_, _| RED);
        drawn(&gpu, &mut scaler, (64, 32), Some(&texture), (64, 32));
        assert!(scaler.ink.is_none() && scaler.layer.is_none());
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn a_video_texture_takes_both_planes() {
        let gpu = software();
        let (width, height) = (64u32, 32u32);
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let (mut texture, mut staging) = (None, None);
        // SAFETY: the description and the out pointer are valid.
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.unwrap();
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        // SAFETY: as above.
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut staging)) }.unwrap();
        let (texture, staging) = (texture.unwrap(), staging.unwrap());

        let target = Nv12::from_texture(&gpu, texture.clone(), (32, 32)).unwrap();
        assert!(target.read(&gpu).is_err());
        let red = source(&gpu, (32, 32), |_, _| RED);
        Scaler::new(&gpu, (width, height)).unwrap().draw(Some(&red), (32, 32), &target).unwrap();

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures have one description and one device; a staging
        // texture made for reading can be mapped.
        unsafe {
            gpu.context.CopyResource(&staging, &texture);
            gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
        }
        let pitch = mapped.RowPitch as usize;
        // SAFETY: a mapped NV12 texture is `height` rows of luma and then half
        // as many of chroma, each `RowPitch` long.
        let bytes = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * height as usize * 3 / 2) };
        let tight = |rows: &[u8]| rows.chunks(pitch).flat_map(|row| &row[..width as usize]).copied().collect::<Vec<u8>>();
        let frame = (tight(&bytes[..pitch * height as usize]), tight(&bytes[pitch * height as usize..]));
        // SAFETY: mapped above, and `bytes` is not used past here.
        unsafe { gpu.context.Unmap(&staging, 0) };
        check(&frame, (width, height), |x, _| if (16..48).contains(&x) { RED_YUV } else { BLACK_YUV });
    }
}
