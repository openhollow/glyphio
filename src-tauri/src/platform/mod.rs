//! The operating-system boundary.
//!
//! Everything that talks to the OS (screen capture, accessibility, the pasteboard, synthetic
//! input, permissions, the login item, process control) sits behind a small trait here, and
//! `cfg(target_os)` plus the OS crates live only under this directory. The rest of the app asks
//! [`current`] for the implementation, so the pure cores can be driven with [`fake`] in tests and
//! a new OS is an additive directory (`docs/WINDOWS.md`, `docs/LINUX.md`). Targets without one
//! get [`unsupported`], which compiles everywhere and refuses each call; `linux` and `windows`
//! reuse it for the capabilities they have not implemented yet.
//!
//! Geometry is in global points with a top-left origin, as before. Methods are synchronous; the
//! capture worker and other threads call them directly, never the main thread's event loop.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use image::RgbaImage;

use crate::autostart::{Migration, Outcome};
use crate::capture::Shot;

pub mod files;
pub mod local_socket;
pub mod reserved;
#[cfg(any(target_os = "windows", test))]
pub mod selection;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub mod titles;
pub mod types;
pub use types::{BrowserFamily, BrowserFolder, BrowserMeta, FrontWindow, PageGeometry, Progress};

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(not(target_os = "macos"))]
pub mod unsupported;
#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(test)]
pub mod fake;

/// `(x, y, w, h)` in global points.
pub type Rect = (f64, f64, f64, f64);
/// `((x, y), (w, h))` of a display in global points.
pub type DisplayBounds = ((f64, f64), (f64, f64));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    Region,
    Window,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionKind {
    Accessibility,
    ScreenRecording,
}

pub trait ScreenCapturer: Send + Sync {
    /// Whether the desktop may put a question or its own picker in front of any capture, so that
    /// even one that needs no choice waits for the user.
    fn may_ask(&self) -> bool {
        false
    }
    /// The display under the cursor.
    fn visible(&self) -> anyhow::Result<Shot>;
    /// The frontmost window not owned by Glyphio.
    fn front_window(&self, with_browser_details: bool) -> anyhow::Result<Shot>;
    /// A rectangle, as an image plus its backing scale.
    fn rect_image(&self, x: f64, y: f64, w: f64, h: f64) -> anyhow::Result<(RgbaImage, f64)>;
    /// Begin capturing `rect` over and over, as a scrolling capture does. A platform that can
    /// settle what to capture once (which displays, which windows to leave out) does so here;
    /// the default asks [`ScreenCapturer::rect_image`] every time.
    fn rect_session(&self, rect: Rect) -> anyhow::Result<Box<dyn RectSession + '_>> {
        Ok(Box::new(EachTime { capturer: self, rect }))
    }
}

/// One rectangle, captured repeatedly. See [`ScreenCapturer::rect_session`].
pub trait RectSession {
    /// The rectangle now, as an image plus its backing scale.
    fn frame(&mut self) -> anyhow::Result<(RgbaImage, f64)>;
}

/// The default session: nothing to reuse, every frame is a fresh [`ScreenCapturer::rect_image`].
struct EachTime<'a, C: ?Sized> {
    capturer: &'a C,
    rect: Rect,
}

impl<C: ScreenCapturer + ?Sized> RectSession for EachTime<'_, C> {
    fn frame(&mut self) -> anyhow::Result<(RgbaImage, f64)> {
        let (x, y, w, h) = self.rect;
        self.capturer.rect_image(x, y, w, h)
    }
}

pub trait RegionPicker: Send + Sync {
    /// Blocks until the user picks or cancels (cancel is an error).
    fn pick(&self, kind: PickKind) -> anyhow::Result<Shot>;
}

