//! Text recognition with `tesseract`, which every distribution packages. It is not bundled: its
//! language data is large and the user's own install has the languages they read.

use std::path::Path;

use anyhow::{anyhow, bail};

use crate::platform::{TextLine, TextRecognizer};

pub struct Tesseract;

impl TextRecognizer for Tesseract {
    fn recognize(&self, path: &Path) -> anyhow::Result<Vec<TextLine>> {
        let (width, height) = image::image_dimensions(path)?;
        // Every installed language at once: a screenshot doesn't say which it is in.
        let langs = std::process::Command::new("tesseract")
            .arg("--list-langs")
            .output()
            .map_err(|_| anyhow!("Install tesseract to select text in captures (the package is usually `tesseract-ocr`)"))?;
        let langs = languages(&String::from_utf8_lossy(&langs.stdout));
        if langs.is_empty() {
            bail!("tesseract has no language data installed (for English, `tesseract-ocr-eng`)");
        }
        let out = std::process::Command::new("tesseract")
            .arg(path)
            .args(["stdout", "-l", &langs, "--psm", "11", "tsv"])
            .output()?;
        if !out.status.success() {
            bail!("tesseract failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(lines(&String::from_utf8_lossy(&out.stdout), f64::from(width), f64::from(height)))
    }
}

/// The installed languages joined the way `-l` takes them, without the orientation data.
fn languages(listing: &str) -> String {
    let names: Vec<&str> = listing.lines().skip(1).map(str::trim).filter(|l| !l.is_empty() && *l != "osd").collect();
    names.join("+")
}

/// Words of tesseract's TSV output gathered into lines, in its reading order.
fn lines(tsv: &str, width: f64, height: f64) -> Vec<TextLine> {
    /// A word this uncertain is usually an icon or a border read as letters.
    const MIN_CONFIDENCE: f64 = 30.0;
    let mut out: Vec<TextLine> = Vec::new();
    let mut open: Option<(String, [f64; 4])> = None; // the line being gathered and its corners
    for row in tsv.lines().skip(1) {
        let cols: Vec<&str> = row.splitn(12, '\t').collect();
        let [level, page, block, par, line, _, left, top, w, h, conf, text] = cols[..] else { continue };
        let text = text.trim();
        if level != "5" || text.is_empty() || conf.parse::<f64>().map_or(true, |c| c < MIN_CONFIDENCE) {
            continue;
        }
        let num = |s: &str| s.parse::<f64>().unwrap_or(0.0);
        let (x0, y0) = (num(left), num(top));
        let (x1, y1) = (x0 + num(w), y0 + num(h));
        let key = [page, block, par, line].join("/");
        match (&mut open, out.last_mut()) {
            (Some((k, b)), Some(last)) if *k == key => {
                *b = [b[0].min(x0), b[1].min(y0), b[2].max(x1), b[3].max(y1)];
                last.text.push(' ');
                last.text.push_str(text);
                (last.x, last.y) = (b[0] / width, b[1] / height);
                (last.w, last.h) = ((b[2] - b[0]) / width, (b[3] - b[1]) / height);
            }
            _ => {
                open = Some((key, [x0, y0, x1, y1]));
                out.push(TextLine {
                    text: text.into(),
                    x: x0 / width,
                    y: y0 / height,
                    w: (x1 - x0) / width,
                    h: (y1 - y0) / height,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_join_into_lines_with_normalised_boxes() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
                   4\t1\t1\t1\t1\t0\t10\t10\t80\t10\t-1\t\n\
                   5\t1\t1\t1\t1\t1\t10\t10\t30\t10\t96.1\tHello\n\
                   5\t1\t1\t1\t1\t2\t50\t8\t40\t12\t95.0\tthere\n\
                   5\t1\t1\t1\t2\t1\t10\t40\t20\t10\t12.0\t|~\n\
                   5\t1\t2\t1\t1\t1\t0\t50\t100\t50\t90.0\tBig";
        let got = lines(tsv, 100.0, 100.0);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], TextLine { text: "Hello there".into(), x: 0.1, y: 0.08, w: 0.8, h: 0.12 });
        assert_eq!(got[1].text, "Big");
    }

    #[test]
    fn every_installed_language_is_used() {
        assert_eq!(languages("List of available languages in \"/usr\" (3):\neng\nfra\nosd\n"), "eng+fra");
        assert_eq!(languages(""), "");
    }
}
