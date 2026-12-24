//! Text recognition through the bundled Vision-framework helper (`scripts/ocr.swift`).

use std::path::Path;

use anyhow::{anyhow, bail, Context};

use crate::platform::{TextLine, TextRecognizer};

pub struct Vision;

#[derive(serde::Deserialize)]
struct Output {
    lines: Vec<TextLine>,
}

impl TextRecognizer for Vision {
    fn recognize(&self, path: &Path) -> anyhow::Result<Vec<TextLine>> {
        // Bundled beside the main executable, like the engine.
        let exe = std::env::current_exe()?;
        let helper = exe.parent().ok_or_else(|| anyhow!("no folder for the app"))?.join("glyphio-ocr");
        let out = std::process::Command::new(&helper)
            .arg(path)
            .output()
            .with_context(|| format!("running {}", helper.display()))?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(serde_json::from_slice::<Output>(&out.stdout).context("bad OCR output")?.lines)
    }
}