pub trait WindowQuery: Send + Sync {
    fn frontmost_window(&self) -> anyhow::Result<FrontWindow>;
    fn frontmost_app(&self) -> Option<(i32, String)>;
    fn focused_window_display(&self) -> Option<DisplayBounds>;
    fn display_bounds_under_cursor(&self) -> DisplayBounds;
    fn display_bounds_containing_point(&self, x: f64, y: f64) -> Option<DisplayBounds>;
    /// Where displays differ in scale and global points are pixels (Windows): how many of them
    /// make one of the units windows are placed in, on the display holding `(x, y)`. `None`
    /// where the two are the same.
    fn display_scale(&self, _x: f64, _y: f64) -> Option<f64> {
        None
    }
    /// The front-most window under the pointer, not owned by Glyphio.
    fn window_under_cursor(&self) -> Option<FrontWindow> {
        None
    }
    /// Name of the application that currently has focus (empty if unknown).
    fn foreground_app_name(&self) -> String;
    /// Whether the user's session is locked or switched away (fast user switching), so
    /// nothing is being copied and watchers can rest.
    fn session_locked(&self) -> bool;
}

pub trait PageInspector: Send + Sync {
    /// Where the page shows in one of `pid`'s windows: the one framed at `window`, or the
    /// focused one.
    fn page_geometry(&self, pid: i32, window: Option<Rect>, budget: Duration) -> Option<PageGeometry>;
    fn browser_meta(&self, pid: i32, app_name: &str) -> BrowserMeta;
    /// Scroll position of the container under `point` (global points): the page's web area
    /// when there is one, else the nearest native scroll area. Keeps the browser's tree warm.
    /// `None` when the platform cannot tell; callers then fall back to comparing pixels.
    /// `viewport` is where the page shows, when the caller knows: the page's own frame runs on
    /// under the browser's toolbar once it is scrolled.
    fn scroll_progress(&self, point: (f64, f64), viewport: Option<Rect>) -> Option<Progress>;
    /// Undo any accessibility opt-in still outstanding on a browser.
    fn release(&self);
    /// A way to run script in the page of `pid`'s front tab, when it is a browser that takes
    /// script from outside and the user has allowed it. Checked once, here: `None` means
    /// scrolling capture works from pixels alone, as it does for every other app.
    fn page_script(&self, _pid: i32, _app_name: &str) -> Option<Box<dyn PageScript>> {
        None
    }
}

/// Script run in a browser's front tab. `run` evaluates `js` (an expression yielding a string)
/// and returns that string. See [`PageInspector::page_script`].
pub trait PageScript: Send {
    fn run(&mut self, js: &str) -> anyhow::Result<String>;
}

pub trait InputInjector: Send + Sync {
    /// Turn the wheel at the pointer by `delta` pixels (negative: down the page).
    fn post_scroll(&self, delta: i32) -> anyhow::Result<()>;
    /// The most one [`InputInjector::post_scroll`] takes. macOS apps accept small deltas most
    /// consistently; where a wheel only has whole clicks, a scroll cut into small pieces would
    /// round each of them up to one.
    fn largest_scroll(&self) -> i32 {
        10
    }
    /// Whether other apps can be scrolled at all, asked before the user drags an area to scroll.
    fn can_scroll(&self) -> anyhow::Result<()> {
        Ok(())
    }
    fn cursor_position(&self) -> Option<(f64, f64)>;
    fn warp_cursor(&self, p: (f64, f64));
    fn send_paste(&self) -> anyhow::Result<()>;
    fn can_send_paste(&self) -> bool;
}

pub trait Pasteboard: Send + Sync {
    fn change_counter(&self) -> i64;
    /// The counter once a write this app has just made is in it. The same number, except where
    /// a write returns before the system has taken it.
    fn counter_after_own_write(&self) -> i64 {
        self.change_counter()
    }
    fn is_concealed(&self) -> bool;
    /// Replace the clipboard with an image: the PNG itself plus a format older apps paste
    /// (TIFF on macOS).
    fn write_png(&self, png: &[u8]) -> anyhow::Result<()>;
}

