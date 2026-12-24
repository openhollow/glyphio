//! Displays, the pointer and screen pixels, all in physical pixels.

use anyhow::{anyhow, Context};
use image::RgbaImage;
use windows::core::BOOL;
use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};

use crate::platform::selection::{self, Area, Display};
use crate::platform::{DisplayBounds, Rect, RectSession};

/// Holds the calling thread per-monitor DPI aware, and puts back what it was.
pub struct Aware(DPI_AWARENESS_CONTEXT);

pub fn aware() -> Aware {
    // SAFETY: changes only this thread's own coordinate handling.
    Aware(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
}

impl Drop for Aware {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            // SAFETY: the value came from the same call.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

pub fn area(r: &RECT) -> Area {
    Area::new(r.left, r.top, r.right, r.bottom)
}

pub fn area_of((x, y, w, h): Rect) -> Area {
    Area::new(x.round() as i32, y.round() as i32, (x + w).round() as i32, (y + h).round() as i32)
}

pub fn bounds(a: &Area) -> DisplayBounds {
    ((f64::from(a.left), f64::from(a.top)), (f64::from(a.width()), f64::from(a.height())))
}

/// Every display, the main one first where Windows lists it so.
pub fn displays() -> Vec<Display> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the vector below, alive for the whole enumeration.
        let out = unsafe { &mut *(out.0 as *mut Vec<Display>) };
        out.extend(display(monitor));
        BOOL(1)
    }
    let _aware = aware();
    let mut out: Vec<Display> = Vec::new();
    // SAFETY: `each` runs before the call returns.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut out as isize)) };
    out
}

fn display(monitor: HMONITOR) -> Option<Display> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `info` says its own size; the DPI out-params are plain integers.
    unsafe {
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let (mut dpi, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        Some(Display { area: area(&info.rcMonitor), scale: f64::from(dpi.max(96)) / 96.0 })
    }
}

/// The display `monitor` names, as [`displays`] would list it.
pub fn display_of(monitor: HMONITOR) -> Option<Display> {
    let _aware = aware();
    display(monitor)
}

pub fn display_containing(x: f64, y: f64) -> Option<Display> {
    let at = (x.floor() as i32, y.floor() as i32);
    displays().into_iter().find(|d| d.area.contains(at))
}

pub fn display_under_cursor() -> anyhow::Result<Display> {
    let all = displays();
    let under = cursor().and_then(|at| all.iter().find(|d| d.area.contains(at)));
    under.or(all.first()).copied().ok_or_else(|| anyhow!("no display found"))
}

/// The scale things are drawn at where `area` mostly is.
pub fn scale_at(area: &Area) -> f64 {
    selection::scale_of(area, &displays())
}

pub fn cursor() -> Option<(i32, i32)> {
    let _aware = aware();
    let mut p = POINT::default();
    // SAFETY: `p` is a valid out-param.
    unsafe { GetCursorPos(&mut p) }.ok().map(|()| (p.x, p.y))
}

pub fn move_cursor((x, y): (f64, f64)) {
    let _aware = aware();
    // SAFETY: plain values.
    let _ = unsafe { SetCursorPos(x.round() as i32, y.round() as i32) };
}

/// A 32-bit top-down bitmap in a memory context, freed on drop.
pub struct Canvas {
    pub dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    pub width: i32,
    pub height: i32,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> anyhow::Result<Self> {
        if width <= 0 || height <= 0 {
            return Err(anyhow!("nothing to capture: the area is empty"));
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top row first
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: `info` describes the bitmap; every handle made is owned by the result.
        unsafe {
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .context("no memory for the capture")?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let _ = DeleteObject(bitmap.into());
                return Err(anyhow!("no drawing context for the capture"));
            }
            let previous = SelectObject(dc, bitmap.into());
            Ok(Self { dc, bitmap, previous, bits: bits.cast(), width, height })
        }
    }

    /// BGRX, top row first.
    pub fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: the section is `width * height * 4` bytes (32-bit rows need no padding) and
        // lives as long as `self`. GdiFlush finishes drawing still queued on this thread.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.width as usize * self.height as usize * 4)
        }
    }

    /// The part of the canvas at `(x, y)`, as an opaque image.
    pub fn image(&mut self, x: i32, y: i32, w: i32, h: i32) -> RgbaImage {
        let stride = self.width as usize * 4;
        let (x, y, w, h) = (x as usize, y as usize, w as usize, h as usize);
        let pixels = self.pixels();
        let mut out = Vec::with_capacity(w * h * 4);
        for row in pixels.chunks_exact(stride).skip(y).take(h) {
            for p in row[x * 4..(x + w) * 4].as_chunks::<4>().0 {
                out.extend_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
        RgbaImage::from_raw(w as u32, h as u32, out).expect("sized from the same numbers")
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: handles created in `new`, released once, the bitmap after it is deselected.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Copy what is on screen in `area`, layered windows included. Parts off every display are
/// black.
pub fn grab_canvas(area: Area) -> anyhow::Result<Canvas> {
    let _aware = aware();
    let canvas = Canvas::new(area.width(), area.height())?;
    // SAFETY: the screen context is released on both paths.
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(anyhow!("the screen can't be read right now"));
        }
        let copied = BitBlt(
            canvas.dc,
            0,
            0,
            canvas.width,
            canvas.height,
            Some(screen),
            area.left,
            area.top,
            SRCCOPY | CAPTUREBLT,
        );
        ReleaseDC(None, screen);
        // Windows refuses while the PC is locked or an administrator prompt is up.
        copied.context("the screen can't be read right now (locked, or a security prompt is open)")?;
    }
    Ok(canvas)
}

pub fn grab(area: Area) -> anyhow::Result<RgbaImage> {
    let mut canvas = grab_canvas(area)?;
    let (w, h) = (canvas.width, canvas.height);
    Ok(canvas.image(0, 0, w, h))
}

/// A rectangle captured over and over, with Glyphio's own windows left out of the picture.
pub struct Session {
    area: Area,
    _hidden: super::window_list::OwnWindowsHidden,
}

impl Session {
    pub fn begin(rect: Rect) -> Self {
        Self { area: area_of(rect), _hidden: super::window_list::OwnWindowsHidden::now() }
    }
}

impl RectSession for Session {
    fn frame(&mut self) -> anyhow::Result<(RgbaImage, f64)> {
        Ok((grab(self.area)?, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_canvas_comes_back_as_rgba_from_the_part_asked_for() {
        let mut c = Canvas::new(3, 2).unwrap();
        // Blue, green, red, x: the pixel at (2, 1).
        c.pixels()[(3 + 2) * 4..][..4].copy_from_slice(&[10, 20, 30, 0]);
        let img = c.image(1, 1, 2, 1);
        assert_eq!(img.dimensions(), (2, 1));
        assert_eq!(img.get_pixel(1, 0).0, [30, 20, 10, 255]);
        assert!(Canvas::new(0, 5).is_err());
    }

    #[test]
    fn the_screen_can_be_read_and_the_pointer_is_on_it() {
        let all = displays();
        assert!(!all.is_empty());
        assert!(all.iter().all(|d| d.scale >= 1.0 && !d.area.is_empty()), "{all:?}");
        let main = display_under_cursor().unwrap().area;
        let img = grab(Area::new(main.left, main.top, main.left + 40, main.top + 30)).unwrap();
        assert_eq!(img.dimensions(), (40, 30));
    }
}
