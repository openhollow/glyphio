//! Webview window management. Each surface is a static HTML page under `ui/`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

struct Spec {
    url: &'static str,
    title: &'static str,
    width: f64,
    height: f64,
}

fn spec(name: &str) -> Option<Spec> {
    Some(match name {
        // The main index is the Settings / snippet-manager surface.
        "settings" => Spec {
            url: "index.html",
            title: "Glyphio",
            width: 1180.0,
            height: 820.0,
        },
        "editor" => Spec {
            url: "editor/index.html",
            title: "Glyphio — Edit Capture",
            width: 1280.0,
            height: 880.0,
        },
        _ => return None,
    })
}

/// Windows that are "the app" rather than a transient surface. While one of these is on
/// screen Glyphio behaves like a regular macOS app — Dock icon, menu bar, ⌘Q, working
/// full screen — and reverts to a menu-bar agent once they're all gone. The palette,
/// popup/form surfaces and the capture overlay deliberately don't count: they're summoned
/// over whatever you're working in and must never steal an app slot in the Dock.
fn is_main_window(label: &str) -> bool {
    label == "settings" || label == "setup" || label == "editor" || label.starts_with("capture-")
}

/// Re-derive the macOS activation policy from what's on screen. `ignoring` excludes a window
/// that is closing right now — during `Destroyed` it may still be in the manager's map.
pub fn sync_activation_policy(app: &AppHandle, ignoring: Option<&str>) {
    let any_visible = app.webview_windows().iter().any(|(label, win)| {
        is_main_window(label)
            && Some(label.as_str()) != ignoring
            && win.is_visible().unwrap_or(false)
    });
    crate::platform::current().shell.set_regular(app, any_visible);
}

/// Build a summoned surface as a menu-bar agent, so it is born on the Space the user is on
/// rather than on whichever one Settings is parked on.
///
/// The demotion is only safe because something promotes us back, and that something is the new
/// window's own `Destroyed` event. A build that fails leaves no window and therefore no such
/// event, so the app would sit there with no Dock icon and no menu bar while Settings is still
/// on screen — hence the re-derive on the error path. Every summoned surface needs both halves,
/// which is why they live here instead of being spelled out at each call site.
fn summoned<T>(app: &AppHandle, build: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    crate::platform::current().shell.set_regular(app, false);
    let out = build();
    if out.is_err() {
        sync_activation_policy(app, None);
    }
    out
}

/// Become a menu-bar agent for the length of something that must not bring Glyphio forward, and
/// hand the Dock icon back by re-deriving the policy when it ends.
///
/// A scrolling capture avoids *creating* windows for this reason; the activation policy matters
/// for the same one. The two scrolling paths used to disagree about it: the region-drag mode
/// closes its selection overlay first, and that `CloseRequested` re-derives the policy and
/// promotes us back to a regular app a beat before the first frame, while `scrollingPage` never
/// touched it at all. Held by `capture::ScrollingSession` so both paths agree and the release
/// happens on every path out.
pub fn hold_agent_policy(app: &AppHandle) {
    crate::platform::current().shell.set_regular(app, false);
}

// --- Where windows go --------------------------------------------------------------------

/// A display, in the units windows are placed in. On macOS those are global points. On Windows
/// global points are pixels and each display has its own scale, so a position in window units
/// only means something together with the display it is on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Screen {
    origin: (f64, f64),
    size: (f64, f64),
    /// Global points per window unit, where they differ.
    scale: Option<f64>,
}

impl Screen {
    fn new((origin, size): ((f64, f64), (f64, f64)), scale: Option<f64>) -> Self {
        let by = scale.unwrap_or(1.0);
        Self { origin: (origin.0 / by, origin.1 / by), size: (size.0 / by, size.1 / by), scale }
    }

    fn at(bounds: ((f64, f64), (f64, f64))) -> Self {
        let centre = (bounds.0 .0 + bounds.1 .0 / 2.0, bounds.0 .1 + bounds.1 .1 / 2.0);
        Self::new(bounds, crate::platform::current().windows.display_scale(centre.0, centre.1))
    }

    /// The display the user is working on.
    fn working() -> Self {
        Self::at(crate::capture::display_bounds_for_active_window())
    }

    fn centred(&self, w: f64, h: f64) -> (f64, f64) {
        (
            self.origin.0 + (self.size.0 - w).max(0.0) / 2.0,
            self.origin.1 + (self.size.1 - h).max(0.0) / 2.0,
        )
    }