/// What the keys say on the user's keyboard. Global shortcuts are registered by physical key
/// (W3C `code` names such as `KeyQ`), so on AZERTY the key that fires `KeyQ` is labelled A.
pub trait KeyboardLayout: Send + Sync {
    /// For each character key, its `code` name and what the active layout types with no
    /// modifiers (`("KeyQ", "a")` on AZERTY). `None` when the platform cannot tell; labels then
    /// fall back to the US names. On macOS this must be called on the main thread.
    fn key_labels(&self) -> Option<Vec<(String, String)>>;
}

/// Length of a date or time in [`LocaleDates::format`], as the OS's own formatters name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateStyle {
    Short,
    Medium,
    Long,
}

/// The OS's own date formatting, so a banner timestamp reads the way the user's Mac writes
/// dates.
pub trait LocaleDates: Send + Sync {
    /// `millis` since the epoch, formatted with the given date and time lengths in `locale`
    /// (or the user's) and `zone` (an IANA name, or the user's). `None` when the platform
    /// cannot format dates; callers then use a fixed pattern.
    fn format(&self, millis: i64, date: DateStyle, time: DateStyle, locale: Option<&str>, zone: Option<&str>) -> Option<String>;
}

/// One action offered to the desktop's shortcut service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopShortcut {
    /// The settings field it comes from; comes back when the shortcut fires.
    pub id: &'static str,
    /// What the desktop's own dialog calls it.
    pub description: String,
    pub chord: tauri_plugin_global_shortcut::Shortcut,
}

pub trait DesktopShortcuts: Send + Sync {
    /// Replace everything bound so far with `wanted`. `fired` gets an id per press; `answered`
    /// gets the ids the desktop assigned, or why it assigned none. False when nothing changed,
    /// in which case neither is called.
    fn bind(
        &self,
        wanted: Vec<DesktopShortcut>,
        fired: Box<dyn Fn(&str) + Send + Sync>,
        answered: Box<dyn FnOnce(Result<Vec<String>, String>) + Send>,
    ) -> bool;
}

pub trait Permissions: Send + Sync {
    fn accessibility_trusted(&self) -> bool;
    fn request_accessibility(&self) -> bool;
    fn screen_recording_granted(&self) -> bool;
    fn request_screen_recording(&self) -> bool;
    /// Whether a real capture-content query succeeds. Slower than the preflight and may itself
    /// prompt on a fresh system, so callers use it only after the user was already prompted.
    fn screen_recording_probe(&self) -> bool;
    /// Forget this app's grant for `kind` (user scope, no administrator rights) so the next
    /// request shows a fresh prompt and adds a clean entry.
    fn reset(&self, kind: PermissionKind) -> anyhow::Result<()>;
    /// What the system identifies this app's grants by, besides its path (macOS: the designated
    /// requirement of its signature). `None` where there is no such thing.
    fn code_requirement(&self) -> Option<String> {
        None
    }
    /// A URL that opens the OS settings page for `kind`, if the OS has one.
    fn settings_url(&self, kind: PermissionKind) -> Option<&'static str>;
}

pub trait Autostart: Send + Sync {
    fn set_enabled(&self, want: bool) -> Outcome;
    fn reconcile(&self, want: bool) -> Outcome;
    fn migrate_legacy(&self, marker: &Path, existing_install: bool) -> Migration;
    /// The launch property of the event that started this process (macOS: the Apple event's
    /// property data), for recognising a login launch.
    fn launch_property(&self) -> Option<u32>;
}

pub trait AppShell: Send + Sync {
    /// Start as a menu-bar agent. Called once at launch.
    fn init_agent(&self, app: &tauri::AppHandle);
    /// Show (`true`) or hide (`false`) the Dock icon; applied only on a change.
    fn set_regular(&self, app: &tauri::AppHandle, regular: bool);
    /// Deactivate the whole app so focus returns to the app the user came from.
    fn hide_app(&self, app: &tauri::AppHandle);
    fn follow_user_across_spaces(&self, win: &tauri::WebviewWindow);
}

