//! Settling where a whole-page capture scrolls, before its first frame: which point of the
//! window takes the wheel to the page itself, and whether to start from the top.
//!
//! A wheel event scrolls whatever is under the pointer. In the middle of a page that is often
//! a code block, a map or a chat panel, and the page never moves. So a small scroll is tried at
//! a few points until the page's own position (the accessibility measure) advances, then put
//! back. Where there is no measure, or it describes the window instead of the page (Chrome can
//! do that), the pixels decide: whichever point moves the largest part of the window.

use std::time::Duration;

use image::RgbaImage;

use super::{dispatch_scroll, settled_frame, LoopControl, ScrollDriver};
use crate::platform::{Progress, Rect};

/// No point of the window scrolled the page.
pub const NO_SCROLLER: &str = "Couldn't find the part of this window that scrolls. Use Scrolling Area instead and drag over it.";

/// Where to try, as fractions of the region: the middle, then the page's margins, which nested
/// panels rarely reach.
const POINTS: [(f64, f64); 7] =
    [(0.5, 0.5), (0.5, 0.2), (0.5, 0.85), (0.2, 0.5), (0.8, 0.5), (0.04, 0.5), (0.96, 0.5)];
/// The trial scroll, in wheel pixels: enough to be sure of, small enough to go unnoticed.
const TRIAL: i32 = 40;
/// Where to try when only pixels can tell: the margins first, since a panel further in may move
/// under them later in the capture and nothing would show it. The middle is for pages with side
/// bars that scroll on their own.
const PIXEL_POINTS: [(f64, f64); 5] = [(0.96, 0.5), (0.04, 0.5), (0.5, 0.5), (0.5, 0.2), (0.5, 0.85)];
/// This much of the window moving is the page, whatever other points would do.
const MOST: f64 = 0.85;
/// Less than this much of the window changing after a scroll is not the page: a blinking cursor.
const STILL: f64 = 0.05;
/// A later point has to move this many times more to be preferred.
const CLEARLY_MORE: f64 = 1.1;
/// Movement (points) that counts as the page having scrolled, past rounding.
const MOVED: f64 = 1.0;
/// Reading the measure after a scroll: browsers animate, and publish the result a little later.
const READ_EVERY: Duration = Duration::from_millis(80);
const READS: usize = 6;
/// Scrolls towards a target before giving up on reaching it.
const SEEK_STEPS: usize = 400;

/// Point the wheel at something that scrolls the page. `Ok(false)` when nothing does.
pub(super) fn find_scroller<D: ScrollDriver, C: LoopControl>(
    driver: &mut D,
    ctl: &mut C,
    rect: Rect,
) -> anyhow::Result<bool> {
    let centre = (rect.0 + rect.2 / 2.0, rect.1 + rect.3 / 2.0);
    driver.aim(centre);
    let measure = driver.progress(rect);
    if usable(measure).is_none() {
        log::info!("scrolling capture: no use in the measured position ({measure:?}); going by pixels");
        return find_by_pixels(driver, ctl, rect).map(|()| true);
    }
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
    driver.aim(centre);
    Ok(false)
}

/// Aim at the point whose scrolling moves the largest part of the window; the centre when none
/// moves anything.
fn find_by_pixels<D: ScrollDriver, C: LoopControl>(driver: &mut D, ctl: &mut C, rect: Rect) -> anyhow::Result<()> {
    let at = |(fx, fy): (f64, f64)| (rect.0 + rect.2 * fx, rect.1 + rect.3 * fy);
    let mut best = ((0.5, 0.5), 0.0);
    for (i, point) in PIXEL_POINTS.into_iter().enumerate() {
        // Both margins and the middle are compared; the rest is for when none of them moved.
        if i >= 3 && best.1 > 0.0 {
            break;
        }
        driver.aim(at(point));
        let mut share = 0.0;
        // Down, or up when the page is at its end already.
        for trial in [-TRIAL, TRIAL] {
            let Some((before, _)) = settled_frame(driver, ctl, rect)? else { return Ok(()) };
            dispatch_scroll(driver, trial)?;
            let after = settled_frame(driver, ctl, rect)?;
            share = after.as_ref().map_or(0.0, |(after, _)| moved_share(&before, after));
            // What moved is put back. What didn't was at its end, and would move now.
            if share > 0.0 || after.is_none() {
                dispatch_scroll(driver, -trial)?;
            }
            if after.is_none() {
                return Ok(());
            }
            if share > 0.0 {
                break;
            }
        }
        if share > best.1 * CLEARLY_MORE {
            best = (point, share);
        }
        if share >= MOST {
            break;
        }
    }
    let (point, share) = best;
    log::info!("scrolling capture: scrolling at {point:?} of the region, which moves {:.0}% of it", share * 100.0);
    driver.aim(at(point));
    ctl.rest(READ_EVERY);
    Ok(())
}

