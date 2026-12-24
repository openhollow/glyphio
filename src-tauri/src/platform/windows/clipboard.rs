//! The clipboard: change detection, the "don't record this" markers, and images.

use anyhow::{anyhow, Context};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_DIB;

pub fn change_counter() -> i64 {
    // SAFETY: no arguments.
    i64::from(unsafe { GetClipboardSequenceNumber() })
}

/// The clipboard, open; closed on drop.
struct Open;

impl Open {
    /// Another program may hold it for a moment, so ask again for up to a tenth of a second.
    fn wait() -> anyhow::Result<Self> {
        for _ in 0..10 {
            // SAFETY: closed by `Drop`.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(anyhow!("another program is using the clipboard"))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: opened by this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

fn format(name: PCWSTR) -> u32 {
    // SAFETY: a literal, NUL-terminated.
    unsafe { RegisterClipboardFormatW(name) }
}

/// Whether whoever copied this asked for it not to be recorded. Password managers use these;
/// Windows' own clipboard history honours the same ones.
pub fn is_concealed() -> bool {
    let has = |f: u32| f != 0 && unsafe { IsClipboardFormatAvailable(f) }.is_ok();
    if has(format(w!("ExcludeClipboardContentFromMonitorProcessing"))) || has(format(w!("Clipboard Viewer Ignore"))) {
        return true;
    }
    // This one carries an answer: 0 is "keep it out of the history".
    let history = format(w!("CanIncludeInClipboardHistory"));
    has(history) && read_u32(history) == Some(0)
}

fn read_u32(format: u32) -> Option<u32> {
    let _open = Open::wait().ok()?;
    // SAFETY: the handle stays valid while the clipboard is open, and is read within its size.
    unsafe {
        let mem = HGLOBAL(GetClipboardData(format).ok()?.0);
        if GlobalSize(mem) < 4 {
            return None;
        }
        let at = GlobalLock(mem);
        if at.is_null() {
            return None;
        }
        let value = std::ptr::read_unaligned(at.cast::<u32>());
        let _ = GlobalUnlock(mem);
        Some(value)
    }
}

/// Hand `bytes` to the clipboard, which owns them from then on. The clipboard must be open.
fn put(format: u32, bytes: &[u8]) -> anyhow::Result<()> {
    // SAFETY: the block is `bytes.len()` long, and freed here only if the clipboard refused it.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let at = GlobalLock(mem);
        if at.is_null() {
            let _ = GlobalFree(Some(mem));
            return Err(anyhow!("no memory for the clipboard"));
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast(), bytes.len());
        let _ = GlobalUnlock(mem);
        if let Err(e) = SetClipboardData(format, Some(HANDLE(mem.0))) {
            let _ = GlobalFree(Some(mem));
            return Err(e).context("could not write to the clipboard");
        }
    }
    Ok(())
}

/// The image as a DIB, which every Windows app can paste: 32-bit, bottom row first, on white
/// where it was transparent, since the format has no agreed alpha.
fn dib(img: &image::RgbaImage) -> Vec<u8> {
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: img.width() as i32,
        biHeight: img.height() as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut out = Vec::with_capacity(size_of::<BITMAPINFOHEADER>() + img.as_raw().len());
    // SAFETY: a plain C struct with no padding, viewed as its own bytes.
    out.extend_from_slice(unsafe {
        std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<BITMAPINFOHEADER>())
    });
    for row in img.rows().rev() {
        for p in row {
            let [r, g, b, a] = p.0.map(u32::from);
            let over_white = |c: u32| ((c * a + 255 * (255 - a) + 127) / 255) as u8;
            out.extend_from_slice(&[over_white(b), over_white(g), over_white(r), 255]);
        }
    }
    out
}

pub fn write_png(png: &[u8]) -> anyhow::Result<()> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png)?.into_rgba8();
    let dib = dib(&img);
    let _open = Open::wait()?;
    // SAFETY: opened just above.
    unsafe { EmptyClipboard() }.context("could not clear the clipboard")?;
    put(u32::from(CF_DIB.0), &dib)?;
    // Browsers, Office and chat apps prefer the PNG, which keeps transparency.
    let format = format(w!("PNG"));
    if format != 0 {
        put(format, png)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dib_is_bottom_up_bgr_flattened_onto_white() {
        let mut img = image::RgbaImage::new(1, 2);
        img.put_pixel(0, 0, image::Rgba([1, 2, 3, 255]));
        img.put_pixel(0, 1, image::Rgba([0, 0, 0, 0]));
        let d = dib(&img);
        assert_eq!(d.len(), 40 + 8);
        assert_eq!(d[40..44], [255, 255, 255, 255]);
        assert_eq!(d[44..48], [3, 2, 1, 255]);
    }

    /// The clipboard is one per desktop, so everything that touches it is one test.
    #[test]
    fn images_go_on_the_clipboard_and_marked_content_is_recognised() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([9, 8, 7, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let before = change_counter();
        write_png(png.get_ref()).unwrap();
        assert_ne!(change_counter(), before);
        assert!(unsafe { IsClipboardFormatAvailable(u32::from(CF_DIB.0)) }.is_ok());
        assert!(unsafe { IsClipboardFormatAvailable(format(w!("PNG"))) }.is_ok());
        assert!(!is_concealed());

        let mark = |name, bytes: &[u8]| {
            let _open = Open::wait().unwrap();
            unsafe { EmptyClipboard() }.unwrap();
            put(format(name), bytes).unwrap();
        };
        mark(w!("CanIncludeInClipboardHistory"), &1u32.to_le_bytes());
        assert!(!is_concealed());
        mark(w!("CanIncludeInClipboardHistory"), &0u32.to_le_bytes());
        assert!(is_concealed());
        mark(w!("ExcludeClipboardContentFromMonitorProcessing"), &[0]);
        assert!(is_concealed());
    }
}
