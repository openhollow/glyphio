//! Page-assisted scrolling: when the browser lets Glyphio run script in the page, scroll it
//! from inside and tidy it for the camera, instead of sending wheel events and inferring
//! everything from pixels.
//!
//! What the page tells us and does that pixels can't:
//!
//! * **Exactly where it is.** The scroll position comes from the page, so every join is
//!   searched a few pixels around a measured distance rather than guessed. Smooth-scroll
//!   scripts, scroll snapping and momentum no longer tear seams, and moving content in the
//!   overlap (a carousel, a video) no longer throws the join off.
//! * **Which element scrolls.** Web apps often pin the document and scroll an inner panel;
//!   the script finds the panel under the middle of the viewport and scrolls that.
//! * **What is pinned to the viewport.** Fixed elements (chat bubbles, cookie bars, "back to
//!   top" buttons, headers) are hidden after the first frame, so each appears at most once:
//!   a fixed header at the top of the first frame, nothing that floats over content. Sticky
//!   elements are let go into the flow (`position: relative`) so they appear once, in place.
//! * **When images have arrived.** After each scroll the capture waits, briefly, for images
//!   in view that are still loading.
//!
//! Everything the script changes is put back when the capture ends, however it ends.

use std::time::{Duration, Instant};

use image::RgbaImage;
use serde::Deserialize;

use super::ScrollDriver;
use crate::platform::{PageScript, Progress};

/// The page-side helper, installed on first use and reused for the rest of the capture.
/// `__CMD__` is replaced by the call to make; every call answers with a JSON string.
const PRELUDE: &str = r#"(function () {
  var g = window.__glyphio;
  if (!g) {
    g = window.__glyphio = { hidden: [], loose: [], el: null, start: 0 };
    var doc = function (e) {
      return e === document.scrollingElement || e === document.documentElement || e === document.body;
    };
    var scrollable = function (e) {
      if (!e || e.nodeType !== 1) return false;
      var o = getComputedStyle(e).overflowY;
      return (o === 'auto' || o === 'scroll' || o === 'overlay') && e.scrollHeight > e.clientHeight + 1;
    };
    g.scroller = function () {
      var root = document.scrollingElement || document.documentElement;
      if (root.scrollHeight > root.clientHeight + 1 && getComputedStyle(root).overflowY !== 'hidden'
          && (!document.body || getComputedStyle(document.body).overflowY !== 'hidden')) return root;
      var e = document.elementFromPoint(innerWidth / 2, innerHeight / 2);
      while (e && !doc(e)) { if (scrollable(e)) return e; e = e.parentElement; }
      return root;
    };
    g.state = function () {
      var e = g.el, d = doc(e), vh = d ? innerHeight : e.clientHeight, pending = 0;
      var imgs = document.images;
      for (var i = 0; i < imgs.length && i < 5000; i++) {
        var im = imgs[i];
        if (im.complete) continue;
        var r = im.getBoundingClientRect();
        if (r.bottom > 0 && r.top < innerHeight && r.width > 0) pending++;
      }
      return { y: e.scrollTop, extent: e.scrollHeight, viewport: vh, inner: innerHeight, pending: pending };
    };
    g.prepare = function () {
      g.el = g.scroller();
      g.start = g.el.scrollTop;
      g.behavior = [document.documentElement.style.getPropertyValue('scroll-behavior'),
                    g.el.style.getPropertyValue('scroll-behavior')];
      document.documentElement.style.setProperty('scroll-behavior', 'auto', 'important');
      g.el.style.setProperty('scroll-behavior', 'auto', 'important');
      return g.state();
    };
    g.to = function (y) { g.el.scrollTop = y; return g.state(); };
    g.pin = function (all) {
      var els = document.querySelectorAll('body *');
      for (var i = 0; i < els.length; i++) {
        var e = els[i];
        if (e.__glyphio) continue;
        var p = getComputedStyle(e).position;
        if (p !== 'fixed' && p !== 'sticky') continue;
        if (e.contains(g.el)) continue;
        if (p === 'sticky') {
          g.loose.push([e, e.style.getPropertyValue('position'), e.style.getPropertyPriority('position')]);
          e.style.setProperty('position', 'relative', 'important');
          e.__glyphio = 1;
          continue;
        }
        var r = e.getBoundingClientRect();
        if (!all && r.top <= 1 && r.bottom > 0 && r.height < innerHeight / 3 && r.width > innerWidth / 2) continue;
        g.hidden.push([e, e.style.getPropertyValue('visibility'), e.style.getPropertyPriority('visibility')]);
        e.style.setProperty('visibility', 'hidden', 'important');
        e.__glyphio = 1;
      }
      return g.state();
    };
    g.restore = function () {
      var put = function (list, prop) {
        for (var i = 0; i < list.length; i++) {
          var x = list[i];
          if (x[1]) x[0].style.setProperty(prop, x[1], x[2]); else x[0].style.removeProperty(prop);
          delete x[0].__glyphio;
        }
      };
      put(g.hidden, 'visibility');
      put(g.loose, 'position');
      g.el.scrollTop = g.start;
      var set = function (e, v) { if (v) e.style.setProperty('scroll-behavior', v); else e.style.removeProperty('scroll-behavior'); };
      set(document.documentElement, g.behavior[0]);
      if (g.el !== document.documentElement) set(g.el, g.behavior[1]);
      delete window.__glyphio;
      return { y: 0, extent: 0, viewport: 0, inner: 0, pending: 0 };
    };
  }
  return JSON.stringify(g.__CMD__);
})()"#;