    /// Finish placing a window just built at `at`. A builder takes a position in window units
    /// without saying which display's, and with mixed scales one position can fit two of them.
    fn settle(&self, win: &WebviewWindow, at: (f64, f64)) {
        if self.scale.is_some() {
            self.move_to(win, at);
        }
    }

    fn move_to(&self, win: &WebviewWindow, at: (f64, f64)) {
        let _ = match self.scale {
            Some(by) => win.set_position(tauri::PhysicalPosition::new((at.0 * by).round() as i32, (at.1 * by).round() as i32)),
            None => win.set_position(tauri::LogicalPosition::new(at.0, at.1)),
        };
    }
}

// --- Remembered window geometry ----------------------------------------------------------
// Size and position survive a quit: reopening Settings on a 6K display shouldn't hand back
// the small default every launch. Stored next to the rest of the app data, keyed by surface
// (every stored capture window shares one key — they're the same kind of window).

/// Position in global points, size in window units.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Geometry {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

fn geometry_key(label: &str) -> &str {
    if label.starts_with("capture-") {
        "capture"
    } else {
        label
    }
}

fn geometry_file(app: &AppHandle) -> std::path::PathBuf {
    app.state::<crate::AppState>()
        .paths
        .root
        .join("window-state.json")
}

fn load_geometry(app: &AppHandle, label: &str) -> Option<Geometry> {
    let text = std::fs::read_to_string(geometry_file(app)).ok()?;
    let all: HashMap<String, Geometry> = serde_json::from_str(&text).ok()?;
    let g = all.get(geometry_key(label)).copied()?;
    // A window remembered on a monitor that's since been unplugged would open off-screen,
    // where it can't be reached at all — keep the size, drop the position.
    if g.w < 200.0 || g.h < 150.0 || !crate::capture::point_on_a_display(g.x + 40.0, g.y + 10.0) {
        return None;
    }
    Some(g)
}

/// Record a window's current frame. Called while the window still exists (close *request*,
/// app exit) — after destruction there's nothing left to measure.
pub fn save_geometry(app: &AppHandle, label: &str) {
    if label == SILENT_EDITOR {
        return; // never shown, so its frame is nobody's preference
    }
    let Some(win) = app.get_webview_window(label) else {
        return;
    };
    // A full-screen or minimized frame is not what the user wants back on next launch.
    if win.is_fullscreen().unwrap_or(false) || win.is_minimized().unwrap_or(false) {
        return;
    }
    let (Ok(pos), Ok(size), Ok(scale)) =
        (win.outer_position(), win.inner_size(), win.scale_factor())
    else {
        return;
    };
    let pixels = (f64::from(pos.x), f64::from(pos.y));
    // Global points are pixels where displays have scales of their own.
    let pos = match crate::platform::current().windows.display_scale(pixels.0 + 40.0, pixels.1 + 10.0) {
        Some(_) => tauri::LogicalPosition::new(pixels.0, pixels.1),
        None => pos.to_logical::<f64>(scale),
    };
    let size = size.to_logical::<f64>(scale);
    let path = geometry_file(app);
    let mut all: HashMap<String, Geometry> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    all.insert(
        geometry_key(label).to_string(),
        Geometry {
            x: pos.x,
            y: pos.y,
            w: size.width,
            h: size.height,
        },
    );
    if let Ok(json) = serde_json::to_vec_pretty(&all) {
        let _ = std::fs::write(path, json);
    }
}

/// Save every open main window — used on app exit, where no per-window close event fires.
pub fn save_all_geometry(app: &AppHandle) {
    for (label, win) in app.webview_windows() {
        if is_main_window(&label) && win.is_visible().unwrap_or(false) {
            save_geometry(app, &label);
        }
    }
}

/// Where a window should open: remembered geometry, else the spec size centred on the display
/// the user is working on. The default is clamped to the screen — a 1280×880 window must not
/// open half off a 1280×800 laptop display.
fn placement(app: &AppHandle, label: &str, spec: &Spec) -> Placement {
    if let Some(g) = load_geometry(app, label) {
        let home = crate::capture::display_bounds_containing(g.x + 40.0, g.y + 10.0);
        let screen = home.map_or_else(Screen::working, Screen::at);
        let by = screen.scale.unwrap_or(1.0);
        return Placement { at: (g.x / by, g.y / by), size: (g.w, g.h), screen };
    }
    let screen = Screen::working();
    let w = spec.width.min(screen.size.0 - 80.0).max(640.0);
    let h = spec.height.min(screen.size.1 - 120.0).max(480.0);
    Placement { at: screen.centred(w, h), size: (w, h), screen }
}

