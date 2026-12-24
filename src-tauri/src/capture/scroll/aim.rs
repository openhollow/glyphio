//! Settling where a whole-page capture scrolls, before its first frame: which point of the
//! window takes the wheel to the page itself, and whether to start from the top.
//!
//! A wheel event scrolls whatever is under the pointer. In the middle of a page that is often
//! a code block, a map or a chat panel, and the page never moves. So a small scroll is tried at
//! a few points until the page's own position (the accessibility measure) advances, then put
//! back. Everything here needs that measure; without it the capture scrolls at the centre, as
//! it always did.

use std::time::Duration;

use super::{dispatch_scroll, LoopControl, ScrollDriver};
use crate::platform::{Progress, Rect};

/// No point of the window scrolled the page.
pub const NO_SCROLLER: &str = "Couldn't find the part of this window that scrolls. Use Scrolling Area instead and drag over it.";

/// Where to try, as fractions of the region: the middle, then the page's margins, which nested
/// panels rarely reach.
const POINTS: [(f64, f64); 7] =
    [(0.5, 0.5), (0.5, 0.2), (0.5, 0.85), (0.2, 0.5), (0.8, 0.5), (0.04, 0.5), (0.96, 0.5)];
/// The trial scroll, in wheel pixels: enough to be sure of, small enough to go unnoticed.
const TRIAL: i32 = 40;
/// Movement (points) that counts as the page having scrolled, past rounding.
const MOVED: f64 = 1.0;
/// Reading the measure after a scroll: browsers animate, and publish the result a little later.
const READ_EVERY: Duration = Duration::from_millis(80);
const READS: usize = 6;
/// Scrolls towards a target before giving up on reaching it.
const SEEK_STEPS: usize = 400;

/// Point the wheel at something that scrolls the page. `Ok(false)` when nothing does.
/// Does nothing when there is no measure, or no distance left to scroll.
pub(super) fn find_scroller<D: ScrollDriver, C: LoopControl>(
    driver: &mut D,
    ctl: &mut C,
    rect: Rect,
) -> anyhow::Result<bool> {
    for (fx, fy) in POINTS {
        driver.aim((rect.0 + rect.2 * fx, rect.1 + rect.3 * fy));
        let Some(before) = driver.progress(rect) else { continue };
        if before.at_end() {
            return Ok(true);
        }
        dispatch_scroll(driver, -TRIAL)?;
        if let Some(after) = moved_from(driver, ctl, rect, before) {
            log::info!("scrolling capture: scrolling at ({fx}, {fy}) of the region");
            let gain = (after.offset - before.offset).abs() / f64::from(TRIAL);
            seek(driver, ctl, rect, before.offset, gain)?;
            return Ok(true);
        }
        // Whatever did move there is put back.
        dispatch_scroll(driver, TRIAL)?;
        ctl.rest(READ_EVERY);
    }
    // A platform with no measure anywhere is not a page without a scroller.
    driver.aim((rect.0 + rect.2 / 2.0, rect.1 + rect.3 / 2.0));
    Ok(driver.progress(rect).is_none())
}

/// Scroll to the top. Returns where the page was, to go back to afterwards; `None` when it was
/// at the top already or nobody can tell.
pub(super) fn to_top<D: ScrollDriver, C: LoopControl>(
    driver: &mut D,
    ctl: &mut C,
    rect: Rect,
) -> anyhow::Result<Option<f64>> {
    let Some(start) = driver.progress(rect).filter(|p| p.offset > MOVED) else {
        return Ok(None);
    };
    seek(driver, ctl, rect, 0.0, 1.0)?;
    Ok(Some(start.offset))
}

