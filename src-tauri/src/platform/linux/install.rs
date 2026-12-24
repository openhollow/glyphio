//! The real [`Installation`] (Linux). There is no app bundle to move: an AppImage, a package or
//! an unpacked portable folder each stays where the user put it, so the move is refused.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::platform::unsupported::unsupported;
use crate::platform::{BrowserFamily, BrowserFolder};

pub struct Os;

impl crate::platform::Installation for Os {
    fn read_only(&self, path: &Path) -> bool {
        let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c` is a valid NUL-terminated path and `fs` is a properly sized out-param.
        let mut fs: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut fs) } != 0 {
            return false;
        }
        (fs.f_flag & libc::ST_RDONLY) != 0
    }

    fn dir_writable(&self, dir: &Path) -> bool {
        let Ok(c) = CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c` is a valid NUL-terminated path.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }

    /// Only an AppImage is one file the user owns; the rest belongs to the package manager.
    fn self_updates(&self) -> bool {
        super::appimage().is_some()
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

    /// The AppImage itself, not the mount it runs from.
    fn program(&self) -> Option<PathBuf> {
        super::appimage().or_else(|| std::env::current_exe().ok())
    }

    fn start_in_background(&self, program: &Path) -> anyhow::Result<()> {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        // In a group of its own and off the browser's pipes, or it would end with the browser.
        Command::new(program)
            .arg(super::autostart::AT_LOGIN_ARGUMENT)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        Ok(())
    }

    fn browser_folders(&self) -> Vec<BrowserFolder> {
        match (dirs::config_dir(), dirs::home_dir()) {
            (Some(config), Some(home)) => folders_in(&config, &home),
            _ => Vec::new(),
        }
    }
}

/// Each browser's documented per-user folder. Browsers installed as a Snap or Flatpak are not
/// here: their sandbox does not let them start another program.
fn folders_in(config: &Path, home: &Path) -> Vec<BrowserFolder> {
    const CHROMIUM: [(&str, &str); 9] = [
        ("Google Chrome", "google-chrome"),
        ("Google Chrome Beta", "google-chrome-beta"),
        ("Google Chrome Dev", "google-chrome-unstable"),
        ("Chromium", "chromium"),
        ("Microsoft Edge", "microsoft-edge"),
        ("Brave", "BraveSoftware/Brave-Browser"),
        ("Vivaldi", "vivaldi"),
        ("Opera", "opera"),
        ("Opera GX", "opera-gx"),
    ];
    let mut out: Vec<BrowserFolder> = CHROMIUM
        .iter()
        .map(|&(name, folder)| BrowserFolder {
            name,
            family: BrowserFamily::Chromium,
            profile: config.join(folder),
            manifests: config.join(folder).join("NativeMessagingHosts"),
        })
        .collect();
    // Newer Firefox keeps new profiles under the config folder, but still looks for manifests in
    // the old place.
    let old = home.join(".mozilla/firefox");
    out.push(BrowserFolder {
        name: "Firefox",
        family: BrowserFamily::Firefox,
        profile: if old.is_dir() { old } else { config.join("mozilla/firefox") },
        manifests: home.join(".mozilla/native-messaging-hosts"),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Installation;

    #[test]
    fn firefox_is_found_in_its_old_and_new_folder() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config");
        let firefox = || folders_in(&config, home.path()).pop().unwrap();
        assert_eq!(firefox().profile, config.join("mozilla/firefox"));
        assert_eq!(firefox().manifests, home.path().join(".mozilla/native-messaging-hosts"));
        std::fs::create_dir_all(home.path().join(".mozilla/firefox")).unwrap();
        assert_eq!(firefox().profile, home.path().join(".mozilla/firefox"));
    }

    #[test]
    fn a_temp_dir_is_writable_and_not_read_only() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Os.dir_writable(dir.path()));
        assert!(!Os.read_only(dir.path()));
        assert!(!Os.dir_writable(&dir.path().join("missing")));
    }
}
