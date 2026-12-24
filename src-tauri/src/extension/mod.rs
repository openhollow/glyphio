//! The app's side of the browser extension (`extension/` at the top of the repository).
//!
//! The extension takes pictures of the page from inside the browser: exact for a whole scrolling
//! page, because the page itself says where it is, and it works where the app cannot script the
//! page. The app does everything after the pixels: banner, clipboard, History, preview, editor.
//!
//! ```text
//! extension  ⇄  relay (this executable, started by the browser)  ⇄  local socket  ⇄  app
//! ```
//!
//! Captures start from either end. From the extension's popup or shortcut, the pictures arrive
//! unasked and become a capture here. From the app's Scrolling Page shortcut, the app asks the
//! extension of the browser in front, and falls back to its own methods when there is none.

pub mod manifests;
mod picture;
pub mod relay;
mod wire;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use anyhow::anyhow;
use tauri::{AppHandle, Manager};
use tokio::io::{split, AsyncWriteExt};
use tokio::sync::mpsc as channel;

use crate::capture::lifecycle::{CaptureMode, CaptureToken};
use crate::capture::scroll::StopReason;
use crate::capture::{self, scroll, Delivery, ScrollingSession, Shot};
use crate::platform::local_socket::{LocalListener, LocalStream};
use crate::platform::BrowserMeta;
use crate::AppState;
use picture::Picture;
use wire::{FromBrowser, Introduction, ToBrowser};

/// Every ID the extension has in Chromium browsers. The first is the copy loaded from the app's
/// folder, fixed by the public key in `extension/manifest.json`; the Chrome Web Store gives its
/// copy an ID of its own, which is added here (see `docs/EXTENSION-STORES.md`).
pub const CHROMIUM_IDS: &[&str] = &["ppfiiipbbahgdgnemnoplkckigblgcap"];
pub const FIREFOX_ID: &str = "extension@glyphio.app";
pub(crate) const NATIVE_NAME: &str = "io.glyphio.app";

/// Captures the app asked for are named apart from the extension's own, so one that arrives
/// after the app gave up on it is dropped rather than taken for a new capture.
const ASKED: &str = "app-";
/// How long the extension has to deliver the first of the page, which includes waiting for
/// images, before the app uses its own methods.
const FIRST_SIGN: Duration = Duration::from_secs(8);
/// How long it may then go quiet.
const SILENCE: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(100);

/// The extensions connected now, and what has been asked of them. Kept in [`AppState`].
#[derive(Default)]
pub struct ExtensionState {
    next: AtomicU64,
    peers: Mutex<Vec<Peer>>,
    asked: Mutex<HashMap<String, Asked>>,
}

struct Peer {
    key: u64,
    browser: Option<u32>,
    to: channel::UnboundedSender<ToBrowser>,
}

struct Asked {
    peer: u64,
    reply: mpsc::Sender<Reply>,
}

enum Reply {
    Working,
    Page(Page),
    Failed(String),
}

/// A page the extension delivered.
pub struct Page {
    pub shot: Shot,
    pub reason: StopReason,
}

impl ExtensionState {
    pub fn live(&self) -> usize {
        self.peers.lock().unwrap().len()
    }

    fn peer_of(&self, browser: i32) -> Option<(u64, channel::UnboundedSender<ToBrowser>)> {
        let peers = self.peers.lock().unwrap();
        // The latest: a reloaded extension connects again before the old connection is gone.
        let peer = peers.iter().rev().find(|p| p.browser.is_some_and(|b| i64::from(b) == i64::from(browser)))?;
        Some((peer.key, peer.to.clone()))
    }

    fn reply_to(&self, id: &str) -> Option<mpsc::Sender<Reply>> {
        self.asked.lock().unwrap().get(id).map(|a| a.reply.clone())
    }

    /// Ask the extension of the browser with process id `browser` for its page: `"full"` or
    /// `"visible"`. `None` when there is no extension, or it could not start (a page browsers
    /// keep extensions out of, a private window), so the caller's own way is next. An error is a
    /// capture that began and then failed.
    pub fn ask(&self, browser: i32, mode: &str, stop: impl Fn() -> bool) -> Option<anyhow::Result<Page>> {
        let (peer, to) = self.peer_of(browser)?;
        let id = format!("{ASKED}{}", uuid::Uuid::new_v4());
        let (reply, replies) = mpsc::channel();
        self.asked.lock().unwrap().insert(id.clone(), Asked { peer, reply });
        let _ = to.send(ToBrowser::Request { id: id.clone(), mode: mode.into() });
        let result = await_page(&replies, FIRST_SIGN, SILENCE, stop, || {
            let _ = to.send(ToBrowser::Stop { id: id.clone() });
        });
        self.asked.lock().unwrap().remove(&id);
        result
    }

