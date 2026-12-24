//! Telling browsers from other apps, and cutting a picture of a browser window down to its page.

use super::Shot;

/// Names as the system shows them. A list, because an app built on a browser engine (a chat or
/// code editor) also has a web area, and its window is what a window capture of it should show.
const BROWSERS: &[&str] = &[
    "Safari",
    "Safari Technology Preview",
    "Google Chrome",
    "Google Chrome Beta",
    "Google Chrome Dev",
    "Google Chrome Canary",
    "Chromium",
    "Microsoft Edge",
    "Microsoft Edge Beta",
    "Microsoft Edge Dev",
    "Brave Browser",
    "Vivaldi",
    "Arc",
    "Opera",
    "Opera GX",
    "Opera Internet Browser", // on Windows
    "Opera GX Internet Browser",
    "Firefox",
    "Firefox Developer Edition",
    "Firefox Nightly",
    "LibreWolf",
    "Zen",
    "Zen Browser",
    "Waterfox",
    "Orion",
    "DuckDuckGo",
];

pub fn is_browser(app_name: &str) -> bool {
    BROWSERS.contains(&app_name)
}

/// Cut `shot`, a picture of the window at `window`, down to the page at `page` (both in global
/// points). `None` when the picture is not of that window: its proportions say so.
pub fn crop_to_page(shot: &Shot, window: (f64, f64, f64, f64), page: (f64, f64, f64, f64)) -> Option<Shot> {
    let scale = f64::from(shot.width) / window.2;
    if !(0.5..=4.0).contains(&scale) || (f64::from(shot.height) - window.3 * scale).abs() > 2.0 * scale {
        return None;
    }
    let img = match &shot.png {
        Some(png) => image::load_from_memory(png).ok()?.to_rgba8(),
        None => image::RgbaImage::from_raw(shot.width, shot.height, shot.rgba.clone())?,
    };
    let px = |v: f64| (v * scale).round().max(0.0) as u32;
    let (x, y) = (px(page.0 - window.0), px(page.1 - window.1));
    let right = px(page.0 + page.2 - window.0).min(shot.width);
    let bottom = px(page.1 + page.3 - window.1).min(shot.height);
    if right <= x || bottom <= y {
        return None;
    }
    let cut = image::imageops::crop_imm(&img, x, y, right - x, bottom - y).to_image();
    Some(Shot {
        width: cut.width(),
        height: cut.height(),
        rgba: cut.into_raw(),
        png: None,
        dpr: shot.dpr,
        title: shot.title.clone(),
        browser: shot.browser.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window_shot(w: u32, h: u32, chrome_rows: u32) -> Shot {
        let img = image::RgbaImage::from_fn(w, h, |_, y| {
            image::Rgba(if y < chrome_rows { [255, 0, 0, 255] } else { [0, 0, 255, 255] })
        });
        Shot {
            rgba: img.into_raw(),
            png: None,
            width: w,
            height: h,
            dpr: 2.0,
            title: "Page".into(),
            browser: Default::default(),
        }
    }

    #[test]
    fn the_browsers_own_rows_are_cut_away_at_retina_scale() {
        let shot = window_shot(400, 300, 60); // a 200×150 pt window with 30 pt of toolbar
        let page = crop_to_page(&shot, (10.0, 20.0, 200.0, 150.0), (10.0, 50.0, 200.0, 120.0)).unwrap();
        assert_eq!((page.width, page.height), (400, 240));
        assert!(page.rgba.as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 255, 255]), "a toolbar row is left");
        assert_eq!(page.title, "Page");
    }

    #[test]
    fn a_picture_of_some_other_window_is_left_alone() {
        let shot = window_shot(400, 300, 60);
        assert!(crop_to_page(&shot, (0.0, 0.0, 200.0, 400.0), (0.0, 50.0, 200.0, 120.0)).is_none());
    }

    #[test]
    fn apps_built_on_a_browser_engine_are_not_browsers() {
        assert!(is_browser("Safari") && is_browser("Google Chrome") && is_browser("Firefox"));
        assert!(!is_browser("Slack") && !is_browser("Code") && !is_browser(""));
    }
}
