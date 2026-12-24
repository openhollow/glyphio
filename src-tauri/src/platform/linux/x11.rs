//! X11 through `x11rb`: screen grabs, the window list, the pointer, XTest input and the
//! clipboard owner. Geometry is in root-window pixels, which on X11 are also the app's points
//! (X has no per-display scale), so every capture reports a scale of 1.
//!
//! Each call opens its own connection. Captures are user-paced, and a connection is a local
//! socket handshake, so sharing one across threads would buy nothing but a lock. The clipboard
//! watcher is the exception: it keeps one, because ownership changes arrive as events on it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context};
use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, ImageFormat, ImageOrder, Window, WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use crate::platform::types::FrontWindow;
use crate::platform::{DisplayBounds, Rect};

struct X {
    conn: RustConnection,
    root: Window,
}

fn connect() -> anyhow::Result<X> {
    let (conn, screen) = x11rb::connect(None).context("connecting to the X server")?;
    let root = conn.setup().roots[screen].root;
    Ok(X { conn, root })
}

impl X {
    fn atom(&self, name: &str) -> anyhow::Result<Atom> {
        Ok(self.conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    }

    fn u32s(&self, win: Window, prop: Atom) -> Vec<u32> {
        self.conn
            .get_property(false, win, prop, AtomEnum::ANY, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default()
    }

    fn text(&self, win: Window, prop: Atom) -> String {
        self.conn
            .get_property(false, win, prop, AtomEnum::ANY, 0, 4096)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).trim_end_matches('\0').to_string())
            .unwrap_or_default()
    }

