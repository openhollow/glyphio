//! Joining the parts of a picture as the extension sends them. Each part is the rows directly
//! below the last, so they go straight into the streaming encoder and only the compressed image
//! is kept, however long the page.

use std::io::Cursor;

use anyhow::{bail, ensure, Context};
use base64::Engine;

use crate::capture::scroll::png_stream::PngStream;

/// Wider than any display, and taller than the longest page the settings allow at 4x.
const WIDEST: u32 = 32_768;
const TALLEST: u32 = 400_000;

#[derive(Default)]
pub struct Picture {
    rows: Option<PngStream>,
}

impl Picture {
    /// Append one base64 PNG.
    pub fn add(&mut self, png: &str) -> anyhow::Result<()> {
        let bytes = base64::engine::general_purpose::STANDARD.decode(png).context("unreadable image data")?;
        let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(WIDEST);
        limits.max_image_height = Some(WIDEST);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let part = reader.decode().context("unreadable image")?.into_rgba8();
        let rows = self.rows.get_or_insert_with(|| PngStream::new(part.width()));
        ensure!(rows.width() == part.width(), "the page changed width while it was being captured");
        ensure!(rows.height() + part.height() <= TALLEST, "the page is too long to capture");
        rows.write_rows(part.as_raw())?;
        Ok(())
    }

    /// The finished PNG with its width and height.
    pub fn finish(self) -> anyhow::Result<(Vec<u8>, u32, u32)> {
        let Some(rows) = self.rows else { bail!("the browser sent no picture") };
        let width = rows.width();
        let (png, height) = rows.finish()?;
        ensure!(height > 0, "the browser sent an empty picture");
        Ok((png, width, height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(w: u32, h: u32, shade: u8) -> String {
        let mut out = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(w, h, image::Rgb([shade, 0, 0]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    }

    #[test]
    fn parts_join_top_to_bottom_whatever_colour_type_the_browser_writes() {
        let mut p = Picture::default();
        p.add(&part(20, 3, 10)).unwrap();
        p.add(&part(20, 2, 200)).unwrap();
        let (png, w, h) = p.finish().unwrap();
        assert_eq!((w, h), (20, 5));
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!((img.get_pixel(0, 2)[0], img.get_pixel(0, 3)[0]), (10, 200));
    }

    #[test]
    fn a_part_of_another_width_junk_and_nothing_are_all_refused() {
        let mut p = Picture::default();
        p.add(&part(20, 3, 10)).unwrap();
        assert!(p.add(&part(21, 3, 10)).is_err());
        assert!(p.add("not base64!").is_err());
        assert!(p.add("AAAA").is_err());
        assert!(Picture::default().finish().is_err());
    }
}