/// What the page reports after every call, in CSS pixels.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub(super) struct PageState {
    pub y: f64,
    pub extent: f64,
    pub viewport: f64,
    /// The window's viewport height, to relate CSS pixels to screen points.
    pub inner: f64,
    /// Images in view still loading.
    pub pending: u32,
}

/// How long to wait, at most, for images in view to finish loading after a scroll.
const IMAGE_WAIT: Duration = Duration::from_millis(1500);
const IMAGE_POLL: Duration = Duration::from_millis(100);
/// Let the page repaint after it was tidied, before the first frame is taken.
const REPAINT: Duration = Duration::from_millis(120);

/// A [`ScrollDriver`] that scrolls and measures through the page and takes pixels from
/// another driver.
pub(super) struct PageDriver<D> {
    pixels: D,
    script: Box<dyn PageScript>,
    /// Screen points per CSS pixel (page zoom), settled from the first state.
    pt_per_css: f64,
    state: PageState,
    /// Whether the fixed elements left in for the first frame have been hidden.
    tidied: bool,
    /// Real waits in a capture; none under test.
    wait: fn(Duration),
}

impl<D: ScrollDriver> PageDriver<D> {
    /// Take over scrolling for the region `rect` (points) through `script`. `None`, with the
    /// page left as it was, when the page doesn't answer sensibly.
    pub fn begin(pixels: D, script: Box<dyn PageScript>, rect: (f64, f64, f64, f64)) -> Option<Self> {
        Self::begin_with(pixels, script, rect, std::thread::sleep)
    }

    pub fn begin_with(
        pixels: D,
        mut script: Box<dyn PageScript>,
        rect: (f64, f64, f64, f64),
        wait: fn(Duration),
    ) -> Option<Self> {
        let state = match call(&mut *script, "prepare()") {
            Ok(s) if s.inner > 0.0 && s.viewport > 0.0 => s,
            Ok(s) => {
                log::info!("page script: unusable page state {s:?}; using pixels only");
                let _ = call(&mut *script, "restore()");
                return None;
            }
            Err(e) => {
                log::info!("page script: prepare failed ({e:#}); using pixels only");
                return None;
            }
        };
        let mut driver = Self {
            pixels,
            script,
            pt_per_css: rect.3 / state.inner,
            state,
            tidied: false,
            wait,
        };
        // Sticky elements let go and floating ones hidden, but a header across the top kept:
        // the first frame is the top of the page, header and all.
        match driver.call("pin(false)") {
            Ok(s) => driver.state = s,
            Err(e) => log::info!("page script: could not tidy the page ({e:#})"),
        }
        (driver.wait)(REPAINT);
        Some(driver)
    }

