//! Which windows are on screen, front to back, and which application each belongs to.

use std::path::Path;

use anyhow::anyhow;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{narrow, screen, wide};
use crate::platform::selection::Area;
use crate::platform::{DisplayBounds, FrontWindow, ProcessControl, Rect};

fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 1024];
    // SAFETY: the call writes at most the buffer's length.
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: as above.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: plain out-param; a dead window leaves it 0.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// The frame the user sees. `GetWindowRect` adds an invisible resize border around it.
pub fn frame(hwnd: HWND) -> Option<Area> {
    let _aware = screen::aware();
    let mut r = RECT::default();
    // SAFETY: `r` is the RECT the attribute is documented to fill.
    unsafe {
        let visible = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut r).cast(),
            size_of::<RECT>() as u32,
        );
        if visible.is_err() {
            GetWindowRect(hwnd, &mut r).ok()?;
        }
    }
    Some(screen::area(&r)).filter(|a| !a.is_empty())
}

/// The desktop and the taskbars: always "windows", never what someone means by one.
fn is_shell(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

/// Hidden by the system while still "visible": another virtual desktop, a suspended Store app.
fn cloaked(hwnd: HWND) -> bool {
    let mut value = 0u32;
    // SAFETY: the attribute is a DWORD.
    unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut value).cast(), 4) }.is_ok() && value != 0
}

/// Something the user would call a window, and not one of ours.
fn pickable(hwnd: HWND) -> bool {
    // SAFETY: queries on a window handle; a dead one answers false or zero.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        // Click-through layers (overlays, cursors trails) are not what is under the pointer.
        if ex & WS_EX_TRANSPARENT.0 != 0 {
            return false;
        }
    }
    pid(hwnd) != std::process::id() && !cloaked(hwnd) && !is_shell(&class(hwnd))
}

fn top_level() -> Vec<HWND> {
    unsafe extern "system" fn each(hwnd: HWND, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the vector below, alive for the whole enumeration.
        unsafe { &mut *(out.0 as *mut Vec<HWND>) }.push(hwnd);
        BOOL(1)
    }
    let mut out: Vec<HWND> = Vec::new();
    // SAFETY: `each` runs before the call returns. Windows enumerates front to back.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut out as isize)) };
    out
}

/// Frames of the windows on screen, front to back, without Glyphio's own.
pub fn frames() -> Vec<Area> {
    top_level().into_iter().filter(|h| pickable(*h)).filter_map(frame).collect()
}

/// The window being used, or the frontmost one when that is Glyphio's own.
fn front() -> Option<HWND> {
    // SAFETY: no arguments; null when nothing has focus.
    let focused = unsafe { GetForegroundWindow() };
    if !focused.is_invalid() && pickable(focused) {
        return Some(focused);
    }
    top_level().into_iter().find(|h| pickable(*h) && !title(*h).is_empty() && frame(*h).is_some())
}

pub fn front_window() -> anyhow::Result<FrontWindow> {
    let hwnd = front().ok_or_else(|| anyhow!("no capturable window found"))?;
    let area = frame(hwnd).ok_or_else(|| anyhow!("the front window has no size"))?;
    Ok(described(hwnd, &area))
}

fn described(hwnd: HWND, area: &Area) -> FrontWindow {
    let ((x, y), (w, h)) = screen::bounds(area);
    let pid = pid(hwnd);
    FrontWindow { x, y, w, h, title: title(hwnd), pid: pid as i32, app_name: app_name(pid) }
}

pub fn window_under_cursor() -> Option<FrontWindow> {
    let at = screen::cursor()?;
    top_level().into_iter().filter(|h| pickable(*h)).find_map(|h| {
        let area = frame(h).filter(|a| a.contains(at))?;
        Some(described(h, &area))
    })
}

