//! Telling browsers that the extension may talk to this app: one small JSON file in each
//! browser's own folder. Written only when the user presses Connect browsers, never at install or
//! launch, and removed again by Disconnect.

use std::path::Path;

use anyhow::Context;
use serde::Serialize;
use tauri::{AppHandle, Manager};

use super::{CHROMIUM_IDS, FIREFOX_ID, NATIVE_NAME};
use crate::install::Location;
use crate::platform::{BrowserFamily, BrowserFolder};
use crate::AppState;

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStatus {
    name: String,
    /// The browser has been told about this copy of the app.
    connected: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionStatus {
    browsers: Vec<BrowserStatus>,
    /// Extensions talking to the app right now.
    live: usize,
}

fn file(b: &BrowserFolder) -> std::path::PathBuf {
    b.manifests.join(format!("{NATIVE_NAME}.json"))
}

/// How Chromium names each copy of the extension, here and when it starts the relay.
pub fn chromium_origins() -> Vec<String> {
    CHROMIUM_IDS.iter().map(|id| format!("chrome-extension://{id}/")).collect()
}

fn manifest(family: BrowserFamily, exe: &Path) -> serde_json::Value {
    let mut m = serde_json::json!({
        "name": NATIVE_NAME,
        "description": "Passes page captures from the Glyphio extension to the Glyphio app",
        "path": exe,
        "type": "stdio",
    });
    match family {
        BrowserFamily::Chromium => m["allowed_origins"] = serde_json::json!(chromium_origins()),
        BrowserFamily::Firefox => m["allowed_extensions"] = serde_json::json!([FIREFOX_ID]),
    }
    m
}

fn program() -> Result<std::path::PathBuf, String> {
    crate::platform::current().install.program().ok_or_else(|| "This copy of Glyphio can't be started from where it is.".into())
}

fn installed(all: Vec<BrowserFolder>) -> Vec<BrowserFolder> {
    all.into_iter().filter(|b| b.profile.is_dir()).collect()
}

/// What a browser has been told, if anything.
fn told(b: &BrowserFolder) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(file(b)).ok()?).ok()
}

/// The executable a browser's manifest points at, if it has one.
fn target(b: &BrowserFolder) -> Option<std::path::PathBuf> {
    told(b)?["path"].as_str().map(Into::into)
}

/// Connected once, but to where the app was before or without an extension ID added since.
fn outdated(b: &BrowserFolder, exe: &Path) -> bool {
    told(b).is_some_and(|m| m != manifest(b.family, exe))
}

fn write(b: &BrowserFolder, exe: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(&b.manifests)?;
    std::fs::write(file(b), serde_json::to_vec_pretty(&manifest(b.family, exe))?)
        .map_err(anyhow::Error::from)
        .and_then(|()| crate::platform::current().install.announce(b, Some(&file(b))))
        .with_context(|| format!("could not connect {}", b.name))
}

fn status_of(all: Vec<BrowserFolder>, exe: &Path) -> Vec<BrowserStatus> {
    installed(all)
        .iter()
        .map(|b| BrowserStatus { name: b.name.into(), connected: target(b).as_deref() == Some(exe) })
        .collect()
}

/// After an update moved the app or gave the extension another ID, tell the browsers already
/// connected. Only an installed copy does this: a development build must not take the connection over.
pub fn follow_app(app: &AppHandle) {
    let place = crate::install::current(app).location;
    let installed = matches!(place, Location::Applications | Location::UserApplications)
        || (place == Location::Elsewhere && crate::platform::current().install.self_updates());
    if !installed {
        return;
    }
    let Some(exe) = crate::platform::current().install.program() else { return };
    for b in crate::platform::current().install.browser_folders() {
        if outdated(&b, &exe) {
            if let Err(e) = write(&b, &exe) {
                log::warn!("browser connection not updated: {e:#}");
            }
        }
    }
}