    fn forget(&self, key: u64) {
        self.peers.lock().unwrap().retain(|p| p.key != key);
        self.asked.lock().unwrap().retain(|_, a| {
            if a.peer == key {
                let _ = a.reply.send(Reply::Failed("The browser closed its connection to Glyphio.".into()));
            }
            a.peer != key
        });
    }
}

fn await_page(
    replies: &mpsc::Receiver<Reply>,
    first_sign: Duration,
    silence: Duration,
    stop: impl Fn() -> bool,
    send_stop: impl Fn(),
) -> Option<anyhow::Result<Page>> {
    let mut begun = false;
    let mut stopped = false;
    let mut heard = Instant::now();
    loop {
        let failure = match replies.recv_timeout(POLL) {
            Ok(Reply::Working) => {
                begun = true;
                heard = Instant::now();
                None
            }
            Ok(Reply::Page(page)) => return Some(Ok(page)),
            Ok(Reply::Failed(why)) => Some(why),
            Err(mpsc::RecvTimeoutError::Disconnected) => Some("The browser stopped answering.".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let patience = if begun { silence } else { first_sign };
                (heard.elapsed() > patience).then(|| "The browser stopped answering.".to_string())
            }
        };
        if let Some(why) = failure {
            send_stop();
            if begun {
                return Some(Err(anyhow!(why)));
            }
            log::info!("browser extension could not capture ({why}); using Glyphio's own capture");
            return None;
        }
        if !stopped && stop() {
            stopped = true;
            send_stop();
        }
    }
}

/// Listen for the relay for the life of the app.
pub fn start(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || manifests::follow_app(&handle));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = serve(app).await {
            log::error!("browser extension connection unavailable: {e:#}");
        }
    });
}

async fn serve(app: AppHandle) -> anyhow::Result<()> {
    let mut listener = LocalListener::bind(&app.state::<AppState>().paths.extension_socket())?;
    loop {
        let stream = listener.accept().await?;
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = converse(app, stream).await {
                log::warn!("browser extension connection ended: {e:#}");
            }
        });
    }
}

/// One connection: messages out on their own task, messages in handled in order on a thread of
/// their own, because joining pictures and delivering a capture both block.
async fn converse(app: AppHandle, stream: Box<dyn LocalStream>) -> anyhow::Result<()> {
    let (mut from, mut into) = split(stream);
    let Some(intro) = wire::next_frame(&mut from).await? else { return Ok(()) };
    let intro: Introduction = serde_json::from_slice(&intro)?;

    let (to, mut outgoing) = channel::unbounded_channel::<ToBrowser>();
    tauri::async_runtime::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            if into.write_all(&wire::frame(&message)).await.is_err() {
                break;
            }
        }
    });

    let state = app.state::<AppState>();
    let key = state.extension.next.fetch_add(1, Ordering::Relaxed);
    state.extension.peers.lock().unwrap().push(Peer { key, browser: intro.browser, to: to.clone() });

    // A few parts at most wait here; past that the browser waits, not memory.
    let (hand_over, mut incoming) = channel::channel::<Vec<u8>>(2);
    let app2 = app.clone();
    let worker = std::thread::Builder::new().name("browser-extension".into()).spawn(move || {
        let mut session = Session { app: app2, to, running: None };
        while let Some(message) = incoming.blocking_recv() {
            match serde_json::from_slice(&message) {
                Ok(m) => session.handle(m),
                Err(e) => log::warn!("browser extension sent something unreadable: {e}"),
            }
        }
        session.closed();
    });
    let ended = match worker {
        Ok(_) => loop {
            match wire::next_frame(&mut from).await {
                Ok(Some(message)) => {
                    if hand_over.send(message).await.is_err() {
                        break Ok(());
                    }
                }
                Ok(None) => break Ok(()),
                Err(e) => break Err(e.into()),
            }
        },
        Err(e) => Err(e.into()),
    };
    drop(hand_over);
    app.state::<AppState>().extension.forget(key);
    ended
}

/// The capture a connection is delivering.
struct Running {
    id: String,
    picture: Picture,
    title: String,
    url: String,
    owner: Owner,
}

enum Owner {
    /// Asked for by the app, which is waiting on this.
    App(mpsc::Sender<Reply>),
    /// Started in the browser.
    Browser {
        token: CaptureToken,
        mode: CaptureMode,
        delivery: Delivery,
        /// Holds Escape, and keeps Glyphio in the background, while a page scrolls.
        scrolling: Option<ScrollingSession>,
        stop_sent: bool,
    },
}

struct Session {
    app: AppHandle,
    to: channel::UnboundedSender<ToBrowser>,
    running: Option<Running>,
}

