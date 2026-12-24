//! The desktop's screenshot portal (`org.freedesktop.portal.Screenshot`). On Wayland it is the
//! only way to see the screen at all; everywhere it is the region picker, because the desktop
//! draws its own selection UI (GNOME's screenshot tool, KDE's Spectacle) and hands back the
//! picked area as an image file.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{anyhow, Context};
use ashpd::desktop::screenshot::Screenshot;
use ashpd::desktop::ResponseError;
use ashpd::zbus;
use futures_util::StreamExt;
use image::RgbaImage;
use tokio::sync::OnceCell;

use super::entry;

const SERVICE: &str = "org.freedesktop.portal.Desktop";

/// The installed package's desktop entry (`Glyphio.desktop`), which is how portals know an app.
const APP_ID: &str = "Glyphio";

/// Tell the portal which app this is, once and before anything else is asked of it: it keeps the
/// first answer. Otherwise it goes by how the process was started, and a copy started at login is
/// nobody, which GNOME gives no shortcuts and Plasma asks about them again each time. Portals
/// before 1.19 have no such call.
pub async fn introduce() {
    static DONE: OnceCell<()> = OnceCell::const_new();
    DONE.get_or_init(|| async {
        entry::ensure(APP_ID);
        // Every ashpd proxy shares one connection, and the introduction counts for that one. Not
        // `ashpd::register_host_app`, which insists on a dotted name.
        let registered = async {
            let any = ashpd::desktop::settings::Settings::new().await?;
            let options = std::collections::HashMap::<&str, zbus::zvariant::Value>::new();
            any.connection()
                .call_method(
                    Some(SERVICE),
                    "/org/freedesktop/portal/desktop",
                    Some("org.freedesktop.host.portal.Registry"),
                    "Register",
                    &(APP_ID, options),
                )
                .await?;
            ashpd::Result::Ok(())
        };
        if let Err(e) = registered.await {
            log::info!("the portal did not take the app's name: {e}");
        }
    })
    .await;
}

/// Ask the portal for a screenshot. `interactive` shows the desktop's picker, so the image is
/// the area the user chose; otherwise it is the whole desktop, taken without asking (the
/// portal may still ask once for permission). A cancelled picker is [`crate::capture::Cancelled`].
pub fn screenshot(interactive: bool) -> anyhow::Result<RgbaImage> {
    let asked = SystemTime::now();
    let answer = tauri::async_runtime::block_on(async move {
        introduce().await;
        let request = async {
            let request = Screenshot::request().interactive(interactive).modal(true).send().await?;
            request.response().map(|r| r.uri().clone())
        };
        tokio::select! {
            answer = request => Some(answer),
            () = service_gone() => None,
        }
    });
    let path = match answer {
        Some(Ok(uri)) => uri.to_file_path().map_err(|()| anyhow!("the portal returned a non-file URI"))?,
        Some(Err(ashpd::Error::Response(ResponseError::Cancelled))) => return Err(crate::capture::Cancelled.into()),
        // GNOME answers a closed picker this way. It also does so after saving the picture when
        // animations are off (reduced motion, virtual machines), because the picker then closes
        // before the picture is ready.
        Some(Err(ashpd::Error::Response(ResponseError::Other))) if interactive => {
            saved_since(asked).ok_or(crate::capture::Cancelled)?
        }
        // Not allowed. GNOME can only ask while one of the app's own windows is in front, which
        // it rarely is during a capture; its picker needs no permission and has the whole screen
        // as a choice.
        Some(Err(ashpd::Error::Response(ResponseError::Other))) => return screenshot(true),
        Some(Err(e @ (ashpd::Error::Portal(_) | ashpd::Error::Zbus(_)))) => {
            anyhow::bail!("the desktop has no screenshot service (xdg-desktop-portal): {e}")
        }
        Some(Err(e)) => anyhow::bail!("the screenshot portal failed: {e}"),
        None => anyhow::bail!("the desktop's screenshot service stopped; try again"),
    };
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    // The portal leaves the file in the user's Pictures folder on some desktops; it was ours to
    // take, so it is not left behind as a stray copy.
    let _ = std::fs::remove_file(&path);
    Ok(image::load_from_memory(&bytes).context("decoding the portal's screenshot")?.to_rgba8())
}

/// Resolves when the portal leaves the bus. Its answer would then never come, and a capture
/// waiting for it would block every later one.
async fn service_gone() {
    let watch = async {
        let bus = zbus::Connection::session().await?;
        let dbus = zbus::fdo::DBusProxy::new(&bus).await?;
        let mut owners = dbus.receive_name_owner_changed_with_args(&[(0, SERVICE)]).await?;
        while let Some(change) = owners.next().await {
            if change.args()?.old_owner().is_some() {
                return Ok(());
            }
        }
        std::future::pending::<zbus::Result<()>>().await
    };
    if let Err(e) = watch.await {
        log::debug!("not watching the portal: {e}");
        std::future::pending::<()>().await;
    }
}

/// The picture GNOME's picker saved since `asked`, given a moment to finish writing it.
fn saved_since(asked: SystemTime) -> Option<PathBuf> {
    let folder = dirs::picture_dir().or_else(dirs::home_dir)?.join("Screenshots");
    std::thread::sleep(std::time::Duration::from_millis(300));
    newest_png(&folder, asked)
}

fn newest_png(folder: &Path, since: SystemTime) -> Option<PathBuf> {
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "png"))
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .filter(|(at, _)| *at >= since)
        .max()
        .map(|(_, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_a_picture_saved_after_asking_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("old.png"), b"x").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        let written = std::fs::metadata(dir.path().join("old.png")).unwrap().modified().unwrap();
        assert_eq!(newest_png(dir.path(), written + Duration::from_secs(1)), None);
        assert_eq!(newest_png(dir.path(), written), Some(dir.path().join("old.png")));
        assert_eq!(newest_png(&dir.path().join("missing"), written), None);
    }
}