/// The share of the picture inside the smallest box around everything that changed.
fn moved_share(a: &RgbaImage, b: &RgbaImage) -> f64 {
    if a.dimensions() != b.dimensions() {
        return 0.0;
    }
    let (w, h) = a.dimensions();
    let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
    for y in (0..h).step_by(4) {
        for x in (0..w).step_by(4) {
            let (p, q) = (a.get_pixel(x, y), b.get_pixel(x, y));
            if (0..3).any(|i| p[i].abs_diff(q[i]) > 16) {
                (x0, x1) = (x0.min(x), x1.max(x + 4));
                (y0, y1) = (y0.min(y), y1.max(y + 4));
            }
        }
    }
    if x1 <= x0 {
        return 0.0;
    }
    f64::from((x1.min(w) - x0) * (y1.min(h) - y0)) / f64::from(w * h)
}

/// Where the page was before the capture took it to its top, in points from there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Start {
    Measured(f64),
    /// Added up from the scrolls it took, so right to within a screen.
    Counted(f64),
}

/// A measured position that says something about the page, not only about its window: one at the
/// start and the end at once may be either.
fn usable(measure: Option<Progress>) -> Option<Progress> {
    measure.filter(|p| !p.at_end() || p.offset > MOVED)
}

/// Scroll to the top. Returns where the page was, to go back to afterwards.
pub(super) fn to_top<D: ScrollDriver, C: LoopControl>(
    driver: &mut D,
    ctl: &mut C,
    rect: Rect,
) -> anyhow::Result<Start> {
    if let Some(start) = usable(driver.progress(rect)) {
        seek(driver, ctl, rect, 0.0, 1.0)?;
        return Ok(Start::Measured(start.offset));
    }
    // Two screens at a time until a scroll changes next to nothing.
    let step = rect.3 * 2.0;
    let mut moves = 0;
    let mut here = settled_frame(driver, ctl, rect)?;
    while let Some((before, _)) = here.take() {
        if moves == SEEK_STEPS {
            break;
        }
        dispatch_scroll(driver, step.round() as i32)?;
        here = settled_frame(driver, ctl, rect)?;
        if here.as_ref().is_none_or(|(after, _)| moved_share(&before, after) < STILL) {
            break;
        }
        moves += 1;
    }
    // The last of them stopped somewhere along its way.
    Ok(Start::Counted((f64::from(moves as u32) - 0.5).max(0.0) * step))
}