impl Session {
    fn send(&self, message: ToBrowser) {
        let _ = self.to.send(message);
    }

    fn handle(&mut self, message: FromBrowser) {
        match message {
            FromBrowser::Hello { version, .. } => {
                log::info!("browser extension {version} connected");
                let max_height = self.app.state::<AppState>().settings.lock().unwrap().scroll_max_height_pt;
                self.send(ToBrowser::Ready { version: env!("CARGO_PKG_VERSION").into(), max_height });
            }
            FromBrowser::Begin { id, mode, silent, title, url } => {
                if let Err(e) = self.begin(&id, &mode, silent, title, url) {
                    self.send(ToBrowser::Error { id, message: format!("{e:#}") });
                }
            }
            FromBrowser::Part { id, png } => {
                let Some(running) = self.running.as_mut().filter(|r| r.id == id) else { return };
                match running.picture.add(&png) {
                    Ok(()) => self.alive(&id, None),
                    Err(e) => self.fail(format!("{e:#}")),
                }
            }
            FromBrowser::Progress { id, fraction } => self.alive(&id, Some(fraction)),
            FromBrowser::End { id, scale, reason } => {
                if let Some(running) = self.running.take_if(|r| r.id == id) {
                    self.finish(running, scale, &reason);
                }
            }
            FromBrowser::Cancel { id, message } => {
                if self.running.as_ref().is_some_and(|r| r.id == id) {
                    self.fail(message);
                } else if let Some(reply) = self.app.state::<AppState>().extension.reply_to(&id) {
                    let _ = reply.send(Reply::Failed(message));
                }
            }
            FromBrowser::Window { id, silent } => {
                let answer = match capture::trigger_whole_window(&self.app, delivery(silent)) {
                    Ok(()) => ToBrowser::Done { id },
                    Err(e) => ToBrowser::Error { id, message: format!("{e:#}") },
                };
                self.send(answer);
            }
        }
    }

    fn begin(
        &mut self,
        id: &str,
        mode: &str,
        silent: Option<bool>,
        title: String,
        url: String,
    ) -> anyhow::Result<()> {
        if self.running.is_some() {
            self.fail("The browser started another capture.".into());
        }
        let owner = if id.starts_with(ASKED) {
            let reply = self
                .app
                .state::<AppState>()
                .extension
                .reply_to(id)
                .ok_or_else(|| anyhow!("Glyphio is no longer waiting for this capture."))?;
            let _ = reply.send(Reply::Working);
            Owner::App(reply)
        } else {
            let mode = match CaptureMode::try_from(mode) {
                Ok(m @ (CaptureMode::Snip | CaptureMode::PageOnly | CaptureMode::ScrollingPage)) => m,
                _ => anyhow::bail!("Glyphio does not know the capture {mode:?}. Update the app."),
            };
            let token = capture::begin_delivered(&self.app, mode)?;
            let scrolling = if mode == CaptureMode::ScrollingPage {
                match ScrollingSession::begin(&self.app) {
                    Ok(s) => Some(s),
                    Err(e) => {
                        crate::tray::capture_failed(&self.app, token, format!("{e:#}"));
                        return Err(e);
                    }
                }
            } else {
                None
            };
            let delivery = Delivery::resolve_for(&self.app, delivery(silent));
            Owner::Browser { token, mode, delivery, scrolling, stop_sent: false }
        };
        self.running = Some(Running { id: id.into(), picture: Picture::default(), title, url, owner });
        Ok(())
    }

    /// The capture `id` moved on: keep the watchdog from ending it, and pass Escape along.
    fn alive(&mut self, id: &str, fraction: Option<f64>) {
        let Some(running) = self.running.as_mut().filter(|r| r.id == id) else {
            // Before its first picture the app is only told the extension is at work.
            return;
        };
        crate::tray::capture_heartbeat(&self.app);
        if let Some(f) = fraction.filter(|f| f.is_finite()) {
            let percent = (f.clamp(0.0, 1.0) * 100.0).round();
            crate::tray::capture_progress(&self.app, format!("Capturing page… {percent}% (Esc finishes)"));
        }
        match &mut running.owner {
            Owner::App(reply) => {
                let _ = reply.send(Reply::Working);
            }
            Owner::Browser { scrolling: Some(_), stop_sent, .. } if !*stop_sent && scroll::stopping() => {
                *stop_sent = true;
                let _ = self.to.send(ToBrowser::Stop { id: id.into() });
            }
            Owner::Browser { .. } => {}
        }
    }

