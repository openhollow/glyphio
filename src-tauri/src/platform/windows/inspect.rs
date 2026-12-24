//! What UI Automation knows about the page in a browser: where it is, how far it is scrolled,
//! its address. Browsers build that tree when first asked, and drop it once nobody asks.

use std::cell::OnceCell;
use std::time::{Duration, Instant};

use windows::core::{Interface, BSTR};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;

use super::{screen, window_list};
use crate::platform::titles::{is_web_address, split_window_title};
use crate::platform::{BrowserMeta, PageGeometry, Progress, Rect};

/// How long one question to another app may take, so a hung one cannot hang a capture.
const PATIENCE_MS: u32 = 1500;
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Make this thread able to use COM and WinRT. Every thread that comes here is a worker with no
/// message loop, so the multithreaded kind is right; one already set up otherwise stays so.
pub fn join_com() {
    thread_local!(static JOINED: OnceCell<()> = const { OnceCell::new() });
    JOINED.with(|j| {
        j.get_or_init(|| {
            // SAFETY: balanced by thread exit; a refusal means COM is already usable here.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        });
    });
}

fn automation() -> Option<IUIAutomation> {
    join_com();
    // SAFETY: COM is ready on this thread; the timeouts are plain setters.
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
            .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
            .ok()?;
        if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
            let _ = uia2.SetConnectionTimeout(PATIENCE_MS);
            let _ = uia2.SetTransactionTimeout(PATIENCE_MS);
        }
        Some(uia)
    }
}

fn bounds(el: &IUIAutomationElement) -> Option<Rect> {
    // SAFETY: a call on a live COM object.
    let a = screen::area(&unsafe { el.CurrentBoundingRectangle() }.ok()?);
    let ((x, y), (w, h)) = screen::bounds(&a);
    (!a.is_empty()).then_some((x, y, w, h))
}

/// The page itself: browsers publish it as a document whose value is its address. Word
/// processors publish documents too, but without a web address.
fn web_document(uia: &IUIAutomation, window: HWND) -> Option<(IUIAutomationElement, String)> {
    // SAFETY: calls on live COM objects.
    unsafe {
        let root = uia.ElementFromHandle(window).ok()?;
        let is_document = uia
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0))
            .ok()?;
        // The first in tree order: the page comes before the frames inside it.
        let doc = root.FindFirst(TreeScope_Descendants, &is_document).ok()?;
        let address = doc
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .and_then(|v| v.CurrentValue())
            .unwrap_or_else(|_| BSTR::new())
            .to_string();
        let of_browser = doc.CurrentFrameworkId().is_ok_and(|f| f == "Chrome" || f == "Gecko");
        (of_browser || is_web_address(&address)).then_some((doc, address))
    }
}

fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let (left, top) = (a.0.max(b.0), a.1.max(b.1));
    let (right, bottom) = ((a.0 + a.2).min(b.0 + b.2), (a.1 + a.3).min(b.1 + b.3));
    (right > left && bottom > top).then_some((left, top, right - left, bottom - top))
}

/// Chromium-based apps draw into windows of these classes; Firefox into its own.
fn may_have_a_page(window: HWND) -> bool {
    let class = window_list::class(window);
    class.starts_with("Chrome_WidgetWin") || class == "MozillaWindowClass"
}

