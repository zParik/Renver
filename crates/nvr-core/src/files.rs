//! Names for new clips, and room for them.

use std::path::{Path, PathBuf};

/// Bytes the user can still write to the drive that `dir` is on. `None` if the
/// system does not say.
#[cfg(not(windows))]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let dir = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path ends with a zero, and `stat` is only read once filled.
    let stat = unsafe {
        if libc::statvfs(dir.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    let mut free = 0;
    // SAFETY: the number outlives the call.
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&windows_core::HSTRING::from(dir), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// `stem.kind` in `dir`, or with a number after `stem` when that is taken.
pub fn free_path(dir: &Path, stem: &str, kind: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.{kind}"));
    let mut copy = 2;
    while path.exists() {
        path = dir.join(format!("{stem}_{copy}.{kind}"));
        copy += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_free_space_of_a_folder_is_known_and_of_a_missing_one_not() {
        assert!(free_space(&std::env::temp_dir()).is_some());
        assert_eq!(free_space(&std::env::temp_dir().join("renver-no-such-folder")), None);
    }
}
