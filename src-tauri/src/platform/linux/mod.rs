//! Linux implementation of the platform traits (`docs/LINUX.md`).
//!
//! What a capability can do depends on the session. On **X11** Glyphio sees and drives the
//! whole screen ([`x11`]). On **Wayland** it may not: the screen comes only through the
//! desktop's screenshot portal ([`portal`]), there is no window list and no input injection, so
//! those capabilities refuse with a reason instead of returning something wrong. The session is
//! read once, at startup.
//!
//! Still on [`Unsupported`]: page inspection (no accessibility bridge yet), locale dates (the banner
//! uses its fixed pattern), and the app shell (there is no Dock to show or hide).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::anyhow;
use image::RgbaImage;

use super::unsupported::{unsupported, Unsupported};
use super::{
    Autostart, DesktopShortcuts, DisplayBounds, FrontWindow, InputInjector, Pasteboard, PermissionKind, Permissions, PickKind,
    Platform, RegionPicker, ScreenCapturer, WindowQuery,
};
use crate::autostart::{Migration, Outcome};
use crate::capture::Shot;

mod autostart;
mod entry;
mod install;
mod ocr;
mod portal;
mod process;
mod shortcuts;
mod x11;

/// The kind of graphical session this process runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    X11,
    Wayland,
}

/// Read the session from the environment the desktop gave us. A Wayland session that also
/// offers XWayland (`DISPLAY` set) is still Wayland: XWayland only sees its own clients.
pub fn session_from(wayland_display: Option<&str>, session_type: Option<&str>) -> Session {
    let wayland = wayland_display.is_some_and(|v| !v.is_empty())
        || session_type.is_some_and(|t| t.eq_ignore_ascii_case("wayland"));
    if wayland {
        Session::Wayland
    } else {
        Session::X11
    }
}

fn session() -> Session {
    session_from(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
    )
}

pub fn platform() -> Platform {
    let session = session();
    log::info!("linux session: {session:?}");
    let screen = Screen { session };
    Platform {
        capturer: Box::new(screen),
        picker: Box::new(screen),
        windows: Box::new(screen),
        inspector: Box::new(Unsupported),
        input: Box::new(screen),
        pasteboard: Box::new(Clipboard { session, watch: x11::ClipboardWatch::new(), writer: Mutex::new(None) }),
        permissions: Box::new(screen),
        autostart: Box::new(Linux),
        process: Box::new(process::Os),
        shell: Box::new(Unsupported),
        install: Box::new(install::Os),
        text: Box::new(ocr::Tesseract),
        dates: Box::new(Unsupported),
        // The X11 hotkey backend grabs whichever key types the letter, so the US names the app
        // falls back to are already what the user presses.
        keyboard: Box::new(Unsupported),
        desktop_shortcuts: (session == Session::Wayland)
            .then(|| Box::new(shortcuts::Portal::default()) as Box<dyn DesktopShortcuts>),
    }
}

/// The folder the user put the app in. Inside an AppImage the executable runs from a temporary
/// mount (`/tmp/.mount_GlyphiXXXX/usr/bin`); the runtime says where the image itself is.
pub fn app_dir() -> Option<PathBuf> {
    appimage().and_then(|image| image.parent().map(Path::to_path_buf))
}

/// The AppImage this process runs from, if it does.
pub fn appimage() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

struct Linux;

impl Autostart for Linux {
    fn set_enabled(&self, want: bool) -> Outcome {
        crate::autostart::apply_setting(&mut autostart::XdgEntry::for_this_copy(), want)
    }
    fn reconcile(&self, want: bool) -> Outcome {
        crate::autostart::reconcile_at_launch(&mut autostart::XdgEntry::for_this_copy(), want)
    }
    fn migrate_legacy(&self, _: &Path, _: bool) -> Migration {
        // No older Linux login item ever existed to clean up.
        crate::autostart::migrate_scripted_item(true, || Ok(()))
    }
    fn launch_property(&self) -> Option<u32> {
        // The autostart entry passes an argument, since Linux has no launch event to read.
        std::env::args()
            .any(|a| a == autostart::AT_LOGIN_ARGUMENT)
            .then_some(crate::startup::LAUNCHED_AS_LOGIN_ITEM)
    }
}

/// Capture, window queries and input for one session type.
#[derive(Clone, Copy)]
struct Screen {
    session: Session,
}

impl Screen {
    fn x11_only(&self, what: &str) -> anyhow::Result<()> {
        match self.session {
            Session::X11 => Ok(()),
            Session::Wayland => Err(anyhow!(
                "{what} isn't available on Wayland. For a web page, use Glyphio's browser extension; otherwise capture a region"
            )),
        }
    }
}