#[tauri::command]
pub fn extension_status(app: AppHandle) -> Result<ExtensionStatus, String> {
    let exe = program()?;
    Ok(ExtensionStatus {
        browsers: status_of(crate::platform::current().install.browser_folders(), &exe),
        live: app.state::<AppState>().extension.live(),
    })
}

#[tauri::command]
pub fn extension_connect(app: AppHandle) -> Result<ExtensionStatus, String> {
    if crate::install::offers_move(crate::install::current(&app).location) {
        return Err("Move Glyphio to the Applications folder first, so browsers can find it.".into());
    }
    let exe = program()?;
    let browsers = installed(crate::platform::current().install.browser_folders());
    if browsers.is_empty() {
        return Err("No supported browser was found on this computer.".into());
    }
    for b in &browsers {
        write(b, &exe).map_err(|e| format!("{e:#}"))?;
    }
    extension_status(app)
}

#[tauri::command]
pub fn extension_disconnect(app: AppHandle) -> Result<ExtensionStatus, String> {
    let install = &crate::platform::current().install;
    for b in install.browser_folders() {
        install.announce(&b, None).map_err(|e| format!("{}: {e:#}", b.name))?;
        match std::fs::remove_file(file(&b)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", b.name)),
            _ => {}
        }
    }
    extension_status(app)
}

/// Show the extension's folder, to load it into a browser.
#[tauri::command]
pub fn extension_reveal(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    // Beside the executable in a portable folder, which has no resource folder of its own.
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf()));
    let dir = [app.path().resource_dir().ok(), beside]
        .into_iter()
        .flatten()
        .map(|d| d.join("extension"))
        .find(|d| d.join("manifest.json").is_file())
        .ok_or("This copy of Glyphio was built without the extension.")?;
    app.opener().reveal_item_in_dir(dir).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(root: &Path, name: &'static str, family: BrowserFamily) -> BrowserFolder {
        BrowserFolder { name, family, profile: root.join(name), manifests: root.join(name).join("apps") }
    }

    #[test]
    fn a_browser_is_connected_once_its_manifest_names_this_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (exe, other) = (Path::new("/Applications/Glyphio.app/x"), Path::new("/old/x"));
        let here = browser(dir.path(), "Here", BrowserFamily::Chromium);
        std::fs::create_dir(&here.profile).unwrap();
        let all = || vec![here.clone(), browser(dir.path(), "Missing", BrowserFamily::Firefox)];
        let status = |connected| vec![BrowserStatus { name: "Here".into(), connected }];

        assert_eq!(status_of(all(), exe), status(false));
        write(&here, other).unwrap();
        assert_eq!(status_of(all(), exe), status(false));
        write(&here, exe).unwrap();
        assert_eq!(status_of(all(), exe), status(true));
    }

    #[test]
    fn a_connection_is_outdated_when_the_app_moved_or_the_extension_gained_an_id() {
        let dir = tempfile::tempdir().unwrap();
        let exe = Path::new("/Applications/Glyphio.app/x");
        let b = browser(dir.path(), "Here", BrowserFamily::Chromium);
        assert!(!outdated(&b, exe), "never connected, so left alone");
        write(&b, exe).unwrap();
        assert!(!outdated(&b, exe));
        assert!(outdated(&b, Path::new("/elsewhere/x")));
        let mut m = told(&b).unwrap();
        m["allowed_origins"] = serde_json::json!(["chrome-extension://older/"]);
        std::fs::write(file(&b), m.to_string()).unwrap();
        assert!(outdated(&b, exe));
    }

    #[test]
    fn each_family_is_told_about_our_extension_only_in_its_own_words() {
        let c = manifest(BrowserFamily::Chromium, Path::new("/x"));
        assert_eq!(c["allowed_origins"], serde_json::json!(chromium_origins()));
        assert!(c.get("allowed_extensions").is_none());
        let f = manifest(BrowserFamily::Firefox, Path::new("/x"));
        assert_eq!(f["allowed_extensions"][0], FIREFOX_ID);
        assert!(f.get("allowed_origins").is_none());
    }
}