/// Where a window opens, in window units on `screen`.
struct Placement {
    at: (f64, f64),
    size: (f64, f64),
    screen: Screen,
}

impl Placement {
    /// The same size, centred on the display being worked on.
    fn on_working_display(self) -> Self {
        let screen = Screen::working();
        Self { at: screen.centred(self.size.0, self.size.1), size: self.size, screen }
    }
}

/// Bring an existing window to the front, adopting the Dock/menu-bar identity that goes with
/// having a window on screen.
fn present(app: &AppHandle, win: &WebviewWindow) -> anyhow::Result<()> {
    win.show()?;
    sync_activation_policy(app, None);
    win.set_focus()?;
    Ok(())
}

/// Let a window follow the user to whichever desktop they're on, instead of dragging them back
/// to the one it was opened on.
///
/// `MoveToActiveSpace` means: when Glyphio is activated, bring this window to the current
/// Space rather than switching Spaces to reach it. That fixes the ordinary multiple-desktops
/// case, where an editor left on desktop 1 would otherwise yank you off desktop 2.
///
/// # What this deliberately does *not* fix
///
/// Capturing while another app is full screen still opens the editor on Glyphio's own Space.
/// The bit that would change that is `FullScreenAuxiliary`, and it is not worth what it costs:
/// it is mutually exclusive with `FullScreenPrimary`, which is what gives a window its own
/// green full-screen button. Buying "the editor appears over full-screen Chrome" with "the
/// editor can no longer be full-screened" is a bad trade for a window people work in.
///
/// Take a silent capture instead (⌘↩ in the palette, or the *Capture to Clipboard* menu) —
/// it opens no window at all, so the Space question never arises.
///
/// Also deliberately not `CanJoinAllSpaces`: that pins a window to *every* Space permanently,
/// which suits a palette and not a document window.
/// # Threading
///
/// `setCollectionBehavior:` is main-thread-only, and macOS 26 enforces it with a trap rather
/// than a warning: `EXC_BREAKPOINT`, "Must only be used from the main thread". Not every caller
/// is on the main thread — a page-only or scrolling capture finishes on a tokio worker and opens
/// the editor from there, which killed the app outright the first time a capture had to *create*
/// the editor window (an already-open one takes the `present` path and never reaches here, which
/// is why this could hide for a while). So the hop is done here, once, rather than trusted at
/// each call site; `run_on_main_thread` runs it inline when we are already on the main thread.
/// Re-assert focus a beat later.
///
/// A capture that used the interactive picker leaves `screencapture` as the frontmost app;
/// as it exits, macOS hands focus back to whatever was active before it — and that can land
/// *after* our `set_focus`, leaving the editor open but behind the window you just captured.
/// Asking again once the hand-back has settled is the reliable fix.
fn refocus_shortly(app: &AppHandle, label: &str) {
    let app = app.clone();
    let label = label.to_string();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
        let inner = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(win) = inner.get_webview_window(&label) {
                if win.is_visible().unwrap_or(false) {
                    let _ = win.set_focus();
                }
            }
        });
    });
}

/// Move a window onto the display the user is working on, keeping its size. Used for the
/// capture editor: it should open where the capture happened, not wherever it last sat —
/// which, with geometry remembered across launches, can be a different monitor entirely.
fn move_to_active_display(win: &WebviewWindow) {
    let (Ok(size), Ok(scale)) = (win.inner_size(), win.scale_factor()) else {
        return;
    };
    let size = size.to_logical::<f64>(scale);
    let screen = Screen::working();
    screen.move_to(win, screen.centred(size.width, size.height));
}

/// Open a stored capture (by id) in the editor's read-only view mode. Uses a per-capture window
/// label so it never clashes with the live-capture editor window.
pub fn open_capture(app: &AppHandle, id: &str) -> anyhow::Result<()> {
    let label = format!("capture-{id}");
    if let Some(win) = app.get_webview_window(&label) {
        // Reload so the view reflects the row's current content and the latest settings
        // (the page reads both once, at load).
        let _ = win.eval("window.location.reload()");
        return present(app, &win);
    }
    let url = format!("editor/index.html?history={id}");
    let spec = spec("editor").expect("editor spec");
    let g = placement(app, &label, &spec);
    let win = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
        .title("Glyphio — Capture")
        .inner_size(g.size.0, g.size.1)
        .position(g.at.0, g.at.1)
        .min_inner_size(640.0, 480.0)
        .build()?;
    g.screen.settle(&win, g.at);
    crate::platform::current().shell.follow_user_across_spaces(&win);
    // A menu-bar agent isn't active when a window is built, so a fresh window would appear
    // BEHIND the frontmost app. Take the regular-app policy first, then set_focus activates
    // us (activateIgnoringOtherApps).
    sync_activation_policy(app, None);
    win.set_focus()?;
    Ok(())
}