fn shot(img: RgbaImage, title: String) -> Shot {
    let (width, height) = img.dimensions();
    // X11 has no per-display scale: a root pixel is a point.
    Shot { rgba: img.into_raw(), png: None, width, height, dpr: 1.0, title, browser: Default::default() }
}

impl ScreenCapturer for Screen {
    fn may_ask(&self) -> bool {
        self.session == Session::Wayland
    }
    fn visible(&self) -> anyhow::Result<Shot> {
        match self.session {
            Session::X11 => Ok(shot(x11::display_under_cursor()?.0, String::new())),
            // Wayland won't say where the cursor is, so this is the whole desktop.
            Session::Wayland => Ok(shot(portal::screenshot(false)?, String::new())),
        }
    }
    fn front_window(&self, with_browser_details: bool) -> anyhow::Result<Shot> {
        if self.session == Session::Wayland {
            // It won't say which window is in front, so the user points at one.
            return self.pick(PickKind::Window);
        }
        let win = x11::front_window()?;
        let browser = if with_browser_details {
            crate::platform::current().inspector.browser_meta(win.pid, &win.app_name)
        } else {
            Default::default()
        };
        let img = x11::rect_image((win.x, win.y, win.w, win.h))?;
        Ok(Shot { browser, ..shot(img, win.title) })
    }
    fn rect_image(&self, x: f64, y: f64, w: f64, h: f64) -> anyhow::Result<(RgbaImage, f64)> {
        self.x11_only("Capturing part of the screen")?;
        Ok((x11::rect_image((x, y, w, h))?, 1.0))
    }
}

impl RegionPicker for Screen {
    /// The desktop's own picker through the portal: it handles regions and windows alike, on
    /// every display. On X11 without a portal, `slop` (if installed) draws the selection.
    fn pick(&self, _: PickKind) -> anyhow::Result<Shot> {
        match portal::screenshot(true) {
            Ok(img) => Ok(shot(img, String::new())),
            Err(e) if e.is::<crate::capture::Cancelled>() || self.session == Session::Wayland => Err(e),
            Err(portal_error) => {
                let rect = slop().map_err(|e| {
                    if e.is::<crate::capture::Cancelled>() {
                        e
                    } else {
                        anyhow!("{portal_error:#}. Install `slop` to pick regions without one")
                    }
                })?;
                Ok(shot(x11::rect_image(rect)?, String::new()))
            }
        }
    }
}

/// Ask `slop` for a region (drag) or a window (click). Exit status 1 is a cancel.
fn slop() -> anyhow::Result<super::Rect> {
    let out = std::process::Command::new("slop")
        .args(["-f", "%x %y %w %h", "--nodecorations=0"])
        .output()
        .map_err(|e| anyhow!("could not run slop: {e}"))?;
    if !out.status.success() {
        return Err(crate::capture::Cancelled.into());
    }
    parse_slop(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| anyhow!("slop printed something unexpected"))
}

fn parse_slop(text: &str) -> Option<super::Rect> {
    let v: Vec<f64> = text.split_whitespace().map(str::parse).collect::<Result<_, _>>().ok()?;
    match v[..] {
        [x, y, w, h] if w >= 1.0 && h >= 1.0 => Some((x, y, w, h)),
        _ => None,
    }
}

impl WindowQuery for Screen {
    fn frontmost_window(&self) -> anyhow::Result<FrontWindow> {
        self.x11_only("Finding the front window")?;
        x11::front_window()
    }
    /// Nothing portable says so; watchers simply keep running.
    fn session_locked(&self) -> bool {
        false
    }
    fn frontmost_app(&self) -> Option<(i32, String)> {
        (self.session == Session::X11).then(x11::front_app).flatten()
    }
    fn focused_window_display(&self) -> Option<DisplayBounds> {
        (self.session == Session::X11).then(x11::focused_window_display).flatten()
    }
    fn display_bounds_under_cursor(&self) -> DisplayBounds {
        match self.session {
            Session::X11 => x11::display_bounds_under_cursor(),
            Session::Wayland => ((0.0, 0.0), (0.0, 0.0)),
        }
    }
    fn display_bounds_containing_point(&self, x: f64, y: f64) -> Option<DisplayBounds> {
        (self.session == Session::X11).then(|| x11::display_bounds_containing_point(x, y)).flatten()
    }
    fn foreground_app_name(&self) -> String {
        match self.session {
            Session::X11 => x11::foreground_app_name(),
            Session::Wayland => String::new(),
        }
    }
}

