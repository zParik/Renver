//! What is known about a graphics card before anything runs on it.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// A graphics card, by its node in `/dev/dri`.
pub struct Card {
    /// Its folder in `/sys`. Empty for something else than a card.
    device: PathBuf,
    /// The driver of the kernel, such as `nvidia`, `amdgpu` or `i915`.
    driver: Option<String>,
}

impl Card {
    /// `node` is a path such as `/dev/dri/card1`.
    pub fn new(node: &str) -> Self {
        let name = Path::new(node).file_name().unwrap_or_default();
        let device = Path::new("/sys/class/drm").join(name).join("device");
        let driver = std::fs::read_link(device.join("driver")).ok().and_then(|driver| Some(driver.file_name()?.to_string_lossy().into_owned()));
        Self { device, driver }
    }

    /// True for NVIDIA's own driver, and for a card nothing is known about.
    pub fn uses_nvenc(&self) -> bool {
        self.driver.as_deref().is_none_or(|driver| driver == "nvidia")
    }

    pub fn is_intel(&self) -> bool {
        matches!(self.driver.as_deref(), Some("i915" | "xe"))
    }

    /// The node that programs without special rights can work with.
    pub fn render_node(&self) -> Option<PathBuf> {
        let nodes = std::fs::read_dir(self.device.join("drm")).ok()?.flatten().map(|entry| entry.file_name());
        nodes.into_iter().find(|name| name.to_string_lossy().starts_with("renderD")).map(|name| Path::new("/dev/dri").join(name))
    }

    /// True for graphics that are a part of the processor. They share its
    /// memory and its power with the game.
    pub fn is_integrated(&self) -> bool {
        match self.driver.as_deref() {
            // Intel's always have this address, and its cards never do.
            Some("i915" | "xe") => std::fs::canonicalize(&self.device).is_ok_and(|path| path.ends_with("0000:00:02.0")),
            Some("amdgpu") => self.render_node().and_then(|node| File::options().read(true).write(true).open(node).ok()).is_some_and(|node| amd_is_integrated(&node)),
            _ => false,
        }
    }
}

/// Asks the driver `amdgpu` about the card behind `node`.
fn amd_is_integrated(node: &File) -> bool {
    // From `amdgpu_drm.h`: the request, the question for the card's
    // properties, where its flags are in the answer, and the flag for one that
    // is a part of the processor.
    const DRM_IOCTL_AMDGPU_INFO: libc::c_ulong = 0x4020_6445;
    const AMDGPU_INFO_DEV_INFO: u32 = 0x16;
    const FLAGS: usize = 136;
    const AMDGPU_IDS_FLAGS_FUSION: u64 = 1;
    #[repr(C)]
    struct Request {
        answer: u64,
        size: u32,
        query: u32,
        rest: [u32; 4],
    }
    let mut answer = [0u64; FLAGS / 8 + 1];
    let mut request = Request { answer: answer.as_mut_ptr() as u64, size: size_of_val(&answer) as u32, query: AMDGPU_INFO_DEV_INFO, rest: [0; 4] };
    // SAFETY: the driver writes at most `size` bytes to `answer`, which is that
    // large and outlives the call.
    unsafe { libc::ioctl(node.as_raw_fd(), DRM_IOCTL_AMDGPU_INFO as _, &mut request) == 0 && answer[FLAGS / 8] & AMDGPU_IDS_FLAGS_FUSION != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_card_is_taken_for_one_of_nvidia() {
        let card = Card::new("/dev/dri/card99");
        assert!(card.uses_nvenc() && !card.is_intel() && !card.is_integrated());
        assert_eq!(card.render_node(), None);
    }
}
