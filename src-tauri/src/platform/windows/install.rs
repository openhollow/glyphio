//! The real [`Installation`] (Windows). The installer puts the app where it belongs, so there
//! is no bundle to move, and the move is refused.

use std::path::Path;
use std::process::{Command, Stdio};

use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
use windows::Win32::System::SystemServices::FILE_READ_ONLY_VOLUME;

use super::{autostart, wide};
use crate::platform::unsupported::unsupported;
use crate::platform::{BrowserFamily, BrowserFolder};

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

    fn start_in_background(&self, program: &Path) -> anyhow::Result<()> {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x8;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        let start = |flags| {
            Command::new(program)
                .arg(autostart::AT_LOGIN_ARGUMENT)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(flags)
                .spawn()
        };
        // Browsers may end everything in their job with the connection, so leave it if allowed.
        start(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(DETACHED_PROCESS))?;
        Ok(())
    }

    fn browser_folders(&self) -> Vec<BrowserFolder> {
        match (dirs::data_local_dir(), dirs::data_dir()) {
            (Some(local), Some(roaming)) => folders_in(&local, &roaming),
            _ => Vec::new(),
        }
    }

    /// Browsers on Windows find manifests through the registry, wherever the file is.
    fn announce(&self, browser: &BrowserFolder, manifest: Option<&Path>) -> anyhow::Result<()> {
        let Some(vendor) = REGISTRY.iter().find(|(name, _)| *name == browser.name).map(|(_, key)| *key) else {
            return Ok(());
        };
        let key = format!(r"Software\{vendor}\NativeMessagingHosts\{}", crate::extension::NATIVE_NAME);
        match manifest {
            Some(path) => autostart::set_text(&key, "", &path.to_string_lossy()),
            None => autostart::delete(&key, ""),
        }
        .map_err(anyhow::Error::msg)
    }
}

/// Where each browser looks. The rest of the Chromium family reads Chrome's key.
const REGISTRY: [(&str, &str); 7] = [
    ("Google Chrome", r"Google\Chrome"),
    ("Chromium", "Chromium"),
    ("Microsoft Edge", r"Microsoft\Edge"),
    ("Brave", r"BraveSoftware\Brave-Browser"),
    ("Vivaldi", "Vivaldi"),
    ("Opera", r"Google\Chrome"),
    ("Firefox", "Mozilla"),
];

fn folders_in(local: &Path, roaming: &Path) -> Vec<BrowserFolder> {
    // The files themselves are ours to place, one folder per browser.
    let ours = local.join("Glyphio").join("browsers");
    let browser = |name: &'static str, family, profile| BrowserFolder { name, family, profile, manifests: ours.join(name) };
    vec![
        browser("Google Chrome", BrowserFamily::Chromium, local.join(r"Google\Chrome\User Data")),
        browser("Chromium", BrowserFamily::Chromium, local.join(r"Chromium\User Data")),
        browser("Microsoft Edge", BrowserFamily::Chromium, local.join(r"Microsoft\Edge\User Data")),
        browser("Brave", BrowserFamily::Chromium, local.join(r"BraveSoftware\Brave-Browser\User Data")),
        browser("Vivaldi", BrowserFamily::Chromium, local.join(r"Vivaldi\User Data")),
        browser("Opera", BrowserFamily::Chromium, roaming.join(r"Opera Software\Opera Stable")),
        browser("Firefox", BrowserFamily::Firefox, roaming.join(r"Mozilla\Firefox")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Installation;

    #[test]
    fn every_browser_has_a_place_in_the_registry() {
        for b in folders_in(Path::new("L"), Path::new("R")) {
            assert!(REGISTRY.iter().any(|(name, _)| *name == b.name), "{}", b.name);
        }
    }

    #[test]
    fn a_temp_dir_is_writable_and_not_read_only() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Os.dir_writable(dir.path()));
        assert!(!Os.read_only(dir.path()));
        assert!(!Os.dir_writable(&dir.path().join("missing")));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
