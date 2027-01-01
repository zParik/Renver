//! Brings the video of libmpv into the window: a texture that Slint shows.

use std::num::NonZeroU32;

use glow::HasContext;
use slint::{BorrowedOpenGLTextureBuilder, Image};

use crate::mpv::Picture;

pub struct Screen {
    gl: glow::Context,
    picture: Picture,
    target: Option<Target>,
    /// A picture came and is not drawn yet.
    waiting: bool,
}

struct Target {
    fbo: glow::Framebuffer,
    texture: glow::Texture,
    size: (u32, u32),
}

impl Screen {
    pub fn new(gl: glow::Context, picture: Picture) -> Self {
        Self { gl, picture, target: None, waiting: false }
    }

    /// Draws the newest picture in this size. Gives an image only when it is
    /// not the same texture as before.
    pub fn draw(&mut self, size: (u32, u32)) -> Result<Option<Image>, String> {
        self.waiting |= self.picture.is_new();
        if size.0 == 0 || size.1 == 0 {
            return Ok(None);
        }
        let resized = self.target.as_ref().is_none_or(|target| target.size != size);
        if !self.waiting && !resized {
            return Ok(None);
        }
        #[cfg(feature = "drive")]
        if self.waiting {
            crate::pace::picture();
        }
        self.waiting = false;
        let gl = &self.gl;
        // SAFETY: Slint calls this with its context being the current one, and
        // everything that is changed here is put back.
        unsafe {
            let texture = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            let fbo = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let array = gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING);
            let buffer = gl.get_parameter_buffer(glow::ARRAY_BUFFER_BINDING);
            let program = gl.get_parameter_program(glow::CURRENT_PROGRAM);
            let unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
            let align = gl.get_parameter_i32(glow::UNPACK_ALIGNMENT);
            let mut view = [0; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut view);
            if resized {
                if let Some(old) = self.target.take() {
                    old.free(gl);
                }
                self.target = Some(Target::new(gl, size)?);
            }
            let target = self.target.as_ref().expect("made above");
            let drawn = self.picture.draw(target.fbo.0.get(), size.0, size.1);
            gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            gl.bind_vertex_array(array);
            gl.bind_buffer(glow::ARRAY_BUFFER, buffer);
            gl.use_program(program);
            gl.active_texture(unit as u32);
            gl.bind_texture(glow::TEXTURE_2D, texture);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, align);
            gl.viewport(view[0], view[1], view[2], view[3]);
            drawn?;
        }
        Ok(resized.then(|| self.image()).flatten())
    }

    fn image(&self) -> Option<Image> {
        let target = self.target.as_ref()?;
        let id: NonZeroU32 = target.texture.0;
        // SAFETY: the texture lives until the next image takes its place.
        Some(unsafe { BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(id, target.size.into()) }.build())
    }
}

impl Target {
    unsafe fn new(gl: &glow::Context, size: (u32, u32)) -> Result<Self, String> {
        // SAFETY: the caller has the context.
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for (key, value) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, key, value as i32);
            }
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size.0 as i32, size.1 as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            let fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return Err("the graphics card gives no picture to draw on".into());
            }
            Ok(Self { fbo, texture, size })
        }
    }

    unsafe fn free(self, gl: &glow::Context) {
        // SAFETY: the caller has the context.
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.texture);
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Some(target) = self.target.take() {
            // SAFETY: Slint drops this in its teardown, with the context.
            unsafe { target.free(&self.gl) }
        }
    }
}
