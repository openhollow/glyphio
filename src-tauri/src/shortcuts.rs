//! Global capture hotkeys (Tauri replacement for Checkpoint's `chrome.commands`).
//!
//! The plugin is built once in `lib.rs` with [`handler`]; accelerators are (re)registered from
//! the current settings by [`register`], so editing a shortcut in Settings takes effect live.

pub mod registry;

use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

use crate::AppState;
use registry::{Action, Binding, Registrar, Registration, ShortcutStatus, TestOutcome};

/// The one key a running scrolling capture borrows.
const STOP_KEY: &str = "Escape";
/// Whether [`STOP_KEY`] is currently ours. Escape belongs to whatever is in front, so it is
/// only registered while a capture is scrolling — and this flag makes sure a user who has bound
/// Escape to something of their own still gets their binding the rest of the time.
static STOP_KEY_ARMED: AtomicBool = AtomicBool::new(false);

/// What each capture binding is called, in the order of `Settings::capture_shortcuts`.
const CAPTURE_LABELS: [&str; 14] = [
    "Visible area",
    "Region (snip)",
    "Full window",
    "Frontmost window",
    "Browser page",
    "Scrolling area",
    "Scrolling page",
    "Visible area (clipboard)",
    "Region (clipboard)",
    "Full window (clipboard)",
    "Frontmost window (clipboard)",
    "Browser page (clipboard)",
    "Scrolling area (clipboard)",
    "Scrolling page (clipboard)",
];

/// Validate shortcuts at the same boundary that persists them. The recorder catches these
/// mistakes immediately, while this guard keeps another caller of `save_settings` from writing
/// a binding that the global-shortcut plugin will later ignore or dispatch ambiguously.
pub fn validate_settings(settings: &crate::settings::Settings) -> anyhow::Result<()> {
    let captures = settings.capture_shortcuts();
    let mut configured: Vec<(&str, Shortcut)> = Vec::new();

    for ((accelerator, _, _), label) in captures.iter().zip(CAPTURE_LABELS) {
        validate_one(accelerator, label, true, &mut configured)?;
    }
    for (accelerator, label) in [
        (&settings.shortcut_open_history, "Open capture history"),
        (&settings.shortcut_open_palette, "Snippet search"),
        (&settings.shortcut_open_clipboard, "Open clipboard history"),
    ] {
        validate_one(accelerator, label, false, &mut configured)?;
    }
    Ok(())
}

fn validate_one<'a>(
    accelerator: &'a str,
    label: &'a str,
    is_capture: bool,
    configured: &mut Vec<(&'a str, Shortcut)>,
) -> anyhow::Result<()> {
    if accelerator.trim().is_empty() {
        return Ok(());
    }
    let shortcut = Shortcut::from_str(accelerator)
        .map_err(|error| anyhow::anyhow!("{label}: invalid shortcut {accelerator:?}: {error}"))?;
    if is_capture {
        let os = crate::platform::reserved::current_os();
        if let Some(reason) = crate::platform::reserved::reason(os, &shortcut) {
            anyhow::bail!("{label}: {accelerator} is {reason}");
        }
    }
    if let Some((other, _)) = configured.iter().find(|(_, value)| *value == shortcut) {
        anyhow::bail!("{label}: {accelerator} is already used by {other}");
    }
    configured.push((label, shortcut));
    Ok(())
}

/// Borrow Escape for the duration of a scrolling capture — the one way to stop one early.
///
/// Best-effort, and worth logging when it fails: if the system won't hand Escape over, the
/// capture can only run to the bottom of the content or to the frame cap.
pub fn arm_stop_key(app: &AppHandle) {
    match Shortcut::from_str(STOP_KEY) {
        Ok(sc) => match app.global_shortcut().register(sc) {
            Ok(()) => STOP_KEY_ARMED.store(true, Ordering::SeqCst),
            Err(e) => log::warn!("could not take {STOP_KEY} for the scrolling capture: {e}"),
        },
        Err(e) => log::warn!("invalid stop accelerator {STOP_KEY:?}: {e}"),
    }
}