/// Why the engine can't run, and the commands that fix it.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct EngineBlocked {
    pub reason: String,
    pub commands: Vec<String>,
}

pub trait ProcessControl: Send + Sync {
    /// Executable path of a live process, or `None` if the pid is not running.
    fn exe_path(&self, pid: u32) -> Option<PathBuf>;
    /// Terminate the process and its children.
    fn kill_tree(&self, pid: u32);
    /// Whether the engine daemon's lock under `runtime` is free (no daemon holds it).
    fn daemon_lock_free(&self, runtime: &Path) -> bool;
    /// The engine sidecar this session needs, as named in the bundle.
    fn engine_sidecar(&self) -> &'static str {
        "glyphio-engine"
    }
    /// What keeps the engine from working here, when only the person can change it. Starting the
    /// engine anyway would crash it.
    fn engine_blocked(&self) -> Option<EngineBlocked> {
        None
    }
    /// Tie a process just started to this one, so it cannot outlive it. Unix cleans up from the
    /// recorded pid at the next launch instead.
    fn adopt(&self, _pid: u32) {}
    /// This bundle's engine executable.
    fn bundled_engine_exe(&self) -> Option<PathBuf>;
}

/// A line of text found in an image. The box is normalised to the image (0 to 1) with a
/// top-left origin.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TextLine {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub trait TextRecognizer: Send + Sync {
    /// The lines of text in the PNG at `path`, in reading order. Runs on this machine only.
    /// Slow (up to seconds), so never called on the main thread.
    fn recognize(&self, path: &Path) -> anyhow::Result<Vec<TextLine>>;
}

pub trait Installation: Send + Sync {
    /// Whether `path` is on a read-only volume (a mounted disk image, for one).
    fn read_only(&self, path: &Path) -> bool;
    /// Whether this process can create entries in `dir`.
    fn dir_writable(&self, dir: &Path) -> bool;
    /// The bundle identifier of the app at `bundle`.
    fn bundle_identifier(&self, bundle: &Path) -> Option<String>;
    /// Copy an app bundle, preserving its signature, attributes and symlinks.
    fn copy_bundle(&self, from: &Path, to: &Path) -> anyhow::Result<()>;
    /// Whether the updater can replace this copy. Where it can't (a system package, an unpacked
    /// folder), the user is pointed at the download instead.
    fn self_updates(&self) -> bool {
        true
    }
    /// Launch a new instance of the app at `bundle`.
    fn open_bundle(&self, bundle: &Path) -> anyhow::Result<()>;
    /// Start the app at `bundle` (elsewhere than macOS, its [`Installation::program`]) the way a
    /// login launch does: no window, focus left alone.
    fn start_in_background(&self, _bundle: &Path) -> anyhow::Result<()> {
        anyhow::bail!("Starting Glyphio from a browser is not supported on this system yet")
    }
    /// What to start to get this copy of the app again. Differs from the running executable
    /// where that lives in a temporary mount.
    fn program(&self) -> Option<PathBuf> {
        std::env::current_exe().ok()
    }
    /// Tell `browser` where its manifest is (`None`: that it has none any more), where a file in
    /// the right folder is not enough.
    fn announce(&self, _browser: &BrowserFolder, _manifest: Option<&Path>) -> anyhow::Result<()> {
        Ok(())
    }
    /// Every browser that can be told about a native-messaging app, whether or not it is
    /// installed (`BrowserFolder::profile` exists when it is).
    fn browser_folders(&self) -> Vec<BrowserFolder> {
        Vec::new()
    }
}