/// The first-run setup window: fixed size, centred, built as a summoned surface so it opens on
/// the Space the user is on. Focused again if already open.
pub fn open_setup(app: &AppHandle) -> anyhow::Result<()> {
    if let Some(win) = app.get_webview_window("setup") {
        return present(app, &win);
    }
    let win = summoned(app, || {
        Ok(WebviewWindowBuilder::new(app, "setup", WebviewUrl::App("setup/index.html".into()))
            .title("Set up Glyphio")
            .inner_size(560.0, 640.0)
            .resizable(false)
            .center()
            .build()?)
    })?;
    sync_activation_policy(app, None);
    win.set_focus()?;
    Ok(())
}

/// Open (or focus, if already open) a named window.
pub fn open(app: &AppHandle, name: &str) -> anyhow::Result<()> {
    if name == "settings" {
        settings_shown();
    }
    if let Some(win) = app.get_webview_window(name) {
        // The editor pulls its one-shot pending capture at page load. If a capture fires
        // while an old editor window is open, focusing it would show the previous image —
        // reload so the new capture is picked up.
        if name == "editor" {
            let _ = win.eval("window.location.reload()");
            // A capture belongs where the user just was, even if this window was left open
            // on another display.
            move_to_active_display(&win);
        }
        present(app, &win)?;
        if name == "editor" {
            refocus_shortly(app, name);
        }
        return Ok(());
    }
    let spec = spec(name).ok_or_else(|| anyhow::anyhow!("unknown window: {name}"))?;
    let mut g = placement(app, name, &spec);
    if name == "editor" {
        // Keep the remembered size, but centre it on the display the capture came from.
        g = g.on_working_display();
    }
    let win = WebviewWindowBuilder::new(app, name, WebviewUrl::App(spec.url.into()))
        .title(spec.title)
        .inner_size(g.size.0, g.size.1)
        .position(g.at.0, g.at.1)
        .min_inner_size(640.0, 480.0)
        .build()?;
    g.screen.settle(&win, g.at);
    crate::platform::current().shell.follow_user_across_spaces(&win);
    // See open_capture: without this, new windows of a menu-bar agent open behind the
    // frontmost app instead of on top.
    sync_activation_policy(app, None);
    win.set_focus()?;
    if name == "editor" {
        refocus_shortly(app, name);
    }
    Ok(())
}

/// Present the editor for one named delivery session. A session id is part of the page URL so
/// an older editor page cannot take the result that belongs to a replacement page.
pub fn open_editor_session(app: &AppHandle, session_id: &str) -> anyhow::Result<()> {
    let url = format!("editor/index.html?session={session_id}");
    if let Some(win) = app.get_webview_window("editor") {
        let script = format!("window.location.replace({});", serde_json::to_string(&url)?);
        win.eval(&script)?;
        move_to_active_display(&win);
        present(app, &win)?;
        refocus_shortly(app, "editor");
        return Ok(());
    }

    let spec = spec("editor").expect("editor spec");
    let g = placement(app, "editor", &spec).on_working_display();
    let win = WebviewWindowBuilder::new(app, "editor", WebviewUrl::App(url.into()))
        .title(spec.title)
        .inner_size(g.size.0, g.size.1)
        .position(g.at.0, g.at.1)
        .min_inner_size(640.0, 480.0)
        .build()?;
    g.screen.settle(&win, g.at);
    crate::platform::current().shell.follow_user_across_spaces(&win);
    sync_activation_policy(app, None);
    win.set_focus()?;
    refocus_shortly(app, "editor");
    Ok(())
}

/// Reveal the live capture editor without reloading it. The status row uses this after the
/// editor has acknowledged its delivery session; reloading here would consume an already
/// consumed session and replace the result with an error.
pub fn reveal_capture_editor(app: &AppHandle) -> anyhow::Result<()> {
    if let Some(win) = app.get_webview_window("editor") {
        return present(app, &win);
    }
    crate::commands::open_history_view(app.clone())
        .map_err(|message| anyhow::anyhow!(message))
}