/// Give Escape back.
pub fn release_stop_key(app: &AppHandle) {
    if !STOP_KEY_ARMED.swap(false, Ordering::SeqCst) {
        return;
    }
    if let Ok(sc) = Shortcut::from_str(STOP_KEY) {
        if let Err(e) = app.global_shortcut().unregister(sc) {
            log::warn!("could not give {STOP_KEY} back: {e}");
        }
    }
}

/// Settings fields holding the capture chords, in the order of `Settings::capture_shortcuts`.
const CAPTURE_KEYS: [&str; 14] = [
    "shortcutCaptureVisible",
    "shortcutCaptureSnip",
    "shortcutCaptureFull",
    "shortcutCaptureFrontWindow",
    "shortcutCapturePage",
    "shortcutCaptureScroll",
    "shortcutCaptureScrollPage",
    "shortcutCaptureVisibleSilent",
    "shortcutCaptureSnipSilent",
    "shortcutCaptureFullSilent",
    "shortcutCaptureFrontWindowSilent",
    "shortcutCapturePageSilent",
    "shortcutCaptureScrollSilent",
    "shortcutCaptureScrollPageSilent",
];

/// Every binding the settings describe, captures first: that order is what "first listed wins"
/// means when two actions share a chord.
fn bindings(s: &crate::settings::Settings) -> Vec<Binding> {
    let mut out: Vec<Binding> = s
        .capture_shortcuts()
        .iter()
        .zip(CAPTURE_KEYS)
        .map(|((acc, mode, silent), key)| Binding {
            key,
            action: Action::Capture {
                mode,
                silent: *silent,
            },
            accelerator: acc.to_string(),
        })
        .collect();
    for (key, action, acc) in [
        ("shortcutOpenHistory", Action::OpenHistory, &s.shortcut_open_history),
        ("shortcutOpenPalette", Action::OpenPalette, &s.shortcut_open_palette),
        ("shortcutOpenClipboard", Action::OpenClipboard, &s.shortcut_open_clipboard),
    ] {
        out.push(Binding {
            key,
            action,
            accelerator: acc.clone(),
        });
    }
    out
}

/// The real registrar. It never lets go of Escape while a scrolling capture has borrowed it,
/// even if the user has also bound Escape to something.
struct PluginRegistrar<'a>(&'a AppHandle);

impl Registrar for PluginRegistrar<'_> {
    fn register(&mut self, chord: Shortcut) -> Result<(), String> {
        self.0
            .global_shortcut()
            .register(chord)
            .map_err(|e| e.to_string())
    }
    fn unregister(&mut self, chord: Shortcut) -> Result<(), String> {
        if STOP_KEY_ARMED.load(Ordering::SeqCst)
            && Shortcut::from_str(STOP_KEY).is_ok_and(|stop| stop == chord)
        {
            return Ok(());
        }
        self.0
            .global_shortcut()
            .unregister(chord)
            .map_err(|e| e.to_string())
    }
}

/// Bring the system's registrations in line with the current settings and say what happened to
/// each binding. Only chords that changed are touched, so saving an unrelated setting makes no
/// register or unregister call and the borrowed Escape is never involved.
pub fn register(app: &AppHandle) -> Vec<ShortcutStatus> {
    let state = app.state::<AppState>();
    let wanted = bindings(&state.settings.lock().unwrap());
    if let Some(desktop) = &crate::platform::current().desktop_shortcuts {
        return register_with_desktop(app, &wanted, &**desktop);
    }
    let status = state
        .shortcuts
        .lock()
        .unwrap()
        .apply(&wanted, &mut PluginRegistrar(app));
    crate::tray::set_shortcut_problem(app, problem_summary(&status));
    status
}