    /// Displays as `(x, y, w, h)` from RandR, or the whole root when RandR has none to say.
    fn displays(&self) -> Vec<Rect> {
        let monitors = self
            .conn
            .randr_get_monitors(self.root, true)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.monitors)
            .unwrap_or_default();
        if monitors.is_empty() {
            let s = &self.conn.setup().roots[0];
            return vec![(0.0, 0.0, f64::from(s.width_in_pixels), f64::from(s.height_in_pixels))];
        }
        monitors
            .iter()
            .map(|m| (f64::from(m.x), f64::from(m.y), f64::from(m.width), f64::from(m.height)))
            .collect()
    }

    fn pointer(&self) -> Option<(f64, f64)> {
        let p = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some((f64::from(p.root_x), f64::from(p.root_y)))
    }

    /// Pixels of `rect` (root coordinates), clipped to the screen.
    fn grab(&self, rect: Rect) -> anyhow::Result<RgbaImage> {
        let s = &self.conn.setup().roots[0];
        let screen = (0.0, 0.0, f64::from(s.width_in_pixels), f64::from(s.height_in_pixels));
        let (x, y, w, h) = intersect(rect, screen).ok_or_else(|| anyhow!("that area is off the screen"))?;
        let (x, y, w, h) = (x.round() as i16, y.round() as i16, w.round() as u16, h.round() as u16);
        let reply = self.conn.get_image(ImageFormat::Z_PIXMAP, self.root, x, y, w, h, !0)?.reply()?;
        let bpp = self
            .conn
            .setup()
            .pixmap_formats
            .iter()
            .find(|f| f.depth == reply.depth)
            .map_or(0, |f| f.bits_per_pixel);
        if bpp != 32 {
            bail!("unsupported X screen format ({}-bit depth, {bpp} bits per pixel)", reply.depth);
        }
        let lsb = self.conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
        RgbaImage::from_raw(u32::from(w), u32::from(h), bgrx_to_rgba(&reply.data, lsb))
            .ok_or_else(|| anyhow!("the X server returned a short image"))
    }

    /// The active window and its frame (decorations included) in root coordinates.
    fn active(&self) -> Option<Window> {
        let active = self.atom("_NET_ACTIVE_WINDOW").ok()?;
        self.u32s(self.root, active).first().copied().filter(|w| *w != NONE)
    }

    fn pid(&self, win: Window) -> Option<i32> {
        let atom = self.atom("_NET_WM_PID").ok()?;
        self.u32s(win, atom).first().map(|p| *p as i32)
    }

    fn frame(&self, win: Window) -> Option<Rect> {
        let geo = self.conn.get_geometry(win).ok()?.reply().ok()?;
        let at = self.conn.translate_coordinates(win, self.root, 0, 0).ok()?.reply().ok()?;
        let (mut x, mut y, mut w, mut h) =
            (f64::from(at.dst_x), f64::from(at.dst_y), f64::from(geo.width), f64::from(geo.height));
        // Server-side decorations live outside the client window; the window manager says how wide.
        if let Ok(atom) = self.atom("_NET_FRAME_EXTENTS") {
            if let [l, r, t, b] = self.u32s(win, atom)[..] {
                x -= f64::from(l);
                y -= f64::from(t);
                w += f64::from(l + r);
                h += f64::from(t + b);
            }
        }
        Some((x, y, w, h))
    }

    fn title(&self, win: Window) -> String {
        let named = self.atom("_NET_WM_NAME").map(|a| self.text(win, a)).unwrap_or_default();
        if named.is_empty() {
            self.text(win, AtomEnum::WM_NAME.into())
        } else {
            named
        }
    }

    /// The application's name: the class half of `WM_CLASS` ("firefox", "Code").
    fn app_name(&self, win: Window) -> String {
        let class = self.text(win, AtomEnum::WM_CLASS.into());
        class.split('\0').nth(1).or_else(|| class.split('\0').next()).unwrap_or_default().to_string()
    }

    /// Normal client windows, topmost first.
    fn stacking(&self) -> Vec<Window> {
        let Ok(atom) = self.atom("_NET_CLIENT_LIST_STACKING") else {
            return Vec::new();
        };
        let mut list = self.u32s(self.root, atom);
        list.reverse();
        list
    }

    fn keycode(&self, keysym: u32) -> Option<u8> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = self.conn.get_keyboard_mapping(min, max - min + 1).ok()?.reply().ok()?;
        let per = usize::from(map.keysyms_per_keycode);
        map.keysyms.chunks(per).position(|syms| syms.contains(&keysym)).map(|i| min + i as u8)
    }

    fn fake(&self, kind: u8, detail: u8) -> anyhow::Result<()> {
        self.conn.xtest_fake_input(kind, detail, CURRENT_TIME, self.root, 0, 0, 0)?;
        Ok(())
    }
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.0.max(b.0);
    let y0 = a.1.max(b.1);
    let x1 = (a.0 + a.2).min(b.0 + b.2);
    let y1 = (a.1 + a.3).min(b.1 + b.3);
    (x1 - x0 >= 1.0 && y1 - y0 >= 1.0).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// 32-bit ZPixmap pixels (blue, green, red, pad on a little-endian server) to opaque RGBA.
fn bgrx_to_rgba(data: &[u8], lsb_first: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for px in data.as_chunks::<4>().0 {
        let (r, g, b) = if lsb_first { (px[2], px[1], px[0]) } else { (px[1], px[2], px[3]) };
        out.extend_from_slice(&[r, g, b, 255]);
    }
    out
}

fn containing(displays: &[Rect], (px, py): (f64, f64)) -> Option<Rect> {
    displays.iter().copied().find(|(x, y, w, h)| px >= *x && px < x + w && py >= *y && py < y + h)
}

fn as_bounds((x, y, w, h): Rect) -> DisplayBounds {
    ((x, y), (w, h))
}

// ---- capture ---------------------------------------------------------------------------------

pub fn display_under_cursor() -> anyhow::Result<(RgbaImage, Rect)> {
    let x = connect()?;
    let displays = x.displays();
    let rect = x.pointer().and_then(|p| containing(&displays, p)).or(displays.first().copied());
    let rect = rect.ok_or_else(|| anyhow!("no display found"))?;
    Ok((x.grab(rect)?, rect))
}