/// The window of process `pid` framed at `at`, or else its front one.
pub fn window_of(pid_wanted: i32, at: Option<Rect>) -> Option<HWND> {
    let ours = |h: &HWND| pid(*h) == pid_wanted as u32;
    if let Some(at) = at.map(screen::area_of) {
        return top_level().into_iter().find(|h| ours(h) && pickable(*h) && frame(*h) == Some(at));
    }
    front().filter(ours).or_else(|| {
        top_level().into_iter().find(|h| ours(h) && pickable(*h) && !title(*h).is_empty())
    })
}

pub fn window_title(hwnd: HWND) -> String {
    title(hwnd)
}

pub fn front_app() -> Option<(i32, String)> {
    // SAFETY: as in `front`.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    let pid = pid(hwnd);
    (pid != 0).then(|| (pid as i32, app_name(pid)))
}

pub fn focused_display() -> Option<DisplayBounds> {
    // SAFETY: as in `front`; the monitor lookup takes any window.
    let monitor = unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
    };
    screen::display_of(monitor).map(|d| screen::bounds(&d.area))
}

/// The application's own name ("Google Chrome"), else its file name without `.exe`.
fn app_name(pid: u32) -> String {
    let Some(exe) = super::process::Os.exe_path(pid) else {
        return String::new();
    };
    description(&exe)
        .or_else(|| exe.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// `FileDescription` from the executable's version resource, in whichever language it has.
fn description(exe: &Path) -> Option<String> {
    let path = wide(&exe.to_string_lossy());
    let path = PCWSTR(path.as_ptr());
    // SAFETY: `block` is as large as the API asked for and outlives every pointer into it;
    // lengths come from the same calls as their pointers.
    unsafe {
        let size = GetFileVersionInfoSizeW(path, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(path, None, size, block.as_mut_ptr().cast()).ok()?;
        let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
        if !VerQueryValueW(block.as_ptr().cast(), w!("\\VarFileInfo\\Translation"), &mut at, &mut len).as_bool()
            || len < 4
        {
            return None;
        }
        let pair: [u16; 2] = std::ptr::read_unaligned(at.cast());
        let query = wide(&format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", pair[0], pair[1]));
        if !VerQueryValueW(block.as_ptr().cast(), PCWSTR(query.as_ptr()), &mut at, &mut len).as_bool() || len == 0 {
            return None;
        }
        let text = narrow(std::slice::from_raw_parts(at.cast::<u16>(), len as usize));
        Some(text.trim().to_string()).filter(|t| !t.is_empty())
    }
}

/// While alive, Glyphio's windows stay on screen but out of captures, so the capture panel is
/// not stitched into the page behind it. Needs Windows 10 2004; before that nothing changes.
pub struct OwnWindowsHidden(Vec<isize>);

impl OwnWindowsHidden {
    pub fn now() -> Self {
        let own = top_level().into_iter().filter(|h| {
            // SAFETY: a query on a window handle.
            pid(*h) == std::process::id() && unsafe { IsWindowVisible(*h) }.as_bool()
        });
        // SAFETY: the windows belong to this process, as the call requires.
        let hidden = own.filter(|h| unsafe { SetWindowDisplayAffinity(*h, WDA_EXCLUDEFROMCAPTURE) }.is_ok());
        Self(hidden.map(|h| h.0 as isize).collect())
    }
}

impl Drop for OwnWindowsHidden {
    fn drop(&mut self) {
        for h in &self.0 {
            // SAFETY: as above; a window closed since then makes the call fail harmlessly.
            let _ = unsafe { SetWindowDisplayAffinity(HWND(*h as *mut _), WDA_NONE) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_and_taskbars_are_not_windows_to_pick() {
        assert!(is_shell("Progman") && is_shell("Shell_SecondaryTrayWnd"));
        assert!(!is_shell("Chrome_WidgetWin_1"));
    }

    #[test]
    fn an_app_without_a_description_goes_by_its_file_name() {
        // The test binary carries no version resource.
        let name = app_name(std::process::id());
        assert!(!name.is_empty() && !name.ends_with(".exe"), "{name}");
        assert_eq!(app_name(0), "");
    }
}
