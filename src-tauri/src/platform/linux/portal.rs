//! The desktop's screenshot portal (`org.freedesktop.portal.Screenshot`). On Wayland it is the
//! only way to see the screen at all; everywhere it is the region picker, because the desktop
//! draws its own selection UI (GNOME's screenshot tool, KDE's Spectacle) and hands back the
//! picked area as an image file.

use anyhow::{anyhow, Context};
use ashpd::desktop::screenshot::Screenshot;
use ashpd::desktop::ResponseError;
use image::RgbaImage;

/// Ask the portal for a screenshot. `interactive` shows the desktop's picker, so the image is
/// the area the user chose; otherwise it is the whole desktop, taken without asking (the
/// portal may still ask once for permission). A cancelled picker is [`crate::capture::Cancelled`].
pub fn screenshot(interactive: bool) -> anyhow::Result<RgbaImage> {
    let uri = tauri::async_runtime::block_on(async move {
        let request = Screenshot::request().interactive(interactive).modal(true).send().await?;
        request.response().map(|r| r.uri().clone())
    })
    .map_err(|e| match e {
        ashpd::Error::Response(ResponseError::Cancelled) => anyhow::Error::new(crate::capture::Cancelled),
        ashpd::Error::Portal(_) | ashpd::Error::Zbus(_) => {
            anyhow!("the desktop has no screenshot service (xdg-desktop-portal): {e}")
        }
        other => anyhow!("the screenshot portal failed: {other}"),
    })?;
    let path = uri.to_file_path().map_err(|()| anyhow!("the portal returned a non-file URI"))?;
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    // The portal leaves the file in the user's Pictures folder on some desktops; it was ours to
    // take, so it is not left behind as a stray copy.
    let _ = std::fs::remove_file(&path);
    Ok(image::load_from_memory(&bytes).context("decoding the portal's screenshot")?.to_rgba8())
}
