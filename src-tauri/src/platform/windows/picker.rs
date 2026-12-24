//! The region and window picker. Windows has none an app can call, so: take a picture of every
//! display, show it dimmed in one topmost window across all of them, and cut the choice out of
//! that picture. What is chosen is what was on screen when the shortcut was pressed, menus and
//! tooltips included. One window rather than one per display, so a drag can cross between them;
//! it is per-monitor aware and draws in pixels, so mixed scales need no conversion.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{anyhow, Context};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::screen::{self, Canvas};
use super::window_list;
use crate::capture::{Cancelled, Shot};
use crate::platform::selection::{self, Area, Selection};
use crate::platform::PickKind;

/// Brightness of what is not selected, of 256.
const DIM: u16 = 140;
const BORDER: i32 = 2;
/// The accent, as 0x00BBGGRR.
const BORDER_COLOR: COLORREF = COLORREF(0x00FF_8A3D);
/// Escape is also asked for this often: Windows may refuse the overlay the keyboard, and there
/// must always be a way out of something that covers every screen.
const ESCAPE_TIMER: usize = 1;
const ESCAPE_EVERY_MS: u32 = 50;

struct Picking {
    desktop: Area,
    bright: Canvas,
    dim: Canvas,
    selection: Selection,
    done: Option<Option<Area>>,
}

thread_local!(static PICKING: RefCell<Option<Picking>> = const { RefCell::new(None) });

static OPEN: AtomicBool = AtomicBool::new(false);

pub fn pick(kind: PickKind) -> anyhow::Result<Shot> {
    if OPEN.swap(true, Ordering::SeqCst) {
        return Err(Cancelled.into()); // one is already waiting for an answer
    }
    // A thread of its own: windows belong to the thread that made them, and its message loop
    // must not pick up anyone else's.
    let picked = std::thread::Builder::new()
        .name("picker".into())
        .spawn(move || run(kind))
        .context("could not open the picker")
        .and_then(|t| t.join().unwrap_or_else(|_| Err(anyhow!("the picker stopped unexpectedly"))));
    OPEN.store(false, Ordering::SeqCst);
    picked
}

fn run(kind: PickKind) -> anyhow::Result<Shot> {
    let _aware = screen::aware();
    let displays = screen::displays();
    let desktop = selection::desktop(&displays);
    let windows = window_list::frames();
    let mut bright = screen::grab_canvas(desktop)?;
    let dim = dimmed(&mut bright)?;
    let selection = match kind {
        PickKind::Region => Selection::region(desktop),
        PickKind::Window => Selection::window(desktop, windows),
    };
    PICKING.set(Some(Picking { desktop, bright, dim, selection, done: None }));
    let shown = show(desktop, kind);
    let picking = PICKING.take().expect("set above");
    shown?;
    let Some(area) = picking.done.flatten() else {
        return Err(Cancelled.into());
    };
    let mut bright = picking.bright;
    let img = bright.image(area.left - desktop.left, area.top - desktop.top, area.width(), area.height());
    Ok(super::shot(img, selection::scale_of(&area, &displays), String::new(), Default::default()))
}

fn dimmed(of: &mut Canvas) -> anyhow::Result<Canvas> {
    let mut dim = Canvas::new(of.width, of.height)?;
    for (to, from) in dim.pixels().iter_mut().zip(of.pixels().iter()) {
        *to = ((u16::from(*from) * DIM) >> 8) as u8;
    }
    Ok(dim)
}

