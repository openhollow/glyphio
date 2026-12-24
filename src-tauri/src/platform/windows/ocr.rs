//! Text in images, through the recogniser built into Windows (`Windows.Media.Ocr`). It works
//! offline, in whichever of the user's languages have their recognition pack installed.

use std::path::Path;

use anyhow::{anyhow, Context};
use image::RgbaImage;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use crate::platform::{TextLine, TextRecognizer};

pub struct SystemOcr;

impl TextRecognizer for SystemOcr {
    fn recognize(&self, path: &Path) -> anyhow::Result<Vec<TextLine>> {
        super::inspect::join_com();
        let img = image::open(path).with_context(|| format!("reading {}", path.display()))?.into_rgba8();
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
            anyhow!(
                "Windows has no text recognition for your languages. Add one under Settings > Time & language > Language & region"
            )
        })?;
        let img = fit(img, OcrEngine::MaxImageDimension().unwrap_or(2600));
        let (w, h) = img.dimensions();
        let result = engine.RecognizeAsync(&bitmap(img)?)?.get()?;
        let mut lines = Vec::new();
        for line in result.Lines()? {
            let mut words = Vec::new();
            for word in line.Words()? {
                let r = word.BoundingRect()?;
                words.push([r.X, r.Y, r.Width, r.Height].map(f64::from));
            }
            lines.extend(text_line(line.Text()?.to_string(), &words, (f64::from(w), f64::from(h))));
        }
        Ok(lines)
    }
}

/// The recogniser refuses images past a fixed size.
fn fit(img: RgbaImage, most: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let longest = w.max(h);
    if longest <= most {
        return img;
    }
    let scaled = |v: u32| ((u64::from(v) * u64::from(most) / u64::from(longest)) as u32).max(1);
    image::imageops::resize(&img, scaled(w), scaled(h), image::imageops::FilterType::Triangle)
}

fn bitmap(mut img: RgbaImage) -> anyhow::Result<SoftwareBitmap> {
    let (w, h) = img.dimensions();
    for p in img.pixels_mut() {
        p.0.swap(0, 2);
    }
    let writer = DataWriter::new()?;
    writer.WriteBytes(img.as_raw())?;
    Ok(SoftwareBitmap::CreateCopyFromBuffer(&writer.DetachBuffer()?, BitmapPixelFormat::Bgra8, w as i32, h as i32)?)
}

/// A line has no box of its own: it is what its words' `[x, y, w, h]` boxes cover together.
fn text_line(text: String, words: &[[f64; 4]], (w, h): (f64, f64)) -> Option<TextLine> {
    let first = words.first()?;
    let (mut left, mut top, mut right, mut bottom) = (first[0], first[1], first[0], first[1]);
    for [x, y, ww, wh] in words {
        left = left.min(*x);
        top = top.min(*y);
        right = right.max(x + ww);
        bottom = bottom.max(y + wh);
    }
    (!text.trim().is_empty()).then_some(TextLine {
        text,
        x: left / w,
        y: top / h,
        w: (right - left) / w,
        h: (bottom - top) / h,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_covers_its_words_and_is_normalised() {
        let words = [[10.0, 20.0, 30.0, 10.0], [50.0, 18.0, 20.0, 14.0]];
        let line = text_line("Hello there".into(), &words, (100.0, 200.0)).unwrap();
        assert_eq!(line, TextLine { text: "Hello there".into(), x: 0.1, y: 0.09, w: 0.6, h: 0.07 });
        assert!(text_line("x".into(), &[], (1.0, 1.0)).is_none());
        assert!(text_line(" ".into(), &words, (1.0, 1.0)).is_none());
    }

    #[test]
    fn a_large_image_is_scaled_to_what_the_recogniser_takes() {
        assert_eq!(fit(RgbaImage::new(400, 100), 200).dimensions(), (200, 50));
        assert_eq!(fit(RgbaImage::new(150, 100), 200).dimensions(), (150, 100));
    }
}