pub fn rect_image(rect: Rect) -> anyhow::Result<RgbaImage> {
    connect()?.grab(rect)
}

/// The frontmost normal window that isn't one of ours: the active window, or when Glyphio has
/// focus (its palette, say) the topmost other window in the stacking order.
pub fn front_window() -> anyhow::Result<FrontWindow> {
    let x = connect()?;
    let me = std::process::id() as i32;
    let candidates = x.active().into_iter().chain(x.stacking());
    for win in candidates {
        let pid = x.pid(win).unwrap_or(0);
        if pid == me {
            continue;
        }
        let Some((fx, fy, w, h)) = x.frame(win) else { continue };
        if w < 2.0 || h < 2.0 {
            continue;
        }
        return Ok(FrontWindow { x: fx, y: fy, w, h, title: x.title(win), pid, app_name: x.app_name(win) });
    }
    bail!("no window is in front")
}

pub fn front_app() -> Option<(i32, String)> {
    let x = connect().ok()?;
    let win = x.active()?;
    Some((x.pid(win).unwrap_or(0), x.app_name(win)))
}

pub fn display_bounds_under_cursor() -> DisplayBounds {
    connect()
        .ok()
        .and_then(|x| {
            let displays = x.displays();
            x.pointer().and_then(|p| containing(&displays, p)).or(displays.first().copied())
        })
        .map_or(((0.0, 0.0), (0.0, 0.0)), as_bounds)
}

pub fn display_bounds_containing_point(px: f64, py: f64) -> Option<DisplayBounds> {
    containing(&connect().ok()?.displays(), (px, py)).map(as_bounds)
}

pub fn focused_window_display() -> Option<DisplayBounds> {
    let x = connect().ok()?;
    let (fx, fy, w, h) = x.frame(x.active()?)?;
    containing(&x.displays(), (fx + w / 2.0, fy + h / 2.0)).map(as_bounds)
}

// ---- input -----------------------------------------------------------------------------------

pub fn cursor_position() -> Option<(f64, f64)> {
    connect().ok()?.pointer()
}

pub fn warp_cursor((px, py): (f64, f64)) {
    if let Ok(x) = connect() {
        let _ = x.conn.warp_pointer(NONE, x.root, 0, 0, 0, 0, px.round() as i16, py.round() as i16);
        let _ = x.conn.sync();
    }
}

/// Pixels one wheel click moves a typical toolkit (three lines). X11 wheels are clicks, not
/// pixels; the scroll loop measures what actually moved, so this only sets the pace.
const PIXELS_PER_CLICK: i32 = 53;

/// Wheel clicks for a pixel delta: negative scrolls down (button 5), as on macOS.
pub fn wheel_clicks(delta: i32) -> (u8, u32) {
    let button = if delta < 0 { 5 } else { 4 };
    let clicks = ((delta.unsigned_abs() as i32 + PIXELS_PER_CLICK / 2) / PIXELS_PER_CLICK).max(1);
    (button, clicks as u32)
}

pub fn post_scroll(delta: i32) -> anyhow::Result<()> {
    let x = connect()?;
    let (button, clicks) = wheel_clicks(delta);
    for _ in 0..clicks {
        x.fake(x11rb::protocol::xproto::BUTTON_PRESS_EVENT, button)?;
        x.fake(x11rb::protocol::xproto::BUTTON_RELEASE_EVENT, button)?;
    }
    x.conn.sync()?;
    Ok(())
}

const XK_CONTROL_L: u32 = 0xffe3;
const XK_V: u32 = 0x0076;