/// Where the desktop does the binding: the registry only settles duplicates and invalid chords,
/// and the desktop's answer, which can take as long as its dialog is open, corrects the rest.
fn register_with_desktop(
    app: &AppHandle,
    wanted: &[Binding],
    desktop: &dyn crate::platform::DesktopShortcuts,
) -> Vec<ShortcutStatus> {
    struct AcceptAll;
    impl Registrar for AcceptAll {
        fn register(&mut self, _: Shortcut) -> Result<(), String> {
            Ok(())
        }
        fn unregister(&mut self, _: Shortcut) -> Result<(), String> {
            Ok(())
        }
    }
    let state = app.state::<AppState>();
    // The desktop keeps what it already has when nothing changed, and so does its last answer.
    let previous = state.shortcuts.lock().unwrap().status().to_vec();
    let status = state.shortcuts.lock().unwrap().apply(wanted, &mut AcceptAll);
    let offered = status
        .iter()
        .zip(wanted)
        .filter(|(s, _)| s.registration == Registration::Registered)
        .filter_map(|(_, b)| {
            Some(crate::platform::DesktopShortcut {
                id: b.key,
                description: label(b.key).to_string(),
                chord: Shortcut::from_str(&b.accelerator).ok()?,
            })
        })
        .collect();
    let (pressed, answer) = (app.clone(), app.clone());
    let changed = desktop.bind(
        offered,
        Box::new(move |id| {
            let chord = pressed.state::<AppState>().shortcuts.lock().unwrap().chord(id);
            if let Some(chord) = chord {
                press(&pressed, &chord);
            }
        }),
        Box::new(move |result| {
            let (assigned, reason) = match result {
                Ok(ids) => (ids, "your desktop left it unassigned".to_string()),
                Err(e) => (Vec::new(), e),
            };
            log::info!("desktop shortcuts: {} assigned", assigned.len());
            let status = answer.state::<AppState>().shortcuts.lock().unwrap().settle(&assigned, &reason);
            crate::tray::set_shortcut_problem(&answer, problem_summary(&status));
        }),
    );
    if changed {
        crate::tray::set_shortcut_problem(app, problem_summary(&status));
        return status;
    }
    let assigned: Vec<String> = previous
        .iter()
        .filter(|s| s.registration == Registration::Registered)
        .map(|s| s.key.to_string())
        .collect();
    let reason = previous
        .iter()
        .find_map(|s| match &s.registration {
            Registration::Refused(r) => Some(r.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let status = state.shortcuts.lock().unwrap().settle(&assigned, &reason);
    status
}

/// The words the shortcut settings use for `key`'s action.
fn label(key: &str) -> &'static str {
    match key {
        "shortcutOpenHistory" => "Open capture history",
        "shortcutOpenPalette" => "Snippet search",
        "shortcutOpenClipboard" => "Open clipboard history",
        _ => CAPTURE_KEYS.iter().position(|k| *k == key).map_or("Glyphio", |i| CAPTURE_LABELS[i]),
    }
}

/// The last results, without registering anything.
pub fn status(app: &AppHandle) -> Vec<ShortcutStatus> {
    app.state::<AppState>().shortcuts.lock().unwrap().status().to_vec()
}

/// Listen for `key`'s chord for [`registry::TEST_WINDOW`] through the normal handler, and say
/// whether a press arrived. Returns as soon as it does.
#[tauri::command]
pub async fn shortcut_test(app: AppHandle, key: String) -> TestOutcome {
    if let Err(outcome) = app.state::<AppState>().shortcuts.lock().unwrap().begin_test(&key, Instant::now()) {
        return outcome;
    }
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if let Some(outcome) = app.state::<AppState>().shortcuts.lock().unwrap().test_result(Instant::now()) {
            return outcome;
        }
    }
}

/// One row of the diagnostics view: the settings key, its chord and what the system said.
#[derive(serde::Serialize)]
pub struct DiagnosticRow {
    pub key: &'static str,
    pub accelerator: String,
    #[serde(flatten)]
    pub registration: Registration,
}

pub fn diagnostic_rows(app: &AppHandle) -> Vec<DiagnosticRow> {
    let state = app.state::<AppState>();
    let wanted = bindings(&state.settings.lock().unwrap());
    let status = state.shortcuts.lock().unwrap().status().to_vec();
    wanted
        .into_iter()
        .map(|b| DiagnosticRow {
            key: b.key,
            registration: status
                .iter()
                .find(|s| s.key == b.key)
                .map(|s| s.registration.clone())
                .unwrap_or(Registration::Empty),
            accelerator: b.accelerator,
        })
        .collect()
}

/// The notice for the tray when any binding was refused or invalid.
fn problem_summary(status: &[ShortcutStatus]) -> bool {
    status.iter().any(|s| {
        matches!(
            s.registration,
            Registration::Refused(_) | Registration::Invalid(_)
        )
    })
}

/// Global handler installed on the plugin; dispatches a fired shortcut to its action.
pub fn handler(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    if event.state() != ShortcutState::Pressed {
        return;
    }
    // Checked before anything configured: while a scrolling capture is running, Escape means
    // "stop now and keep the frames" and nothing else.
    if STOP_KEY_ARMED.load(Ordering::SeqCst)
        && Shortcut::from_str(STOP_KEY).is_ok_and(|stop| &stop == shortcut)
    {
        crate::capture::scroll::request_stop();
        return;
    }
    press(app, shortcut);
}

/// A chord of ours was pressed: hand it to a listening Test button, or do what it is bound to.
fn press(app: &AppHandle, shortcut: &Shortcut) {
    let action = {
        let state = app.state::<AppState>();
        let mut registry = state.shortcuts.lock().unwrap();
        // A Test button is listening for this chord: record the press and do nothing else.
        if registry.intercept(shortcut, Instant::now()) {
            return;
        }
        match registry.lookup(shortcut) {
            Some(action) if registry.should_fire(action, Instant::now()) => action,
            _ => return,
        }
    };
    run(app, action);
}

/// Do what a shortcut or a `glyphio --capture` command asks for.
pub fn run(app: &AppHandle, action: Action) {
    let app = app.clone();
    match action {
        Action::Capture { mode, silent } => dispatch_capture(app, mode, silent),
        Action::OpenHistory => {
            let inner = app.clone();
            let _ = app.run_on_main_thread(move || {
                let _ = crate::commands::open_history_view(inner.clone());
            });
        }
        Action::OpenPalette => {
            let inner = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Err(e) = crate::windows::toggle_palette(&inner, None) {
                    log::error!("palette failed: {e}");
                }
            });
        }
        Action::OpenClipboard => {
            let inner = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Err(e) = crate::windows::toggle_palette(&inner, Some("clipboard")) {
                    log::error!("palette failed: {e}");
                }
            });
        }
    }
}