/// The window that runs a silent capture: the editor page, never shown.
pub const SILENT_EDITOR: &str = "editor-silent";

fn silent_editor_url(session_id: Option<&str>) -> String {
    match session_id {
        Some(id) => format!("editor/index.html?silent=1&session={id}"),
        None => "editor/index.html?silent=1".to_string(),
    }
}

fn build_silent_editor(app: &AppHandle, session_id: Option<&str>) -> anyhow::Result<()> {
    WebviewWindowBuilder::new(
        app,
        SILENT_EDITOR,
        WebviewUrl::App(silent_editor_url(session_id).into()),
    )
    .title("Glyphio")
    .inner_size(900.0, 700.0)
    .visible(false)
    .focused(false)
    .skip_taskbar(true)
    .build()?;
    Ok(())
}

/// Park the silent-capture worker: the editor page, invisible, with no capture to work on
/// yet. It sits there until a capture is handed to it by [`run_silent_capture`].
///
/// A window rather than a background thread because everything a capture needs after the
/// pixels — the banner, the PNG encoding, the thumbnail — is canvas work that lives in the
/// page, and doing it twice in two languages is how the two would drift apart.
///
/// It is parked in advance, and kept, because *creating* a window activates the application
/// even when the window is invisible: with Settings open behind, a silent capture would jump
/// Glyphio in front of whatever was being captured. Parking moves that one activation to a
/// moment the user is already looking at Glyphio — launch, or switching the setting on — and
/// every capture after it only reloads a window that already exists.
pub fn ensure_silent_editor(app: &AppHandle) -> anyhow::Result<()> {
    if app.get_webview_window(SILENT_EDITOR).is_some() {
        return Ok(());
    }
    build_silent_editor(app, None)
}

/// Hand the pending capture to the parked worker. Reloading is what starts it: the page pulls
/// the capture at load, exactly as the visible editor does.
pub fn run_silent_capture(app: &AppHandle, session_id: &str) -> anyhow::Result<()> {
    match app.get_webview_window(SILENT_EDITOR) {
        Some(win) => {
            let url = silent_editor_url(Some(session_id));
            let script = format!("window.location.replace({});", serde_json::to_string(&url)?);
            win.eval(&script).map_err(Into::into)
        }
        None => build_silent_editor(app, Some(session_id)),
    }
}

/// Send the worker away — silent capture has been switched off.
pub fn close_silent_editor(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(SILENT_EDITOR) {
        let _ = win.close();
    }
}

/// Open a bridge-driven surface (`popup` | `form`). Always recreated (never focused-in-place):
/// the window must show the payload stashed for THIS expansion, not a stale one.
///
/// Summoned by TYPING a trigger, so the surface must appear centred on the display of the
/// window being typed in — by default macOS would put it on the primary display, which on a
/// multi-monitor setup can be nowhere near where the user is looking.
pub fn open_surface(app: &AppHandle, surface: &str) -> anyhow::Result<()> {
    if let Some(win) = app.get_webview_window(surface) {
        win.close().ok();
    }
    let (size, url) = match surface {
        "popup" => ((460.0, 540.0), "popup/index.html"),
        "form" => ((440.0, 420.0), "form/index.html"),
        other => anyhow::bail!("unknown surface: {other}"),
    };
    // Born where the user is typing, not where Settings is — see `summoned`.
    summoned(app, || {
        let screen = Screen::working();
        let at = screen.centred(size.0, size.1);
        let win = WebviewWindowBuilder::new(app, surface, WebviewUrl::App(url.into()))
            .title("Glyphio")
            .inner_size(size.0, size.1)
            .min_inner_size(
                if surface == "popup" { 280.0 } else { 320.0 },
                if surface == "popup" { 200.0 } else { 240.0 },
            )
            .position(at.0, at.1)
            .always_on_top(true)
            .skip_taskbar(true)
            .build()?;
        screen.settle(&win, at);
        win.set_focus()?;
        Ok(())
    })
}