/// One implementation of each capability, built once.
pub struct Platform {
    pub capturer: Box<dyn ScreenCapturer>,
    pub picker: Box<dyn RegionPicker>,
    pub windows: Box<dyn WindowQuery>,
    pub inspector: Box<dyn PageInspector>,
    pub input: Box<dyn InputInjector>,
    pub pasteboard: Box<dyn Pasteboard>,
    pub permissions: Box<dyn Permissions>,
    pub autostart: Box<dyn Autostart>,
    pub process: Box<dyn ProcessControl>,
    pub shell: Box<dyn AppShell>,
    pub install: Box<dyn Installation>,
    pub text: Box<dyn TextRecognizer>,
    pub dates: Box<dyn LocaleDates>,
    pub keyboard: Box<dyn KeyboardLayout>,
    /// Set where apps may not grab keys and the desktop binds shortcuts for them (Wayland). The
    /// global-shortcut plugin is used everywhere else.
    pub desktop_shortcuts: Option<Box<dyn DesktopShortcuts>>,
}

static CURRENT: OnceLock<Platform> = OnceLock::new();

/// The platform for this build, constructed on first use.
pub fn current() -> &'static Platform {
    CURRENT.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            macos::platform()
        }
        #[cfg(target_os = "linux")]
        {
            linux::platform()
        }
        #[cfg(target_os = "windows")]
        {
            windows::platform()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            unsupported::platform()
        }
    })
}

/// The OS folders [`crate::paths::location`] chooses between.
pub struct Folders {
    /// The folder the user sees the app in: the one holding `Glyphio.app` on macOS, the
    /// AppImage's folder on Linux (not its temporary mount), the executable's folder otherwise.
    /// A portable copy's data folder sits here.
    pub app_dir: Option<PathBuf>,
    /// The OS's log folder for Glyphio, or `None` to keep the log inside the data root.
    pub log_dir: Option<PathBuf>,
}

pub fn folders() -> Folders {
    // `dunce`: on Windows the usual call answers `\\?\C:\…`, which the engine's file patterns
    // can't take apart.
    let exe = std::env::current_exe().ok().and_then(|e| dunce::canonicalize(e).ok());
    let exe_dir = exe.as_deref().and_then(Path::parent).map(Path::to_path_buf);
    #[cfg(target_os = "macos")]
    {
        let bundle_dir = exe.as_deref().and_then(crate::install::bundle_of).and_then(|b| b.parent().map(Path::to_path_buf));
        Folders {
            app_dir: bundle_dir.or(exe_dir),
            log_dir: dirs::home_dir().map(|h| h.join("Library/Logs/Glyphio")),
        }
    }
    #[cfg(target_os = "linux")]
    {
        Folders { app_dir: linux::app_dir().or(exe_dir), log_dir: dirs::state_dir().map(|d| d.join("Glyphio")) }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = exe;
        Folders { app_dir: exe_dir, log_dir: None }
    }
}

/// Whether `event` is the app being opened again while it runs (macOS: Finder, Launchpad or
/// `open -a`), which surfaces Settings the way a Dock click would.
pub fn is_reopen(event: &tauri::RunEvent) -> bool {
    #[cfg(target_os = "macos")]
    {
        matches!(event, tauri::RunEvent::Reopen { .. })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = event;
        false
    }
}

/// Resolves when the system asks this process to end without going through the app: `kill`, or a
/// Linux session closing. The default would end it on the spot and leave the engine typing.
/// Windows has no such signal; there the engine is tied to the app (see `ProcessControl::adopt`).
pub async fn told_to_end() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let (Ok(mut term), Ok(mut hup)) = (signal(SignalKind::terminate()), signal(SignalKind::hangup())) {
            tokio::select! {
                _ = term.recv() => {}
                _ = hup.recv() => {}
            }
            return;
        }
        log::warn!("not told when the system ends this process");
    }
    std::future::pending().await
}

/// System-wide managed configuration deployed by IT/MDM (root-owned).
pub fn managed_config_path() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "/Library/Application Support/Glyphio/managed.toml"
    }
    #[cfg(target_os = "windows")]
    {
        r"C:\ProgramData\Glyphio\managed.toml"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "/etc/glyphio/managed.toml"
    }
}
