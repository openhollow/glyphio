//! Global shortcuts through the desktop's GlobalShortcuts portal, for Wayland, where an app may
//! not grab keys itself. The desktop owns the final word: it may show its own dialog, give an
//! action another chord than the one Glyphio prefers, or leave it unassigned.
//!
//! Desktops without the portal can still start captures: `glyphio --capture <mode>` hands the
//! request to the running copy, so any desktop's own keyboard settings can bind it
//! (`crate::startup`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};
use tokio::sync::oneshot;

use crate::platform::{DesktopShortcut, DesktopShortcuts};

/// A dialog may be on screen while the desktop answers, but a portal that never does must not
/// leave the shortcuts looking healthy.
const ANSWER_LIMIT: Duration = Duration::from_secs(120);

/// What to do instead when the desktop offers no portal.
const NO_PORTAL: &str = "this desktop doesn't let apps set shortcuts; add one in its keyboard settings that runs \
     `glyphio --capture snip`";

#[derive(Default)]
pub struct Portal {
    current: Mutex<Current>,
}

#[derive(Default)]
struct Current {
    wanted: Vec<DesktopShortcut>,
    /// Dropping it ends the running session.
    stop: Option<oneshot::Sender<()>>,
}

impl DesktopShortcuts for Portal {
    fn bind(
        &self,
        wanted: Vec<DesktopShortcut>,
        fired: Box<dyn Fn(&str) + Send + Sync>,
        answered: Box<dyn FnOnce(Result<Vec<String>, String>) + Send>,
    ) -> bool {
        let mut current = self.current.lock().unwrap();
        if current.stop.as_ref().is_some_and(|s| !s.is_closed()) && current.wanted == wanted {
            return false; // binding again would make some desktops ask again
        }
        let (stop, stopped) = oneshot::channel();
        *current = Current { wanted: wanted.clone(), stop: Some(stop) };
        if wanted.is_empty() {
            return true;
        }
        tauri::async_runtime::spawn(async move {
            run(wanted, Arc::from(fired), answered, stopped).await;
        });
        true
    }
}

async fn run(
    wanted: Vec<DesktopShortcut>,
    fired: Arc<dyn Fn(&str) + Send + Sync>,
    answered: Box<dyn FnOnce(Result<Vec<String>, String>) + Send>,
    mut stopped: oneshot::Receiver<()>,
) {
    // Plasma 5 has the portal but never assigns anything: it only opens System Settings, at every
    // launch, on a page that doesn't list the app.
    let plasma = std::env::var("KDE_SESSION_VERSION").ok();
    if plasma.as_deref() == Some("5") {
        return answered(Err(NO_PORTAL.into()));
    }
    super::portal::introduce().await;
    let portal = match GlobalShortcuts::new().await {
        Ok(p) => p,
        Err(e) => {
            log::info!("no shortcuts portal: {e}");
            return answered(Err(NO_PORTAL.into()));
        }
    };
    let session = match portal.create_session().await {
        Ok(s) => s,
        Err(e) => {
            log::info!("the shortcuts portal gave no session: {e}");
            return answered(Err(NO_PORTAL.into()));
        }
    };
    // Listening before binding, so a press right after the dialog closes is not missed.
    let mut presses = match portal.receive_activated().await {
        Ok(s) => Box::pin(s),
        Err(e) => return answered(Err(format!("the desktop's shortcuts service failed: {e}"))),
    };
    let list: Vec<NewShortcut> = wanted
        .iter()
        .map(|w| NewShortcut::new(w.id, &w.description).preferred_trigger(trigger(&w.chord).as_deref()))
        .collect();
    let bind = async {
        let request = portal.bind_shortcuts(&session, &list, None).await?;
        // Plasma also lists the shortcuts the person declined, with no keys. Other desktops may
        // leave the keys out of ones that do work.
        request.response().map(|r| {
            let assigned = r.shortcuts().iter().filter(|s| plasma.is_none() || !s.trigger_description().is_empty());
            assigned.map(|s| s.id().to_string()).collect::<Vec<_>>()
        })
    };
    let result = tokio::select! {
        r = tokio::time::timeout(ANSWER_LIMIT, bind) => match r {
            Ok(Ok(ids)) => Ok(ids),
            Ok(Err(e)) => Err(format!("the desktop did not assign the shortcuts: {e}")),
            Err(_) => Err("the desktop never answered about the shortcuts".to_string()),
        },
        _ = &mut stopped => {
            let _ = session.close().await;
            return;
        }
    };
    let bound = result.is_ok();
    answered(result);
    if !bound {
        let _ = session.close().await;
        return;
    }
    loop {
        tokio::select! {
            press = presses.next() => match press {
                // The portal tells each app only about its own shortcuts.
                Some(p) => fired(p.shortcut_id()),
                None => break,
            },
            _ = &mut stopped => break,
        }
    }
    let _ = session.close().await;
}