/// Toggle the Spotlight-style snippet palette: a frameless, always-on-top search window.
///
/// # Why this builds a window instead of showing one
///
/// Summoning builds the window; dismissing destroys it. That is not the obvious design — this
/// used to keep one window alive and hidden, so ⌥Space cost only a `show()`. Two measured facts
/// on macOS 26 (three displays, Safari/Chrome/Ghostty full screen) rule that out:
///
/// 1. **A window can only be shown on the Space it was created on.** The kept window was
///    positioned on the right display, ordered in, and even made the key window — and the window
///    server still would not draw it, because it belonged to the desktop Space it was built on.
///    Typing went into a window nobody could see. `CanJoinAllSpaces` (which macOS reads as
///    "every *ordinary* Space", excluding full screen), `FullScreenAuxiliary`, `MoveToActiveSpace`
///    and ordering it out and back in all failed to move it.
/// 2. **A window created by a *regular* app is born on the Space that app's other windows are
///    on.** With the Settings window open, the palette could only ever appear on that window's
///    display — which is exactly "it only opens on empty screens" if Settings is parked on a
///    spare monitor. As a menu-bar agent, the same window is born where the user is, full-screen
///    Spaces included. See [`apply_activation_policy`], which the other summoned surfaces use
///    for the same reason.
///
/// So: build it fresh, as an agent, every time. The capture overlay has always been built per
/// use and never had this problem.
///
/// `view` is which of the palette's three lists to land on — `clipboard`, `captures` or
/// `snippets`. `None` means "whatever it was showing last", so the ordinary hotkey doesn't
/// reset a view the user deliberately switched to.
pub fn toggle_palette(app: &AppHandle, view: Option<&str>) -> anyhow::Result<()> {
    if let Some(win) = app.get_webview_window(PALETTE) {
        if win.is_focused().unwrap_or(true) {
            // On screen and taking keys: this press is the dismissal. (It destroys itself the
            // moment it loses focus, so there is nothing else it could mean.)
            win.destroy()?;
            return Ok(());
        }
        // On screen but not key — the summon that built it lost the focus race. The user
        // pressed the hotkey to get *to* the palette, so give it focus instead of throwing it
        // away and making them press again.
        win.set_focus()?;
        return Ok(());
    }
    // A page that isn't listening yet can't be told by an event, so it asks on load instead.
    if let Some(view) = view {
        *app.state::<crate::AppState>().palette_view.lock().unwrap() = view.to_string();
    }
    // Born where the user is, not where Settings is — see `summoned`.
    summoned(app, || Ok(build_palette(app)?.set_focus()?))
}

pub const PALETTE: &str = "palette";
const PALETTE_SIZE: (f64, f64) = (640.0, 460.0);

/// Build the palette, on screen, on the Space the user is looking at right now.
fn build_palette(app: &AppHandle) -> anyhow::Result<WebviewWindow> {
    let screen = Screen::working();
    let pos = palette_position(&screen);
    let win = WebviewWindowBuilder::new(app, PALETTE, WebviewUrl::App("palette/index.html".into()))
        .title("Glyphio Search")
        .inner_size(PALETTE_SIZE.0, PALETTE_SIZE.1)
        .position(pos.0, pos.1)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .build()?;
    screen.settle(&win, pos);
    // No Spaces flags at all, deliberately — see [`toggle_palette`].
    Ok(win)
}

fn palette_position(screen: &Screen) -> (f64, f64) {
    (
        screen.origin.0 + (screen.size.0 - PALETTE_SIZE.0) / 2.0,
        // Slightly above centre, Spotlight-style; also keeps result rows from spilling
        // off-screen as the list grows downward.
        screen.origin.1 + (screen.size.1 - PALETTE_SIZE.1) / 3.0,
    )
}

/// Labels of the overlays that are currently the live selection surface, one per display. Each
/// gets its own label so the `Destroyed` event of a replaced one cannot be taken for a live one
/// closing.
static SCROLL_OVERLAYS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
static SCROLL_OVERLAY_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether any live selection overlay has the keyboard.
pub fn scroll_overlay_focused(app: &AppHandle) -> bool {
    let labels = SCROLL_OVERLAYS.lock().unwrap().clone();
    labels
        .iter()
        .filter_map(|l| app.get_webview_window(l))
        .any(|w| w.is_focused().unwrap_or(false))
}

/// Called when a window is destroyed: true exactly once, when it was a live selection overlay
/// and nothing in Glyphio asked for it to close (those paths clear the labels first). The
/// other displays' overlays go with it.
pub fn scroll_overlay_destroyed_unexpectedly(app: &AppHandle, label: &str) -> bool {
    if !SCROLL_OVERLAYS.lock().unwrap().iter().any(|l| l == label) {
        return false;
    }
    close_scroll_overlay(app);
    true
}

