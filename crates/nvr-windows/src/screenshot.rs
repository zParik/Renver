//! Copies the captured picture out of the graphics card, for a screenshot.

use nvr_core::png::{Order, Picture};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

use crate::gpu::{Exclusive, Gpu};

/// A picture on its way out of the graphics card.
pub struct Reading {
    gpu: Gpu,
    copy: ID3D11Texture2D,
    size: (u32, u32),
}

impl Reading {
    /// Starts to copy the part of `texture` with this `size` in its top left
    /// corner, and does not wait for it. The texture holds blue first.
    pub fn start(gpu: &Gpu, texture: &ID3D11Texture2D, size: (u32, u32)) -> Result<Self, String> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the texture is alive and the description writable.
        unsafe { texture.GetDesc(&mut desc) };
        let size = (size.0.min(desc.Width), size.1.min(desc.Height));
        if size.0 == 0 || size.1 == 0 {
            return Err("the picture is empty".to_string());
        }
        (desc.Width, desc.Height, desc.MipLevels, desc.ArraySize) = (size.0, size.1, 1, 1);
        (desc.Usage, desc.BindFlags, desc.CPUAccessFlags, desc.MiscFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
        let mut copy = None;
        // SAFETY: the description and the out pointer are valid.
        let made = unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut copy)) };
        let copy = made.and_then(|()| copy.ok_or(E_FAIL.into())).map_err(failed)?;
        let part = D3D11_BOX { left: 0, top: 0, front: 0, right: size.0, bottom: size.1, back: 1 };
        let _exclusive = Exclusive::new(&gpu.context)?;
        // SAFETY: both textures belong to this device and have the same format,
        // and the part is inside both. Without the flush the card may not start.
        unsafe {
            gpu.context.CopySubresourceRegion(&copy, 0, 0, 0, 0, texture, 0, Some(&part));
            gpu.context.Flush();
        }
        Ok(Self { gpu: gpu.clone(), copy, size })
    }

    /// The picture, once the card has copied it. Does not wait for that.
    pub fn done(&self) -> Option<Result<Picture, String>> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: a staging texture made for reading can be mapped.
        let result = unsafe { self.gpu.context.Map(&self.copy, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut mapped)) };
        match result {
            Err(error) if error.code() == DXGI_ERROR_WAS_STILL_DRAWING => return None,
            Err(error) => return Some(Err(failed(error))),
            Ok(()) => {}
        }
        let (width, height, stride) = (self.size.0 as usize, self.size.1 as usize, mapped.RowPitch as usize);
        // SAFETY: the mapping holds `height` rows, `stride` apart, of which the
        // last one may end with its pixels. They are copied before the unmap.
        let pixels = unsafe {
            let pixels = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), stride * (height - 1) + width * 4).to_vec();
            self.gpu.context.Unmap(&self.copy, 0);
            pixels
        };
        Some(Ok(Picture { width, height, stride, order: Order::Bgra, pixels }))
    }
}

fn failed(error: windows::core::Error) -> String {
    format!("the graphics card did not hand out the picture: {error}")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_USAGE_DEFAULT};
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

    use super::*;
    use crate::gpu::Kind;

    #[test]
    fn the_part_with_the_picture_comes_out_of_the_card() {
        let gpu = Gpu::create(Some(Kind::Software)).unwrap();
        let (width, height) = (70u32, 40u32);
        let pixels: Vec<u8> = (0..height).flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 200, 0])).collect();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: width * 4, SysMemSlicePitch: 0 };
        let mut texture = None;
        // SAFETY: the data covers the whole texture.
        unsafe { gpu.device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.unwrap();
        let texture = texture.unwrap();
        for (asked, size) in [((61, 33), (61, 33)), ((500, 500), (70, 40))] {
            let reading = Reading::start(&gpu, &texture, asked).unwrap();
            let picture = loop {
                match reading.done() {
                    Some(picture) => break picture.unwrap(),
                    None => std::thread::sleep(Duration::from_millis(1)),
                }
            };
            assert_eq!((picture.width, picture.height, picture.order), (size.0, size.1, Order::Bgra));
            let right = (0..size.1).all(|y| (0..size.0).all(|x| picture.pixels[y * picture.stride + x * 4..][..3] == [x as u8, y as u8, 200]));
            assert!(right, "{size:?}");
            assert!(nvr_core::png::encode(&picture).is_ok());
        }
        assert!(Reading::start(&gpu, &texture, (0, 5)).is_err());
    }
}