/// `chord` in the XDG shortcuts notation (`CTRL+SHIFT+s`): modifiers by their XDG names, the key
/// by its keysym. `None` when the key has no name there; the desktop then offers no default.
fn trigger(chord: &Shortcut) -> Option<String> {
    let key = keysym(chord.key)?;
    let mut out = String::new();
    for (m, name) in [
        (Modifiers::CONTROL, "CTRL+"),
        (Modifiers::ALT, "ALT+"),
        (Modifiers::SHIFT, "SHIFT+"),
        (Modifiers::SUPER, "LOGO+"),
    ] {
        if chord.mods.contains(m) {
            out.push_str(name);
        }
    }
    Some(out + &key)
}

fn keysym(code: Code) -> Option<String> {
    let name = code.to_string();
    if let Some(letter) = name.strip_prefix("Key") {
        return Some(letter.to_ascii_lowercase());
    }
    if let Some(digit) = name.strip_prefix("Digit") {
        return Some(digit.to_string());
    }
    if name.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok()) {
        return Some(name);
    }
    let named = match code {
        Code::Space => "space",
        Code::Enter => "Return",
        Code::Tab => "Tab",
        Code::Escape => "Escape",
        Code::Backspace => "BackSpace",
        Code::Delete => "Delete",
        Code::Insert => "Insert",
        Code::Home => "Home",
        Code::End => "End",
        Code::PageUp => "Page_Up",
        Code::PageDown => "Page_Down",
        Code::ArrowUp => "Up",
        Code::ArrowDown => "Down",
        Code::ArrowLeft => "Left",
        Code::ArrowRight => "Right",
        Code::PrintScreen => "Print",
        Code::Minus => "minus",
        Code::Equal => "equal",
        Code::Comma => "comma",
        Code::Period => "period",
        Code::Slash => "slash",
        Code::Semicolon => "semicolon",
        Code::Quote => "apostrophe",
        Code::Backquote => "grave",
        Code::Backslash => "backslash",
        Code::BracketLeft => "bracketleft",
        Code::BracketRight => "bracketright",
        _ => return None,
    };
    Some(named.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn chords_are_written_the_way_the_portal_reads_them() {
        let t = |s: &str| trigger(&Shortcut::from_str(s).unwrap());
        assert_eq!(t("Alt+Shift+KeyS").as_deref(), Some("ALT+SHIFT+s"));
        assert_eq!(t("Control+Shift+Space").as_deref(), Some("CTRL+SHIFT+space"));
        assert_eq!(t("Command+Digit4").as_deref(), Some("LOGO+4"));
        assert_eq!(t("F9").as_deref(), Some("F9"));
        assert_eq!(t("Control+NumpadAdd"), None);
    }

    #[test]
    fn every_default_shortcut_has_a_portal_name() {
        let s = crate::settings::Settings::default();
        let mut chords: Vec<String> = s.capture_shortcuts().iter().map(|(a, _, _)| a.to_string()).collect();
        chords.extend([s.shortcut_open_history, s.shortcut_open_palette, s.shortcut_open_clipboard]);
        for c in chords.iter().filter(|c| !c.is_empty()) {
            assert!(trigger(&Shortcut::from_str(c).unwrap()).is_some(), "{c}");
        }
    }
}