/// Open the overlay and run it until something is picked or given up on.
fn show(desktop: Area, kind: PickKind) -> anyhow::Result<()> {
    // SAFETY: the class name and procedure live as long as the program. Everything the
    // procedure reads is in `PICKING`, on this thread, set for the whole loop.
    unsafe {
        let module = GetModuleHandleW(None)?;
        let cursor = LoadCursorW(None, if kind == PickKind::Region { IDC_CROSS } else { IDC_HAND })?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            hCursor: cursor,
            lpszClassName: w!("GlyphioPicker"),
            ..Default::default()
        };
        RegisterClassW(&class); // fails the second time, when it is still registered
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("GlyphioPicker"),
            w!("Glyphio: choose what to capture"),
            WS_POPUP,
            desktop.left,
            desktop.top,
            desktop.width(),
            desktop.height(),
            None,
            None,
            Some(module.into()),
            None,
        )
        .context("could not open the picker")?;
        SetTimer(Some(hwnd), ESCAPE_TIMER, ESCAPE_EVERY_MS, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        // The registered cursor is the first one's; this window may want the other.
        SetCursor(Some(cursor));
        SetClassLongPtrW(hwnd, GCLP_HCURSOR, cursor.0 as isize);
        if let Some(at) = screen::cursor() {
            update(hwnd, |s| s.moved(at));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

fn finish(hwnd: HWND, with: Option<Area>) {
    let first = PICKING.with_borrow_mut(|p| p.as_mut().is_some_and(|p| p.done.replace(with).is_none()));
    if first {
        // SAFETY: our own window, on its own thread.
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}

/// Change the selection, and redraw what that changed.
fn update<T>(hwnd: HWND, change: impl FnOnce(&mut Selection) -> T) -> Option<T> {
    PICKING.with_borrow_mut(|p| {
        let p = p.as_mut()?;
        let before = p.selection.current();
        let out = change(&mut p.selection);
        let after = p.selection.current();
        if before != after {
            for area in [before, after].into_iter().filter(|a| !a.is_empty()) {
                let r = local(area, p.desktop);
                // SAFETY: our own window.
                let _ = unsafe { InvalidateRect(Some(hwnd), Some(&r), false) };
            }
        }
        Some(out)
    })
}

/// Desktop coordinates to the overlay's own, whose corner is the desktop's.
fn local(a: Area, desktop: Area) -> RECT {
    RECT {
        left: a.left - desktop.left,
        top: a.top - desktop.top,
        right: a.right - desktop.left,
        bottom: a.bottom - desktop.top,
    }
}

fn pointer(hwnd: HWND, lparam: LPARAM) -> (i32, i32) {
    let at = |shift: usize| i32::from((lparam.0 >> shift) as u16 as i16);
    let mut p = POINT { x: at(0), y: at(16) };
    // SAFETY: our own window.
    let _ = unsafe { ClientToScreen(hwnd, &mut p) };
    (p.x, p.y)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return LRESULT(1), // every pixel is painted
        WM_MOUSEMOVE => {
            let at = pointer(hwnd, lparam);
            update(hwnd, |s| s.moved(at));
        }
        WM_LBUTTONDOWN => {
            // SAFETY: our own window; keeps the drag when it leaves the screen's edge.
            unsafe { SetCapture(hwnd) };
            let at = pointer(hwnd, lparam);
            update(hwnd, |s| s.pressed(at));
        }
        WM_LBUTTONUP => {
            // SAFETY: undoes the capture above.
            let _ = unsafe { ReleaseCapture() };
            let at = pointer(hwnd, lparam);
            if let Some(area) = update(hwnd, |s| s.released(at)).flatten() {
                finish(hwnd, Some(area));
            }
        }
        WM_RBUTTONUP | WM_CLOSE => finish(hwnd, None),
        WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => finish(hwnd, None),
        WM_TIMER => {
            // SAFETY: reads the state of one key.
            if unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) } < 0 {
                finish(hwnd, None);
            }
        }
        // SAFETY: ends this thread's loop.
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        // SAFETY: the default handling of everything else.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: BeginPaint and EndPaint pair up, and the brush is deleted.
    unsafe {
        let dc = BeginPaint(hwnd, &mut ps);
        PICKING.with_borrow(|p| {
            let Some(p) = p else { return };
            let r = ps.rcPaint;
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            // Composed off screen, or the selection would flicker as it grows.
            let Ok(back) = Canvas::new(w, h) else { return };
            let _ = BitBlt(back.dc, 0, 0, w, h, Some(p.dim.dc), r.left, r.top, SRCCOPY);
            let chosen = p.selection.current();
            if !chosen.is_empty() {
                let c = local(chosen, p.desktop);
                let (cw, ch) = (c.right - c.left, c.bottom - c.top);
                let _ = BitBlt(back.dc, c.left - r.left, c.top - r.top, cw, ch, Some(p.bright.dc), c.left, c.top, SRCCOPY);
                let brush = CreateSolidBrush(BORDER_COLOR);
                for inset in 0..BORDER.min(cw / 2).min(ch / 2) {
                    let edge = RECT {
                        left: c.left - r.left + inset,
                        top: c.top - r.top + inset,
                        right: c.right - r.left - inset,
                        bottom: c.bottom - r.top - inset,
                    };
                    FrameRect(back.dc, &edge, brush);
                }
                let _ = DeleteObject(brush.into());
            }
            let _ = BitBlt(dc, r.left, r.top, w, h, Some(back.dc), 0, 0, SRCCOPY);
        });
        let _ = EndPaint(hwnd, &ps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlay() -> HWND {
        for _ in 0..250 {
            // SAFETY: looks a window up by its class.
            if let Ok(h) = unsafe { FindWindowW(w!("GlyphioPicker"), None) } {
                return h;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the picker did not open");
    }

    fn post(hwnd: HWND, msg: u32, x: i32, y: i32) {
        let at = LPARAM((y << 16 | (x & 0xffff)) as isize);
        unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), at) }.unwrap();
    }

    /// One picker at a time, so both ways out of it are one test.
    #[test]
    fn a_drag_is_cut_from_the_frozen_screen_and_a_right_click_cancels() {
        let picking = std::thread::spawn(|| pick(PickKind::Region));
        let hwnd = overlay();
        post(hwnd, WM_LBUTTONDOWN, 10, 20);
        post(hwnd, WM_MOUSEMOVE, 40, 50);
        post(hwnd, WM_LBUTTONUP, 59, 39);
        let shot = picking.join().unwrap().unwrap();
        assert_eq!((shot.width, shot.height), (50, 20));
        assert_eq!(shot.rgba.len(), 50 * 20 * 4);

        let picking = std::thread::spawn(|| pick(PickKind::Window));
        post(overlay(), WM_RBUTTONUP, 5, 5);
        assert!(picking.join().unwrap().err().unwrap().is::<Cancelled>());
    }
}