pub fn send_paste() -> anyhow::Result<()> {
    let x = connect()?;
    let ctrl = x.keycode(XK_CONTROL_L).ok_or_else(|| anyhow!("no Control key in the keymap"))?;
    let v = x.keycode(XK_V).ok_or_else(|| anyhow!("no V key in the keymap"))?;
    use x11rb::protocol::xproto::{KEY_PRESS_EVENT, KEY_RELEASE_EVENT};
    x.fake(KEY_PRESS_EVENT, ctrl)?;
    x.fake(KEY_PRESS_EVENT, v)?;
    x.fake(KEY_RELEASE_EVENT, v)?;
    x.fake(KEY_RELEASE_EVENT, ctrl)?;
    x.conn.sync()?;
    Ok(())
}

/// Whether XTest is there to inject with.
pub fn can_inject() -> bool {
    connect().is_ok_and(|x| x.conn.xtest_get_version(2, 2).ok().and_then(|c| c.reply().ok()).is_some())
}

pub fn foreground_app_name() -> String {
    connect().ok().and_then(|x| x.active().map(|w| x.app_name(w))).unwrap_or_default()
}

// ---- clipboard -------------------------------------------------------------------------------

/// Counts changes of the `CLIPBOARD` owner, the X11 stand-in for macOS's change counter.
pub struct ClipboardWatch {
    inner: Mutex<Option<Watch>>,
}

struct Watch {
    x: X,
    window: Window,
    clipboard: Atom,
    count: i64,
}

impl ClipboardWatch {
    pub fn new() -> Self {
        let inner = Watch::open().map_err(|e| log::warn!("clipboard watch unavailable: {e:#}")).ok();
        Self { inner: Mutex::new(inner) }
    }

    /// Changes seen so far. A round trip first, so a change made just before this call (our
    /// own write, which `clipboard::ignore_own_write` needs to see) has already been counted.
    pub fn counter(&self) -> i64 {
        let mut guard = self.inner.lock().unwrap();
        let Some(w) = guard.as_mut() else { return 0 };
        if w.x.conn.sync().is_err() {
            return w.count;
        }
        while let Ok(Some(event)) = w.x.conn.poll_for_event() {
            if matches!(event, Event::XfixesSelectionNotify(_)) {
                w.count += 1;
            }
        }
        w.count
    }

    /// Whether the clipboard's owner marked it as a password (KDE's hint, which KeePassXC and
    /// other password managers set on Linux).
    pub fn is_concealed(&self) -> bool {
        let mut guard = self.inner.lock().unwrap();
        guard.as_mut().is_some_and(|w| w.targets().iter().any(|t| t == "x-kde-passwordManagerHint"))
    }
}