/// Scroll until the page is within a point of `target`, correcting from what each scroll
/// actually did (`gain`: points moved per wheel pixel, as first guessed). Not interrupted by
/// Escape: it puts the page where it belongs.
pub(super) fn seek<D: ScrollDriver, C: LoopControl>(
    driver: &mut D,
    ctl: &mut C,
    rect: Rect,
    target: f64,
    mut gain: f64,
) -> anyhow::Result<()> {
    let mut stuck = 0;
    for _ in 0..SEEK_STEPS {
        let Some(now) = driver.progress(rect) else { return Ok(()) };
        let left = target - now.offset;
        if left.abs() <= MOVED {
            return Ok(());
        }
        // A few screens at a time, so a long page still takes one smooth trip.
        let wheel = -(left / gain).clamp(-now.viewport * 4.0, now.viewport * 4.0).round() as i32;
        if wheel == 0 {
            return Ok(());
        }
        dispatch_scroll(driver, wheel)?;
        match moved_from(driver, ctl, rect, now) {
            Some(after) => {
                stuck = 0;
                let did = (after.offset - now.offset).abs() / f64::from(wheel.abs());
                // Reaching either end of the page says nothing about the wheel.
                if after.offset > MOVED && !after.at_end() && did > 0.05 {
                    gain = did;
                }
            }
            None => stuck += 1,
        }
        if stuck == 3 {
            return Ok(());
        }
    }
    Ok(())
}

/// Wait for the measure to leave `from` and come to rest. `None` when it stayed.
fn moved_from<D: ScrollDriver, C: LoopControl>(
    driver: &mut D,
    ctl: &mut C,
    rect: Rect,
    from: Progress,
) -> Option<Progress> {
    let mut last = from;
    for _ in 0..READS {
        ctl.rest(READ_EVERY);
        let Some(now) = driver.progress(rect) else { continue };
        let resting = (now.offset - last.offset).abs() <= 0.5;
        last = now;
        if resting && (now.offset - from.offset).abs() > MOVED {
            return Some(now);
        }
    }
    ((last.offset - from.offset).abs() > MOVED).then_some(last)
}

#[cfg(test)]
mod tests {
    use image::RgbaImage;

    use super::super::{capture_with_driver, Job, StopReason, DEFAULT_MAX_HEIGHT_PT};
    use super::*;

    const RECT: Rect = (100.0, 50.0, 64.0, 200.0);

    /// A tall page with panels that swallow the wheel, and a pointer that decides who gets it.
    struct Site {
        page: RgbaImage,
        offset: f64,
        /// `(x0, x1, y0, y1)` of the region that scroll themselves instead of the page.
        panels: Vec<(f64, f64, f64, f64)>,
        panel_offset: f64,
        pointer: (f64, f64),
        /// Points the page moves per wheel pixel.
        gain: f64,
        measured: bool,
    }

    impl Site {
        fn new(height: u32) -> Self {
            let page = RgbaImage::from_fn(RECT.2 as u32, height, |x, y| {
                let v = ((x * 11 + y * 17) % 251) as u8;
                image::Rgba([v, (y % 256) as u8, (y / 256) as u8, 255])
            });
            let pointer = (RECT.0 + RECT.2 / 2.0, RECT.1 + RECT.3 / 2.0);
            Self { page, offset: 0.0, panels: vec![], panel_offset: 0.0, pointer, gain: 1.0, measured: true }
        }

        fn job(&self) -> Job {
            Job { max_height_pt: DEFAULT_MAX_HEIGHT_PT, find_scroller: true, from_top: true, ..Job::new(RECT) }
        }
    }

    impl ScrollDriver for Site {
        fn capture(&mut self, _: Rect) -> anyhow::Result<(RgbaImage, f64)> {
            let (w, h) = (self.page.width(), RECT.3 as u32);
            Ok((image::imageops::crop_imm(&self.page, 0, self.offset.round() as u32, w, h).to_image(), 1.0))
        }
        fn scroll(&mut self, delta: i32) -> anyhow::Result<()> {
            let (x, y) = ((self.pointer.0 - RECT.0) / RECT.2, (self.pointer.1 - RECT.1) / RECT.3);
            if self.panels.iter().any(|p| x >= p.0 && x <= p.1 && y >= p.2 && y <= p.3) {
                self.panel_offset = (self.panel_offset - f64::from(delta)).max(0.0);
            } else {
                let end = f64::from(self.page.height()) - RECT.3;
                self.offset = (self.offset - f64::from(delta) * self.gain).clamp(0.0, end);
            }
            Ok(())
        }
        fn aim(&mut self, point: (f64, f64)) {
            self.pointer = point;
        }
        fn progress(&mut self, _: Rect) -> Option<Progress> {
            self.measured.then(|| Progress {
                offset: self.offset,
                extent: f64::from(self.page.height()),
                viewport: RECT.3,
            })
        }
    }

