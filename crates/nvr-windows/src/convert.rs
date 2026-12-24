//! Scales pictures and turns them into NV12 with the video converter of Intel's
//! graphics. It is a part of its own: the shaders of the scaler do the same, but
//! on the units that draw the game.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_RATIONAL,
};
use windows::core::{Interface, Result};

/// A place in a picture: left, top, width and height.
pub type Place = (u32, u32, u32, u32);

pub struct Converter {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    /// Made for sources of this size, and for frames of the size in `new`.
    made: Option<((u32, u32), ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor)>,
    size: (u32, u32),
}

fn rect((x, y, width, height): Place) -> RECT {
    RECT { left: x as i32, top: y as i32, right: (x + width) as i32, bottom: (y + height) as i32 }
}

impl Converter {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, size: (u32, u32)) -> Result<Self> {
        Ok(Self { device: device.cast()?, context: context.cast()?, made: None, size })
    }

    /// Draws the part `content` of `source`, a texture of `whole` pixels, at
    /// `place` in the frame `target`. The rest of the frame gets black.
    pub fn convert(&mut self, source: &ID3D11Texture2D, whole: (u32, u32), content: (u32, u32), place: Place, target: &ID3D11Texture2D) -> Result<()> {
        if self.made.as_ref().is_none_or(|(size, ..)| *size != whole) {
            self.made = Some(self.make(whole)?);
        }
        let Some((_, kinds, processor)) = &self.made else { return Ok(()) };
        let (mut input, mut output) = (None, None);
        // SAFETY: the textures belong to this device, the descriptions say
        // that they are plain ones, and every out pointer is valid. The view in
        // `stream` is given back after the only call that reads it.
        unsafe {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            self.device.CreateVideoProcessorInputView(source, kinds, &desc, Some(&mut input))?;
            let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
            self.device.CreateVideoProcessorOutputView(target, kinds, &desc, Some(&mut output))?;
            self.context.VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&rect((0, 0, content.0, content.1))));
            self.context.VideoProcessorSetStreamDestRect(processor, 0, true, Some(&rect(place)));
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(input), ..Default::default() };
            let done = self.context.VideoProcessorBlt(processor, output.as_ref(), 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            done
        }
    }

    fn make(&self, whole: (u32, u32)) -> Result<((u32, u32), ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor)> {
        // The rate is only a hint.
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: whole.0,
            InputHeight: whole.1,
            OutputFrameRate: rate,
            OutputWidth: self.size.0,
            OutputHeight: self.size.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let black = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } } };
        // SAFETY: the descriptions are complete, and the settings are for a
        // processor that was just made.
        unsafe {
            let kinds = self.device.CreateVideoProcessorEnumerator(&desc)?;
            let processor = self.device.CreateVideoProcessor(&kinds, 0)?;
            let context = &self.context;
            context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            // No sharpening and the like.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            context.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            context.VideoProcessorSetOutputBackgroundColor(&processor, false, &black);
            context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&rect((0, 0, self.size.0, self.size.1))));
            Ok((whole, kinds, processor))
        }
    }
}
