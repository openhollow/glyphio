//! The real [`Installation`] (Windows). The installer puts the app where it belongs, so there
//! is no bundle to move, and the move is refused.

use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
use windows::Win32::System::SystemServices::FILE_READ_ONLY_VOLUME;

use super::wide;
use crate::platform::unsupported::unsupported;

pub struct Os;

impl crate::platform::Installation for Os {
    fn read_only(&self, path: &Path) -> bool {
        let path = wide(&path.to_string_lossy());
        let mut volume = [0u16; 512];
        let mut flags = 0u32;
        // SAFETY: NUL-terminated strings and out-params that outlive both calls.
        unsafe {
            GetVolumePathNameW(PCWSTR(path.as_ptr()), &mut volume).is_ok()
                && GetVolumeInformationW(PCWSTR(volume.as_ptr()), None, None, None, Some(&mut flags), None).is_ok()
                && flags & FILE_READ_ONLY_VOLUME != 0
        }
    }

    /// Asked by trying: access lists, not a mode bit, decide it.
    fn dir_writable(&self, dir: &Path) -> bool {
        let probe = dir.join(format!(".glyphio-{}", uuid::Uuid::new_v4()));
        let made = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).is_ok();
        if made {
            let _ = std::fs::remove_file(&probe);
        }
        made
    }

    /// Only what the installer put there can be replaced by it: a portable folder has no
    /// uninstaller beside the app.
    fn self_updates(&self) -> bool {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("uninstall.exe").exists()))
            .unwrap_or(false)
    }

    fn bundle_identifier(&self, _: &Path) -> Option<String> {
        None
    }

    fn copy_bundle(&self, _: &Path, _: &Path) -> anyhow::Result<()> {
        Err(unsupported("Moving the app"))
    }

    fn open_bundle(&self, _: &Path) -> anyhow::Result<()> {
        Err(unsupported("Opening another copy of the app"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Installation;

    #[test]
    fn a_temp_dir_is_writable_and_not_read_only() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Os.dir_writable(dir.path()));
        assert!(!Os.read_only(dir.path()));
        assert!(!Os.dir_writable(&dir.path().join("missing")));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
