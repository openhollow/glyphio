//! Windows implementation of the platform traits (`docs/WINDOWS.md`).
//!
//! Global points are physical pixels here, as on X11: with displays at different scales there
//! is no other single coordinate space. Captures of a rectangle therefore report a scale of 1,
//! and [`WindowQuery::display_scale`] says how large the user has things drawn, for sizing
//! Glyphio's own windows and the banner.
//!
//! Every entry that reads or moves screen coordinates goes through [`screen::aware`], because
//! Windows hands a thread that has not declared itself per-monitor aware scaled-down numbers.
//!
//! Still on [`Unsupported`]: locale dates (the banner uses its fixed pattern), key labels (the
//! hotkey backend registers by letter, so the US names already match what the user presses) and
//! the app shell (a tray app has no Dock icon to show or hide).

use std::path::Path;
use std::time::Duration;

use image::RgbaImage;

use super::unsupported::Unsupported;
use super::{
    Autostart, BrowserMeta, DisplayBounds, FrontWindow, InputInjector, PageGeometry, PageInspector, Pasteboard, PermissionKind,
    Permissions, PickKind, Platform, Progress, Rect, RectSession, RegionPicker, ScreenCapturer, WindowQuery,
};
use crate::autostart::{Migration, Outcome};
use crate::capture::Shot;

mod autostart;
mod clipboard;
mod input;
mod inspect;
mod install;
mod ocr;
mod picker;
mod process;
mod screen;
mod user;
mod window_list;

pub use process::browser_above;
pub use user::sid as user_sid;

pub fn platform() -> Platform {
    Platform {
        capturer: Box::new(Windows),
        picker: Box::new(Windows),
        windows: Box::new(Windows),
        inspector: Box::new(Windows),
        input: Box::new(Windows),
        pasteboard: Box::new(Windows),
        permissions: Box::new(Windows),
        autostart: Box::new(Windows),
        process: Box::new(process::Os),
        shell: Box::new(Unsupported),
        install: Box::new(install::Os),
        text: Box::new(ocr::SystemOcr),
        dates: Box::new(Unsupported),
        keyboard: Box::new(Unsupported),
        desktop_shortcuts: None,
    }
}

struct Windows;

/// `s` as the NUL-terminated UTF-16 the API takes.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 up to its first NUL.
fn narrow(s: &[u16]) -> String {
    let end = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

fn shot(img: RgbaImage, dpr: f64, title: String, browser: BrowserMeta) -> Shot {
    let (width, height) = img.dimensions();
    Shot { rgba: img.into_raw(), png: None, width, height, dpr, title, browser }
}

impl ScreenCapturer for Windows {
    fn visible(&self) -> anyhow::Result<Shot> {
        let display = screen::display_under_cursor()?;
        Ok(shot(screen::grab(display.area)?, display.scale, String::new(), Default::default()))
    }
    fn front_window(&self, with_browser_details: bool) -> anyhow::Result<Shot> {
        let win = window_list::front_window()?;
        let browser =
            if with_browser_details { inspect::browser_meta(win.pid, &win.app_name) } else { Default::default() };
        let area = screen::area_of((win.x, win.y, win.w, win.h));
        Ok(shot(screen::grab(area)?, screen::scale_at(&area), win.title, browser))
    }
    fn rect_image(&self, x: f64, y: f64, w: f64, h: f64) -> anyhow::Result<(RgbaImage, f64)> {
        Ok((screen::grab(screen::area_of((x, y, w, h)))?, 1.0))
    }
    fn rect_session(&self, rect: Rect) -> anyhow::Result<Box<dyn RectSession + '_>> {
        Ok(Box::new(screen::Session::begin(rect)))
    }
}

impl RegionPicker for Windows {
    fn pick(&self, kind: PickKind) -> anyhow::Result<Shot> {
        picker::pick(kind)
    }
}

impl WindowQuery for Windows {
    fn frontmost_window(&self) -> anyhow::Result<FrontWindow> {
        window_list::front_window()
    }
    fn frontmost_app(&self) -> Option<(i32, String)> {
        window_list::front_app()
    }
    fn focused_window_display(&self) -> Option<DisplayBounds> {
        window_list::focused_display()
    }
    fn display_bounds_under_cursor(&self) -> DisplayBounds {
        screen::display_under_cursor().map(|d| screen::bounds(&d.area)).unwrap_or_default()
    }
    fn display_bounds_containing_point(&self, x: f64, y: f64) -> Option<DisplayBounds> {
        screen::display_containing(x, y).map(|d| screen::bounds(&d.area))
    }
    fn display_scale(&self, x: f64, y: f64) -> Option<f64> {
        screen::display_containing(x, y).map(|d| d.scale)
    }
    fn window_under_cursor(&self) -> Option<FrontWindow> {
        window_list::window_under_cursor()
    }
    fn foreground_app_name(&self) -> String {
        window_list::front_app().map(|(_, name)| name).unwrap_or_default()
    }
    fn session_locked(&self) -> bool {
        user::session_locked()
    }
}

impl PageInspector for Windows {
    fn page_geometry(&self, pid: i32, window: Option<Rect>, budget: Duration) -> Option<PageGeometry> {
        inspect::page_geometry(pid, window, budget)
    }
    fn browser_meta(&self, pid: i32, app_name: &str) -> BrowserMeta {
        inspect::browser_meta(pid, app_name)
    }
    /// The viewport is not needed: UI Automation reports a page's own frame, not the browser's.
    fn scroll_progress(&self, point: (f64, f64), _: Option<Rect>) -> Option<Progress> {
        inspect::scroll_progress(point)
    }
    /// Browsers switch their tree off by themselves once nobody asks.
    fn release(&self) {}
}

impl InputInjector for Windows {
    fn post_scroll(&self, delta: i32) -> anyhow::Result<()> {
        input::post_scroll(delta)
    }
    fn largest_scroll(&self) -> i32 {
        i32::MAX
    }
    fn cursor_position(&self) -> Option<(f64, f64)> {
        screen::cursor().map(|(x, y)| (f64::from(x), f64::from(y)))
    }
    fn warp_cursor(&self, p: (f64, f64)) {
        screen::move_cursor(p)
    }
    fn send_paste(&self) -> anyhow::Result<()> {
        input::send_paste()
    }
    fn can_send_paste(&self) -> bool {
        true
    }
}

impl Pasteboard for Windows {
    fn change_counter(&self) -> i64 {
        clipboard::change_counter()
    }
    fn is_concealed(&self) -> bool {
        clipboard::is_concealed()
    }
    fn write_png(&self, png: &[u8]) -> anyhow::Result<()> {
        clipboard::write_png(png)
    }
}

/// Windows has no per-app gate on seeing the screen, reading other windows or sending keys.
impl Permissions for Windows {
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

impl Autostart for Windows {
    fn set_enabled(&self, want: bool) -> Outcome {
        crate::autostart::apply_setting(&mut autostart::RunValue::for_this_copy(), want)
    }
    fn reconcile(&self, want: bool) -> Outcome {
        crate::autostart::reconcile_at_launch(&mut autostart::RunValue::for_this_copy(), want)
    }
    fn migrate_legacy(&self, _: &Path, _: bool) -> Migration {
        // No older Windows login item ever existed to clean up.
        crate::autostart::migrate_scripted_item(true, || Ok(()))
    }
    fn launch_property(&self) -> Option<u32> {
        std::env::args()
            .any(|a| a == autostart::AT_LOGIN_ARGUMENT)
            .then_some(crate::startup::LAUNCHED_AS_LOGIN_ITEM)
    }
}