/// Every display, the one under the cursor first: its overlay takes the keyboard, so Escape
/// works before anything is clicked.
fn displays_from_cursor(app: &AppHandle) -> Vec<Screen> {
    let under_cursor = Screen::at(crate::capture::display_bounds_under_cursor());
    let mut all: Vec<_> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            let scale = m.scale_factor();
            let (p, s) = (m.position().to_logical::<f64>(scale), m.size().to_logical::<f64>(scale));
            Screen {
                origin: (p.x, p.y),
                size: (s.width, s.height),
                scale: under_cursor.scale.map(|_| scale),
            }
        })
        .collect();
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0;
    match all.iter().position(|s| near(s.origin, under_cursor.origin) && s.scale == under_cursor.scale) {
        Some(i) => all.swap(0, i),
        // The two sources disagree about the layout: the display being worked on is what counts.
        None => all = vec![under_cursor],
    }
    all
}

/// Open the transparent scrolling-capture selection overlay on every display, so the region can
/// be dragged on any of them. Labels `scroll-overlay-<n>`; they close together via the
/// run/cancel commands.
///
/// `delivery` rides along in the URL and comes back with the selected rect: the user chose
/// how this capture should be delivered before they started dragging, and dragging a region
/// shouldn't quietly change the answer.
pub fn open_scroll_overlay(
    app: &AppHandle,
    delivery: crate::capture::Delivery,
) -> anyhow::Result<()> {
    close_scroll_overlay(app); // a stale one — restart fresh
    // Born where the user is, not where Settings is — see `summoned`.
    let opened = summoned(app, || {
        let mut first = None;
        for screen in displays_from_cursor(app) {
            let url = format!("scroll-overlay/index.html?delivery={}", delivery.as_str());
            let label = format!(
                "scroll-overlay-{}",
                SCROLL_OVERLAY_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            SCROLL_OVERLAYS.lock().unwrap().push(label.clone());
            let win = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
                .title("Select scrolling region")
                .position(screen.origin.0, screen.origin.1)
                .inner_size(screen.size.0, screen.size.1)
                .decorations(false)
                // On Windows the shadow is a border around the page, which then no longer starts
                // where the display does.
                .shadow(false)
                .transparent(true)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .focused(first.is_none())
                // A drag on another display starts with the click that focuses its overlay.
                .accept_first_mouse(true)
                .build()?;
            screen.settle(&win, screen.origin);
            first.get_or_insert(win);
        }
        if let Some(win) = first {
            win.set_focus()?;
        }
        Ok(())
    });
    if opened.is_err() {
        close_scroll_overlay(app); // not half a set of them over the user's screens
    }
    opened
}

/// Close the selection overlays if present, on purpose: their destruction is then not reported
/// as an abandoned selection.
pub fn close_scroll_overlay(app: &AppHandle) {
    let labels = std::mem::take(&mut *SCROLL_OVERLAYS.lock().unwrap());
    for win in labels.iter().filter_map(|l| app.get_webview_window(l)) {
        let _ = win.close();
    }
}

/// The small card that follows a capture: what was copied, with Edit and Discard.
pub const PREVIEW: &str = "preview";
const PREVIEW_SIZE: (f64, f64) = (300.0, 252.0);
/// Gap between the card and the corner of the display it sits in.
const PREVIEW_MARGIN: f64 = 20.0;

/// The page's address for one capture; `error` says the copy failed and why.
fn preview_url(id: &str, error: Option<&str>) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("id", id);
    if let Some(error) = error {
        query.append_pair("error", error);
    }
    format!("preview/index.html?{}", query.finish())
}

/// Bottom-right corner of the display the user is working on.
fn preview_position(origin: (f64, f64), display: (f64, f64)) -> (f64, f64) {
    (
        origin.0 + (display.0 - PREVIEW_SIZE.0 - PREVIEW_MARGIN).max(0.0),
        origin.1 + (display.1 - PREVIEW_SIZE.1 - PREVIEW_MARGIN).max(0.0),
    )
}