    fn call(&mut self, cmd: &str) -> anyhow::Result<PageState> {
        call(&mut *self.script, cmd)
    }

    fn progress_now(&self) -> Option<Progress> {
        let s = self.state;
        let k = self.pt_per_css;
        (s.extent >= s.viewport).then_some(Progress { offset: s.y * k, extent: s.extent * k, viewport: s.viewport * k })
    }
}

fn call(script: &mut dyn PageScript, cmd: &str) -> anyhow::Result<PageState> {
    let answer = script.run(&PRELUDE.replace("__CMD__", cmd))?;
    serde_json::from_str(&answer).map_err(|e| anyhow::anyhow!("page answered {answer:?}: {e}"))
}

impl<D: ScrollDriver> ScrollDriver for PageDriver<D> {
    fn capture(&mut self, rect: (f64, f64, f64, f64)) -> anyhow::Result<(RgbaImage, f64)> {
        self.pixels.capture(rect)
    }

    /// Wheel-sized steps are not how this driver moves (the loop calls
    /// [`ScrollDriver::scroll_by`]); taken as image pixels at 1x if anything asks.
    fn scroll(&mut self, delta: i32) -> anyhow::Result<()> {
        self.scroll_by(delta, 1.0)
    }

    fn scroll_by(&mut self, delta_px: i32, dpr: f64) -> anyhow::Result<()> {
        if !self.tidied {
            // The first frame is in: from now on nothing pinned to the viewport belongs.
            self.state = self.call("pin(true)")?;
            self.tidied = true;
        }
        let css = (-delta_px) as f64 / dpr.max(1.0) / self.pt_per_css;
        let target = (self.state.y + css).round().max(0.0);
        self.state = self.call(&format!("to({target})"))?;
        let deadline = Instant::now() + IMAGE_WAIT;
        while self.state.pending > 0 && Instant::now() < deadline {
            (self.wait)(IMAGE_POLL);
            self.state = self.call("state()")?;
        }
        Ok(())
    }

    fn progress(&mut self, _rect: (f64, f64, f64, f64)) -> Option<Progress> {
        if let Ok(s) = self.call("state()") {
            self.state = s;
        }
        self.progress_now()
    }
}