    fn finish(&mut self, running: Running, scale: f64, reason: &str) {
        let Running { id, picture, title, url, owner } = running;
        let reason = stop_reason(reason);
        let shot = picture.finish().map(|(png, width, height)| Shot {
            rgba: Vec::new(),
            png: Some(png),
            width,
            height,
            dpr: if scale.is_finite() { scale.clamp(0.25, 8.0) } else { 1.0 },
            title: title.clone(),
            browser: if capture::wants_browser_details(&self.app) {
                BrowserMeta { page_title: title, url, profile: String::new() }
            } else {
                BrowserMeta::default()
            },
        });
        let done = match (owner, shot) {
            (Owner::App(reply), Ok(shot)) => {
                let _ = reply.send(Reply::Page(Page { shot, reason }));
                Ok(())
            }
            (Owner::App(reply), Err(e)) => {
                let _ = reply.send(Reply::Failed(format!("{e:#}")));
                Err(e)
            }
            (Owner::Browser { token, mode, delivery, scrolling, .. }, shot) => {
                drop(scrolling); // Escape goes back before a window opens
                let done = shot.and_then(|shot| {
                    capture::note_scroll_end(&self.app, reason);
                    capture::finish(&self.app, shot, mode, delivery, token)
                });
                if let Err(e) = &done {
                    crate::tray::capture_failed(&self.app, token, format!("{e:#}"));
                }
                done
            }
        };
        self.send(match done {
            Ok(()) => ToBrowser::Done { id },
            Err(e) => ToBrowser::Error { id, message: format!("{e:#}") },
        });
    }

    fn fail(&mut self, why: String) {
        let Some(running) = self.running.take() else { return };
        log::warn!("browser capture failed: {why}");
        match running.owner {
            Owner::App(reply) => {
                let _ = reply.send(Reply::Failed(why.clone()));
            }
            Owner::Browser { token, .. } => crate::tray::capture_failed(&self.app, token, why.clone()),
        }
        self.send(ToBrowser::Error { id: running.id, message: why });
    }

    fn closed(&mut self) {
        self.fail("The browser closed its connection to Glyphio.".into());
    }
}

fn delivery(silent: Option<bool>) -> Option<Delivery> {
    (silent == Some(true)).then_some(Delivery::Silent)
}

fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "limit" => StopReason::LimitReached,
        "stopped" => StopReason::Stopped,
        "resized" => StopReason::Resized,
        _ => StopReason::ReachedEnd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const SOON: Duration = Duration::from_millis(150);

    fn page() -> Page {
        let shot = Shot {
            rgba: vec![0; 4],
            png: None,
            width: 1,
            height: 1,
            dpr: 1.0,
            title: String::new(),
            browser: Default::default(),
        };
        Page { shot, reason: StopReason::ReachedEnd }
    }

    #[test]
    fn an_extension_that_cannot_start_leaves_the_capture_to_the_app() {
        let (tx, rx) = mpsc::channel();
        tx.send(Reply::Failed("cannot access this page".into())).unwrap();
        assert!(await_page(&rx, SOON, SOON, || false, || {}).is_none());
        let (_quiet, rx) = mpsc::channel();
        assert!(await_page(&rx, SOON, SOON, || false, || {}).is_none());
    }

    #[test]
    fn a_capture_that_began_and_failed_says_why() {
        let (tx, rx) = mpsc::channel();
        tx.send(Reply::Working).unwrap();
        tx.send(Reply::Failed("You switched tabs".into())).unwrap();
        let Some(Err(e)) = await_page(&rx, SOON, SOON, || false, || {}) else { panic!("expected an error") };
        assert_eq!(e.to_string(), "You switched tabs");
    }

    #[test]
    fn escape_is_passed_on_once_and_the_rows_so_far_are_kept() {
        let (tx, rx) = mpsc::channel();
        tx.send(Reply::Working).unwrap();
        let stops = Cell::new(0);
        let got = await_page(&rx, SOON * 20, SOON * 20, || true, || {
            stops.set(stops.get() + 1);
            tx.send(Reply::Working).unwrap();
            tx.send(Reply::Page(page())).unwrap();
        });
        assert!(matches!(got, Some(Ok(_))));
        assert_eq!(stops.get(), 1);
    }

    #[test]
    fn only_the_browser_in_front_is_asked_and_a_closed_one_is_forgotten() {
        let state = ExtensionState::default();
        let (to, _out) = channel::unbounded_channel();
        state.peers.lock().unwrap().push(Peer { key: 7, browser: Some(42), to });
        assert!(state.peer_of(41).is_none());
        assert_eq!(state.peer_of(42).unwrap().0, 7);
        let (reply, replies) = mpsc::channel();
        state.asked.lock().unwrap().insert("app-1".into(), Asked { peer: 7, reply });
        state.forget(7);
        assert_eq!(state.live(), 0);
        assert!(matches!(replies.try_recv(), Ok(Reply::Failed(_))));
        assert!(state.reply_to("app-1").is_none());
    }
}