/// Show the preview for a capture that has already been saved and copied.
///
/// Built per capture as a summoned surface, like the palette, so it is born on the Space the
/// user is on, full-screen apps included (a kept window can only be shown on the Space it was
/// made on; see [`toggle_palette`]). It is never focused: the user's app keeps the keyboard,
/// and the card is clicked or ignored. A newer capture replaces the older card.
pub fn open_preview(app: &AppHandle, id: &str, error: Option<&str>) -> anyhow::Result<()> {
    if let Some(old) = app.get_webview_window(PREVIEW) {
        let _ = old.destroy();
    }
    let url = preview_url(id, error);
    summoned(app, || {
        let screen = Screen::working();
        let pos = preview_position(screen.origin, screen.size);
        let win = WebviewWindowBuilder::new(app, PREVIEW, WebviewUrl::App(url.into()))
            .title("Glyphio Capture")
            .inner_size(PREVIEW_SIZE.0, PREVIEW_SIZE.1)
            .position(pos.0, pos.1)
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .focused(false)
            .build()?;
        screen.settle(&win, pos);
        Ok(())
    })
}

/// Dismiss the preview, if one is showing.
pub fn close_preview(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(PREVIEW) {
        let _ = win.close();
    }
}

/// Whether any window still shows a capture that might be a scratch row (history off). The
/// scratch file is purged once none does; `ignoring` is a window that is closing right now.
pub fn shows_a_capture(app: &AppHandle, ignoring: &str) -> bool {
    app.webview_windows().keys().any(|label| {
        label != ignoring
            && (label == "editor" || label == PREVIEW || label.starts_with("capture-"))
    })
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn a_display_with_its_own_scale_is_measured_in_window_units() {
        let bounds = ((1920.0, 0.0), (3840.0, 2160.0));
        let points = Screen::new(bounds, None);
        assert_eq!((points.origin, points.size), bounds);
        let scaled = Screen::new(bounds, Some(1.5));
        assert_eq!((scaled.origin, scaled.size), ((1280.0, 0.0), (2560.0, 1440.0)));
        assert_eq!(scaled.centred(560.0, 440.0), (2280.0, 500.0));
        // Larger than the display: the corner stays on it.
        assert_eq!(scaled.centred(3000.0, 2000.0), (1280.0, 0.0));
    }

    #[test]
    fn the_preview_sits_in_the_bottom_right_of_the_active_display() {
        let (x, y) = preview_position((1440.0, -200.0), (1920.0, 1080.0));
        assert_eq!(x, 1440.0 + 1920.0 - PREVIEW_SIZE.0 - PREVIEW_MARGIN);
        assert_eq!(y, -200.0 + 1080.0 - PREVIEW_SIZE.1 - PREVIEW_MARGIN);
        // A display smaller than the card keeps it on screen at the display's origin.
        assert_eq!(preview_position((0.0, 0.0), (100.0, 100.0)), (0.0, 0.0));
    }

    #[test]
    fn the_preview_address_carries_the_capture_and_any_copy_error() {
        assert_eq!(preview_url("abc", None), "preview/index.html?id=abc");
        assert_eq!(
            preview_url("abc", Some("Clipboard copy failed: busy & locked")),
            "preview/index.html?id=abc&error=Clipboard+copy+failed%3A+busy+%26+locked"
        );
    }
}

/// How long a closed Settings window is kept, hidden, for a quick reopen. After that it is
/// destroyed, and with it the web process it costs while nobody is looking.
pub const SETTINGS_KEPT_FOR: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Counts Settings being shown and hidden, so a timer from an earlier close cannot destroy a
/// window that has been reopened (and maybe closed again) since.
static SETTINGS_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn settings_shown() {
    SETTINGS_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Settings was just hidden by its close button: destroy it after [`SETTINGS_KEPT_FOR`] unless
/// it is shown again first.
pub fn settings_hidden(app: &AppHandle) {
    let epoch = SETTINGS_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(SETTINGS_KEPT_FOR).await;
        if !still_hidden_since(epoch, SETTINGS_EPOCH.load(std::sync::atomic::Ordering::SeqCst)) {
            return;
        }
        if let Some(win) = app.get_webview_window("settings") {
            if !win.is_visible().unwrap_or(true) {
                let _ = win.destroy();
            }
        }
    });
}

/// Whether nothing has shown or hidden Settings since the close that started this timer.
fn still_hidden_since(epoch_at_close: u64, epoch_now: u64) -> bool {
    epoch_at_close == epoch_now
}

#[cfg(test)]
mod settings_lifetime_tests {
    use super::still_hidden_since;

    #[test]
    fn only_the_latest_close_may_destroy_settings() {
        assert!(still_hidden_since(3, 3));
        assert!(!still_hidden_since(3, 4), "reopened since");
        assert!(!still_hidden_since(3, 5), "reopened and closed again: that close's timer decides");
    }
}