impl<D> Drop for PageDriver<D> {
    fn drop(&mut self) {
        if let Err(e) = call(&mut *self.script, "restore()") {
            log::info!("page script: could not put the page back ({e:#})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A page that answers the helper's calls: `height` CSS px tall, `inner` CSS px of
    /// viewport, scrolled to `y`. Records each call so tests can see what was asked.
    #[derive(Clone)]
    pub(crate) struct FakePage {
        pub state: Arc<Mutex<(f64, f64, f64)>>, // (y, height, inner)
        pub calls: Arc<Mutex<Vec<String>>>,
        pub pending_after_scroll: Arc<Mutex<u32>>,
    }

    impl FakePage {
        pub fn new(height: f64, inner: f64) -> Self {
            Self {
                state: Arc::new(Mutex::new((0.0, height, inner))),
                calls: Arc::new(Mutex::new(Vec::new())),
                pending_after_scroll: Arc::new(Mutex::new(0)),
            }
        }
        pub fn y(&self) -> f64 {
            self.state.lock().unwrap().0
        }
    }

    impl PageScript for FakePage {
        fn run(&mut self, js: &str) -> anyhow::Result<String> {
            let cmd = js.rsplit("JSON.stringify(g.").next().unwrap().split(')').next().unwrap().to_string() + ")";
            self.calls.lock().unwrap().push(cmd.clone());
            let mut s = self.state.lock().unwrap();
            let mut pending = 0;
            if let Some(arg) = cmd.strip_prefix("to(") {
                let y: f64 = arg.trim_end_matches(')').parse()?;
                s.0 = y.clamp(0.0, s.1 - s.2);
                pending = *self.pending_after_scroll.lock().unwrap();
            } else if cmd == "state()" {
                let mut p = self.pending_after_scroll.lock().unwrap();
                *p = p.saturating_sub(1);
                pending = *p;
            } else if cmd == "restore()" {
                s.0 = 0.0;
            }
            Ok(format!(
                r#"{{"y":{},"extent":{},"viewport":{},"inner":{},"pending":{pending}}}"#,
                s.0, s.1, s.2, s.2
            ))
        }
    }

    struct NoPixels;
    impl ScrollDriver for NoPixels {
        fn capture(&mut self, _: (f64, f64, f64, f64)) -> anyhow::Result<(RgbaImage, f64)> {
            Ok((RgbaImage::new(1, 1), 2.0))
        }
        fn scroll(&mut self, _: i32) -> anyhow::Result<()> {
            panic!("a page-assisted capture never sends wheel events");
        }
    }

    fn no_wait(_: Duration) {}

    #[test]
    fn the_command_reaches_the_page_inside_the_helper() {
        let js = PRELUDE.replace("__CMD__", "to(120)");
        assert!(js.contains("JSON.stringify(g.to(120))"));
        assert!(!js.contains("__CMD__"));
    }

    #[test]
    fn scrolling_moves_the_page_by_the_asked_distance_in_css_pixels() {
        // A page at 125% zoom: 600 pt of region show 480 CSS px.
        let page = FakePage::new(4000.0, 480.0);
        let mut d = PageDriver::begin_with(NoPixels, Box::new(page.clone()), (0.0, 0.0, 800.0, 600.0), no_wait)
            .expect("attached");
        // 360 pt down at 2x is 720 px of image; that is 288 CSS px at 1.25 pt per CSS px.
        d.scroll_by(-720, 2.0).unwrap();
        assert_eq!(page.y(), 288.0);
        let p = d.progress((0.0, 0.0, 800.0, 600.0)).unwrap();
        assert_eq!((p.offset, p.viewport, p.extent), (360.0, 600.0, 5000.0));
    }

    #[test]
    fn floating_elements_go_after_the_first_frame_and_everything_is_put_back() {
        let page = FakePage::new(4000.0, 600.0);
        {
            let mut d = PageDriver::begin_with(NoPixels, Box::new(page.clone()), (0.0, 0.0, 800.0, 600.0), no_wait)
                .unwrap();
            d.scroll_by(-720, 2.0).unwrap();
            d.scroll_by(-720, 2.0).unwrap();
        }
        let calls = page.calls.lock().unwrap().clone();
        assert_eq!(calls, ["prepare()", "pin(false)", "pin(true)", "to(360)", "to(720)", "restore()"]);
        assert_eq!(page.y(), 0.0);
    }

    #[test]
    fn a_scroll_waits_for_images_in_view_to_load() {
        let page = FakePage::new(4000.0, 600.0);
        *page.pending_after_scroll.lock().unwrap() = 3;
        let mut d = PageDriver::begin_with(NoPixels, Box::new(page.clone()), (0.0, 0.0, 800.0, 600.0), no_wait)
            .unwrap();
        d.scroll_by(-720, 2.0).unwrap();
        let states = page.calls.lock().unwrap().iter().filter(|c| *c == "state()").count();
        assert_eq!(states, 3);
    }

    struct Broken;
    impl PageScript for Broken {
        fn run(&mut self, _: &str) -> anyhow::Result<String> {
            anyhow::bail!("Allow JavaScript from Apple Events is off")
        }
    }

    #[test]
    fn a_page_that_will_not_answer_leaves_the_capture_to_pixels() {
        assert!(PageDriver::begin_with(NoPixels, Box::new(Broken), (0.0, 0.0, 800.0, 600.0), no_wait).is_none());
    }
}