fn dispatch_capture(app: AppHandle, mode: &'static str, silent: bool) {
    // Cheap: begins the lifecycle and queues the request for the capture worker.
    let delivery = silent.then_some(crate::capture::Delivery::Silent);
    crate::capture::trigger_or_report(&app, mode, delivery);
}

#[cfg(test)]
mod tests {
    use super::{bindings, CAPTURE_KEYS};
    use super::validate_settings;
    use crate::settings::Settings;

    #[test]
    fn accepts_a_recorded_command_shift_chord() {
        let settings = Settings {
            shortcut_capture_full: "Command+Shift+S".into(),
            ..Settings::default()
        };
        validate_settings(&settings).unwrap();
    }

    #[test]
    fn rejects_invalid_reserved_and_colliding_capture_shortcuts() {
        let invalid = Settings {
            shortcut_capture_full: "Command+DefinitelyNotAKey".into(),
            ..Settings::default()
        };
        assert!(validate_settings(&invalid)
            .unwrap_err()
            .to_string()
            .contains("invalid"));

        // Whatever this platform lists first.
        let (chord, reason) = crate::platform::reserved::reserved_for(crate::platform::reserved::current_os())[0];
        let reserved = Settings {
            shortcut_capture_full: chord.into(),
            ..Settings::default()
        };
        assert!(validate_settings(&reserved).unwrap_err().to_string().contains(reason));

        let colliding = Settings {
            shortcut_capture_visible: "Shift+Option+KeyS".into(),
            ..Settings::default()
        };
        assert!(validate_settings(&colliding)
            .unwrap_err()
            .to_string()
            .contains("already used by Visible area"));
    }

    #[test]
    fn an_empty_capture_shortcut_is_a_deliberate_clear() {
        let settings = Settings {
            shortcut_capture_full: String::new(),
            ..Settings::default()
        };
        validate_settings(&settings).unwrap();
    }

    #[test]
    fn every_binding_key_is_a_settings_field() {
        let json = serde_json::to_value(Settings::default()).unwrap();
        for b in bindings(&Settings::default()) {
            assert!(json.get(b.key).is_some(), "{} is not a settings field", b.key);
        }
        assert_eq!(CAPTURE_KEYS.len(), Settings::default().capture_shortcuts().len());
    }
}