    #[test]
    fn a_page_with_a_large_nested_scroller_at_the_centre_scrolls_the_page() {
        let mut site = Site::new(900);
        site.panels = vec![(0.1, 0.9, 0.1, 0.9)];
        let job = site.job();
        let out = capture_with_driver(job, &mut site).unwrap();
        assert_eq!(out.reason, StopReason::ReachedEnd);
        assert_eq!(out.shot.height, 900, "the whole page, from its first row");
        assert_eq!(site.panel_offset, 0.0, "the panel tried first was put back");
    }

    #[test]
    fn a_page_nothing_scrolls_says_to_drag_a_region() {
        let mut site = Site::new(900);
        site.panels = vec![(0.0, 1.0, 0.0, 1.0)];
        let job = site.job();
        let error = capture_with_driver(job, &mut site).err().expect("must not return one screenful");
        assert_eq!(error.to_string(), NO_SCROLLER);
    }

    #[test]
    fn starting_from_the_top_takes_the_whole_page_and_goes_back() {
        for gain in [1.0, 0.5, 2.0] {
            let mut site = Site::new(1500);
            site.offset = 700.0;
            site.gain = gain;
            let job = site.job();
            let out = capture_with_driver(job, &mut site).unwrap();
            if gain == 1.0 {
                assert_eq!(out.shot.height, 1500, "gain {gain}");
            }
            assert!((site.offset - 700.0).abs() <= 2.0, "back at {} with gain {gain}", site.offset);
        }
    }

    #[test]
    fn without_starting_from_the_top_the_capture_begins_where_the_page_is() {
        let mut site = Site::new(900);
        site.offset = 300.0;
        let job = Job { from_top: false, ..site.job() };
        let out = capture_with_driver(job, &mut site).unwrap();
        assert_eq!(out.shot.height, 600);
    }

    #[test]
    fn a_window_with_no_measure_is_captured_at_the_centre_as_before() {
        let mut site = Site::new(900);
        site.measured = false;
        let job = site.job();
        let out = capture_with_driver(job, &mut site).unwrap();
        assert_eq!(out.shot.height, 900);
        assert_eq!(site.pointer, (RECT.0 + RECT.2 / 2.0, RECT.1 + RECT.3 / 2.0));
    }

    #[test]
    fn a_panel_that_slides_under_the_pointer_mid_capture_is_left_for_another_point() {
        /// Grows a panel under the pointer once the page has scrolled past a point.
        struct Late(Site);
        impl ScrollDriver for Late {
            fn capture(&mut self, r: Rect) -> anyhow::Result<(RgbaImage, f64)> {
                if self.0.offset > 200.0 {
                    self.0.panels = vec![(0.3, 0.7, 0.3, 0.7)];
                }
                let (mut img, dpr) = self.0.capture(r)?;
                // The panel's own scrolling shows in the pixels.
                let shade = (self.0.panel_offset as u32 % 200) as u8;
                if shade > 0 {
                    for p in img.pixels_mut().take(6000) {
                        p.0[0] = p.0[0].wrapping_add(shade);
                    }
                }
                Ok((img, dpr))
            }
            fn scroll(&mut self, d: i32) -> anyhow::Result<()> {
                self.0.scroll(d)
            }
            fn aim(&mut self, p: (f64, f64)) {
                self.0.aim(p)
            }
            fn progress(&mut self, r: Rect) -> Option<Progress> {
                self.0.progress(r)
            }
        }
        let mut site = Late(Site::new(1200));
        let job = site.0.job();
        let out = capture_with_driver(job, &mut site).unwrap();
        assert_eq!(out.reason, StopReason::ReachedEnd);
        assert_eq!(out.shot.height, 1200);
    }
}