impl Watch {
    fn open() -> anyhow::Result<Self> {
        let x = connect()?;
        x.conn.xfixes_query_version(5, 0)?.reply().context("XFixes is not available")?;
        let window = x.conn.generate_id()?;
        x.conn.create_window(
            0,
            window,
            x.root,
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        let clipboard = x.atom("CLIPBOARD")?;
        x.conn.xfixes_select_selection_input(
            window,
            clipboard,
            xfixes::SelectionEventMask::SET_SELECTION_OWNER
                | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
                | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE,
        )?;
        x.conn.flush()?;
        Ok(Self { x, window, clipboard, count: 0 })
    }

    /// The formats the clipboard's owner offers, asked with a short timeout: an owner that
    /// doesn't answer is treated as offering nothing special.
    fn targets(&mut self) -> Vec<String> {
        let mut ask = || -> anyhow::Result<Vec<String>> {
            let (targets, prop) = (self.x.atom("TARGETS")?, self.x.atom("GLYPHIO_TARGETS")?);
            self.x.conn.convert_selection(self.window, self.clipboard, targets, prop, CURRENT_TIME)?;
            self.x.conn.flush()?;
            let deadline = Instant::now() + Duration::from_millis(150);
            loop {
                match self.x.conn.poll_for_event()? {
                    Some(Event::SelectionNotify(n)) if n.requestor == self.window => {
                        if n.property == NONE {
                            return Ok(Vec::new());
                        }
                        break;
                    }
                    // An owner change arriving meanwhile still counts.
                    Some(Event::XfixesSelectionNotify(_)) => self.count += 1,
                    Some(_) => {}
                    None if Instant::now() > deadline => return Ok(Vec::new()),
                    None => std::thread::sleep(Duration::from_millis(5)),
                }
            }
            let atoms = self.x.u32s(self.window, prop);
            Ok(atoms
                .into_iter()
                .filter_map(|a| self.x.conn.get_atom_name(a).ok()?.reply().ok())
                .map(|n| String::from_utf8_lossy(&n.name).into_owned())
                .collect())
        };
        ask().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_convert_from_either_byte_order() {
        assert_eq!(bgrx_to_rgba(&[1, 2, 3, 0, 4, 5, 6, 0], true), vec![3, 2, 1, 255, 6, 5, 4, 255]);
        assert_eq!(bgrx_to_rgba(&[0, 3, 2, 1], false), vec![3, 2, 1, 255]);
    }

    #[test]
    fn wheel_clicks_round_and_keep_direction() {
        assert_eq!(wheel_clicks(-400), (5, 8));
        assert_eq!(wheel_clicks(10), (4, 1));
        assert_eq!(wheel_clicks(-53), (5, 1));
    }

    #[test]
    fn rects_clip_to_the_screen() {
        assert_eq!(intersect((-10.0, -10.0, 50.0, 50.0), (0.0, 0.0, 100.0, 100.0)), Some((0.0, 0.0, 40.0, 40.0)));
        assert_eq!(intersect((200.0, 0.0, 10.0, 10.0), (0.0, 0.0, 100.0, 100.0)), None);
    }

    /// Runs against a real X server when there is one (`xvfb-run cargo test`); skipped otherwise.
    fn live() -> Option<X> {
        std::env::var_os("DISPLAY")?;
        connect().ok()
    }

    #[test]
    fn against_a_live_server_capture_pointer_input_and_clipboard_work() {
        let Some(x) = live() else { return };
        let (img, rect) = display_under_cursor().unwrap();
        assert_eq!((img.width() as f64, img.height() as f64), (rect.2, rect.3));
        assert_eq!(rect_image((5.0, 5.0, 20.0, 10.0)).unwrap().dimensions(), (20, 10));

        warp_cursor((17.0, 23.0));
        assert_eq!(cursor_position(), Some((17.0, 23.0)));
        assert_eq!(display_bounds_containing_point(17.0, 23.0).map(|b| b.0), Some((rect.0, rect.1)));

        assert!(can_inject());
        post_scroll(-120).unwrap();
        send_paste().unwrap();

        // Taking the clipboard from another connection counts as one change, seen at once.
        let watch = ClipboardWatch::new();
        let before = watch.counter();
        let owner = x.conn.generate_id().unwrap();
        x.conn
            .create_window(0, owner, x.root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())
            .unwrap();
        x.conn.set_selection_owner(owner, x.atom("CLIPBOARD").unwrap(), CURRENT_TIME).unwrap();
        x.conn.sync().unwrap();
        assert_eq!(watch.counter(), before + 1);
        // An owner that never answers TARGETS is not concealed, and doesn't hang the check.
        assert!(!watch.is_concealed());

        // Our own image write takes the clipboard over and reads back pixel for pixel.
        let ours = image::RgbaImage::from_fn(6, 4, |x, y| image::Rgba([x as u8 * 40, y as u8 * 60, 7, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        ours.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let before = watch.counter();
        let pasteboard = crate::platform::linux::platform().pasteboard;
        pasteboard.write_png(png.get_ref()).unwrap();
        assert!(watch.counter() > before, "the write counts as a change");
        let back = arboard::Clipboard::new().unwrap().get_image().unwrap();
        assert_eq!((back.width, back.height, &back.bytes[..]), (6, 4, &ours.as_raw()[..]));
    }
}