/// Put the page back where [`to_top`] found it, `at` being where the capture left it.
pub(super) fn go_back<D: ScrollDriver, C: LoopControl>(
    driver: &mut D,
    ctl: &mut C,
    rect: Rect,
    start: Start,
    at: Option<f64>,
) -> anyhow::Result<()> {
    match start {
        Start::Measured(offset) => seek(driver, ctl, rect, offset, 1.0),
        // After a failure nobody knows where the page is, so it is left there.
        Start::Counted(offset) => at.map_or(Ok(()), |at| dispatch_scroll(driver, (at - offset).round() as i32)),
    }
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

    /// What a browser window looks like at one pixel per point: bands with a label and a fixed
    /// header, a scroll bar down the right, a panel in the middle that scrolls by itself, and
    /// the window's rounded corners. The position it reports is the window's own, as Chrome's is.
    struct Browser {
        offset: i64,
        panel_offset: i64,
        panel: Option<(u32, u32, u32, u32)>,
        pointer: (f64, f64),
        reports_window: bool,
    }

    const WINDOW: Rect = (0.0, 0.0, 1200.0, 779.0);
    const PAGE_H: i64 = 6060;
    const BAR: u32 = 15;

    impl Browser {
        fn new(panel: Option<(u32, u32, u32, u32)>, reports_window: bool) -> Self {
            Self { offset: 0, panel_offset: 0, panel, pointer: (600.0, 390.0), reports_window }
        }

        /// The page alone, as it should come out.
        fn page(x: u32, y: i64, panel: Option<(u32, u32, u32, u32)>, panel_offset: i64) -> [u8; 3] {
            if y < 60 {
                return if (100..180).contains(&x) && (20..40).contains(&y) { [255; 3] } else { [20, 30, 60] };
            }
            if let Some((px, py, pw, ph)) = panel {
                if x >= px && x < px + pw && y >= i64::from(py) && y < i64::from(py + ph) {
                    let line = y - i64::from(py) + panel_offset;
                    let ink = line % 20 < 10 && i64::from(x - px) < 40 + (line / 20 * 37) % 300;
                    return if ink { [40, 40, 40] } else { [250, 250, 240] };
                }
            }
            let (band, row) = ((y - 60) / 150, (y - 60) % 150);
            // A small label of upright strokes, different in every band: moved by one row it
            // changes only a few dozen pixels.
            if (20..34).contains(&row) && (40..90).contains(&x) && i64::from(x) * (band + 3) / 7 % 5 < 2 {
                return [0; 3];
            }
            [(band * 37 % 200) as u8 + 40, (band * 71 % 200) as u8 + 40, (band * 13 % 200) as u8 + 40]
        }
    }

    impl ScrollDriver for Browser {
        fn capture(&mut self, _: Rect) -> anyhow::Result<(RgbaImage, f64)> {
            let (w, h) = (WINDOW.2 as u32, WINDOW.3 as u32);
            let thumb = (i64::from(h) * i64::from(h) / PAGE_H, self.offset * i64::from(h) / PAGE_H);
            Ok((RgbaImage::from_fn(w, h, |x, y| {
                let (right, below) = (w - 1 - x.min(w - 1), h - 1 - y);
                let side = x.min(right);
                let corner = side < 12 && below < 12 && (12 - side).pow(2) + (12 - below).pow(2) > 144;
                let c = if corner {
                    [30, 30, 30]
                } else if right < BAR {
                    let on = i64::from(y) >= thumb.1 + 2 && i64::from(y) < thumb.1 + thumb.0 - 2;
                    if right == BAR - 1 {
                        [230; 3]
                    } else if on && (3..11).contains(&right) {
                        [190; 3]
                    } else {
                        [250; 3]
                    }
                } else if y < 60 {
                    Self::page(x, i64::from(y), None, 0) // fixed
                } else {
                    Self::page(x, i64::from(y) + self.offset, self.panel, self.panel_offset)
                };
                image::Rgba([c[0], c[1], c[2], 255])
            }), 1.0))
        }
        fn scroll(&mut self, delta: i32) -> anyhow::Result<()> {
            let (x, y) = (self.pointer.0 as u32, self.pointer.1 as i64 + self.offset);
            let by = -i64::from(delta);
            match self.panel {
                Some((px, py, pw, ph)) if x >= px && x < px + pw && y >= i64::from(py) && y < i64::from(py + ph) => {
                    self.panel_offset = (self.panel_offset + by).clamp(0, 1200);
                }
                _ => self.offset = (self.offset + by).clamp(0, PAGE_H - WINDOW.3 as i64),
            }
            Ok(())
        }
        fn aim(&mut self, point: (f64, f64)) {
            self.pointer = point;
        }
        fn progress(&mut self, _: Rect) -> Option<Progress> {
            self.reports_window.then_some(Progress { offset: 0.0, extent: WINDOW.3, viewport: WINDOW.3 })
        }
    }

    #[test]
    fn without_a_measured_position_the_page_is_captured_whole_around_a_panel() {
        let panel = Some((200, 150, 800, 500));
        for (panel, reports_window, start) in [(None, true, 0), (panel, false, PAGE_H - 779)] {
            let mut browser = Browser::new(panel, reports_window);
            browser.offset = start;
            let job = Job { find_scroller: true, from_top: true, ..Job::new(WINDOW) };
            let out = capture_with_driver(job, &mut browser).unwrap();
            let case = format!("panel {}, reports its window {reports_window}", panel.is_some());
            assert_eq!(out.reason, StopReason::ReachedEnd, "{case}");
            assert_eq!(browser.panel_offset, 0, "{case}");
            assert!((browser.offset - start).abs() <= WINDOW.3 as i64, "{case}: left at {}", browser.offset);
            assert_eq!((out.shot.width, out.shot.height), (1200 - BAR, PAGE_H as u32), "{case}");
            let got = image::load_from_memory(out.shot.png.as_ref().unwrap()).unwrap().to_rgba8();
            for (x, y, p) in got.enumerate_pixels() {
                if y >= PAGE_H as u32 - 12 && x < 12 {
                    continue; // the last frame's corner, which nothing shows the page behind
                }
                assert_eq!(p.0[..3], Browser::page(x, i64::from(y), panel, 0), "{case}: ({x}, {y})");
            }
        }
    }

    #[test]
    fn an_unmeasured_app_with_a_side_bar_on_each_side_scrolls_the_middle() {
        let mut site = Site::new(900);
        site.measured = false;
        site.panels = vec![(0.0, 0.1, 0.0, 1.0), (0.9, 1.0, 0.0, 1.0)];
        let job = site.job();
        let out = capture_with_driver(job, &mut site).unwrap();
        assert_eq!(out.shot.height, 900);
        assert_eq!(site.pointer, (RECT.0 + RECT.2 / 2.0, RECT.1 + RECT.3 / 2.0));
        assert_eq!(site.panel_offset, 0.0, "the side bars were put back");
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