impl InputInjector for Screen {
    fn post_scroll(&self, delta: i32) -> anyhow::Result<()> {
        self.x11_only("Scrolling another app")?;
        x11::post_scroll(delta)
    }
    fn largest_scroll(&self) -> i32 {
        i32::MAX
    }
    fn can_scroll(&self) -> anyhow::Result<()> {
        self.x11_only("Scrolling capture")
    }
    fn cursor_position(&self) -> Option<(f64, f64)> {
        (self.session == Session::X11).then(x11::cursor_position).flatten()
    }
    fn warp_cursor(&self, p: (f64, f64)) {
        if self.session == Session::X11 {
            x11::warp_cursor(p)
        }
    }
    fn send_paste(&self) -> anyhow::Result<()> {
        if self.session == Session::Wayland {
            return Err(unsupported("Pasting into another app on Wayland"));
        }
        x11::send_paste()
    }
    fn can_send_paste(&self) -> bool {
        self.session == Session::X11 && x11::can_inject()
    }
}

/// Linux has no privacy gates for what X11 can do, and on Wayland the portal asks the user at
/// the moment of capture. So there is nothing to request ahead of time; the engine's input
/// access on Wayland is its own setup step (`docs/LINUX.md`).
impl Permissions for Screen {
    fn accessibility_trusted(&self) -> bool {
        true
    }
    fn request_accessibility(&self) -> bool {
        true
    }
    fn screen_recording_granted(&self) -> bool {
        true
    }
    fn request_screen_recording(&self) -> bool {
        true
    }
    fn screen_recording_probe(&self) -> bool {
        true
    }
    fn reset(&self, _: PermissionKind) -> anyhow::Result<()> {
        Ok(())
    }
    fn settings_url(&self, _: PermissionKind) -> Option<&'static str> {
        None
    }
}

/// An X11 or Wayland clipboard serves its contents from the process that set them, so the
/// writer stays alive for as long as the app does.
struct Clipboard {
    session: Session,
    watch: x11::ClipboardWatch,
    writer: Mutex<Option<arboard::Clipboard>>,
}

impl Clipboard {
    /// The app's own handle on the clipboard, opened on first use.
    fn with_writer<T>(&self, f: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> Result<T, arboard::Error> {
        let mut writer = self.writer.lock().unwrap();
        if writer.is_none() {
            *writer = Some(arboard::Clipboard::new()?);
        }
        f(writer.as_mut().expect("just set"))
    }
}

impl Pasteboard for Clipboard {
    fn change_counter(&self) -> i64 {
        self.watch.counter()
    }
    /// An X11 write is sent without waiting for the server, on a connection the whole process
    /// shares, while the watch listens on its own. Looking at once could miss the write and later
    /// take it for someone else's. A read on the shared connection waits for the server to have
    /// handled everything sent before it; what it finds doesn't matter.
    fn counter_after_own_write(&self) -> i64 {
        if self.session == Session::X11 {
            let _ = self.with_writer(|c| c.get_text());
        }
        self.change_counter()
    }
    fn is_concealed(&self) -> bool {
        self.watch.is_concealed()
    }
    fn write_png(&self, png: &[u8]) -> anyhow::Result<()> {
        let img = image::load_from_memory_with_format(png, image::ImageFormat::Png)?.into_rgba8();
        let (width, height) = (img.width() as usize, img.height() as usize);
        let image = arboard::ImageData { width, height, bytes: img.into_raw().into() };
        self.with_writer(|c| c.set_image(image)).map_err(|e| anyhow!("could not write to the clipboard: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wayland_is_recognised_by_either_variable() {
        assert_eq!(session_from(Some("wayland-0"), None), Session::Wayland);
        assert_eq!(session_from(None, Some("wayland")), Session::Wayland);
        assert_eq!(session_from(Some(""), Some("x11")), Session::X11);
        assert_eq!(session_from(None, None), Session::X11);
    }

    #[test]
    fn slop_output_parses_to_a_rect() {
        assert_eq!(parse_slop("10 20 300 400\n"), Some((10.0, 20.0, 300.0, 400.0)));
        assert_eq!(parse_slop("10 20 0 400"), None);
        assert_eq!(parse_slop("garbage"), None);
    }

    #[test]
    fn wayland_refuses_what_it_cannot_do_with_a_reason() {
        let s = Screen { session: Session::Wayland };
        let err = s.rect_image(0.0, 0.0, 10.0, 10.0).unwrap_err().to_string();
        assert!(err.contains("Wayland"), "{err}");
        assert!(s.frontmost_window().is_err());
        assert!(s.post_scroll(-100).is_err());
        assert!(s.can_scroll().is_err());
        assert!(!s.can_send_paste());
        assert!(s.cursor_position().is_none());
    }
}