pub fn page_geometry(pid: i32, window: Option<Rect>, budget: Duration) -> Option<PageGeometry> {
    let _aware = screen::aware();
    let hwnd = window_list::window_of(pid, window)?;
    let ((x, y), (w, h)) = screen::bounds(&window_list::frame(hwnd)?);
    let window = (x, y, w, h);
    let none = PageGeometry { window, web_visible: None, tree_still_building: false };
    let Some(uia) = automation() else { return Some(none) };
    let deadline = Instant::now() + budget;
    loop {
        let web = web_document(&uia, hwnd).and_then(|(doc, _)| bounds(&doc)).and_then(|b| overlap(b, window));
        if web.is_some() {
            return Some(PageGeometry { web_visible: web, ..none });
        }
        // Only a browser is worth waiting for: its tree starts being built by being asked.
        if !may_have_a_page(hwnd) {
            return Some(none);
        }
        if Instant::now() >= deadline {
            return Some(PageGeometry { tree_still_building: true, ..none });
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

pub fn browser_meta(pid: i32, app_name: &str) -> BrowserMeta {
    let mut meta = BrowserMeta::default();
    let Some(hwnd) = window_list::window_of(pid, None).filter(|h| may_have_a_page(*h)) else { return meta };
    let Some((doc, address)) = automation().and_then(|uia| web_document(&uia, hwnd)) else { return meta };
    // An Electron app is a page to UI Automation but not to anyone using it.
    if !is_web_address(&address) {
        return meta;
    }
    // Edge puts a zero-width space in its own name.
    let title = window_list::window_title(hwnd).replace('\u{200b}', "");
    let (from_window, profile) = split_window_title(&title, app_name);
    // SAFETY: a call on a live COM object.
    let own_title = unsafe { doc.CurrentName() }.map(|n| n.to_string()).unwrap_or_default();
    meta.page_title = if own_title.trim().is_empty() { from_window.to_string() } else { own_title };
    meta.profile = profile.unwrap_or_default().to_string();
    meta.url = address;
    meta
}

pub fn scroll_progress(point: (f64, f64)) -> Option<Progress> {
    let _aware = screen::aware();
    let uia = automation()?;
    let at = POINT { x: point.0.round() as i32, y: point.1.round() as i32 };
    let mut nearest = None;
    // SAFETY: calls on live COM objects.
    unsafe {
        let walker = uia.ControlViewWalker().ok()?;
        let mut el = uia.ElementFromPoint(at).ok()?;
        for _ in 0..60 {
            let here = measure(&el);
            // The page wins wherever it sits, so a panel inside it moves nothing here.
            if el.CurrentControlType() == Ok(UIA_DocumentControlTypeId) && here.is_some() {
                return here;
            }
            nearest = nearest.or(here);
            match walker.GetParentElement(&el) {
                Ok(parent) => el = parent,
                Err(_) => break,
            }
        }
    }
    nearest
}

fn measure(el: &IUIAutomationElement) -> Option<Progress> {
    // SAFETY: calls on live COM objects.
    unsafe {
        let scroll = el.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId).ok()?;
        if !scroll.CurrentVerticallyScrollable().ok()?.as_bool() {
            return None;
        }
        from_percent(
            scroll.CurrentVerticalScrollPercent().ok()?,
            scroll.CurrentVerticalViewSize().ok()?,
            bounds(el)?.3,
        )
    }
}

/// UI Automation speaks in percent: how far along, and how much of the content fits.
fn from_percent(scrolled: f64, view_size: f64, viewport: f64) -> Option<Progress> {
    // -1 is "does not scroll".
    if scrolled < 0.0 || view_size <= 0.0 || view_size > 100.0 || viewport <= 0.0 {
        return None;
    }
    let extent = viewport / (view_size / 100.0);
    Some(Progress { offset: (extent - viewport) * scrolled.min(100.0) / 100.0, extent, viewport })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_become_a_position_in_the_page() {
        assert_eq!(
            from_percent(50.0, 25.0, 800.0),
            Some(Progress { offset: 1200.0, extent: 3200.0, viewport: 800.0 })
        );
        assert_eq!(from_percent(100.0, 50.0, 800.0).unwrap().offset, 800.0);
        assert_eq!(from_percent(-1.0, 100.0, 800.0), None);
        assert_eq!(from_percent(0.0, 0.0, 800.0), None);
    }

    #[test]
    fn a_page_is_clipped_to_its_window() {
        assert_eq!(overlap((0.0, 50.0, 100.0, 500.0), (0.0, 0.0, 100.0, 200.0)), Some((0.0, 50.0, 100.0, 150.0)));
        assert_eq!(overlap((0.0, 0.0, 10.0, 10.0), (20.0, 0.0, 10.0, 10.0)), None);
    }
}
