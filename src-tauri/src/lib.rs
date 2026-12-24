//! Glyphio Tauri application: wires the snippet store + engine sidecar, capture/edit/history,
//! settings, the tray, and global hotkeys into one shell.

mod autostart;
mod bridge;
pub mod capture;
mod clipboard;
mod commands;
mod engine;
mod extension;
mod history;
mod install;
mod ipc_bytes;
mod launch;
mod logging;
mod onboarding;
mod paths;
mod permissions;
pub mod platform;
mod settings;
mod shortcuts;
mod startup;
mod sync;
mod tray;
mod updates;
mod watchdog;
mod windows;

use std::sync::{Arc, Mutex};

use tauri::{Emitter, Manager};

use crate::clipboard::ClipStore;
use crate::engine::Supervisor;
use crate::history::HistoryStore;
use crate::paths::AppPaths;
use crate::settings::Settings;
use snippet_store::{ChangeEntity, ChangeOrigin, SnippetStore};

/// Everything the command handlers and background threads share.
pub struct AppState {
    pub paths: AppPaths,
    pub snippets: Arc<SnippetStore>,
    /// Opened on first use, or just after the menu bar is up (see `open_stores_soon`), so a
    /// launch reaches the menu bar without waiting on two databases.
    pub history: Lazy<HistoryStore>,
    /// Clipboard history — what you copy, searchable and pasteable again. Lazy like `history`.
    pub clips: Lazy<ClipStore>,
    /// Which list the palette should open on. Set by whatever summoned it, read once by the
    /// page on load — a window that is hidden rather than destroyed can't be told by an event
    /// it wasn't listening for.
    pub palette_view: Mutex<String>,
    pub supervisor: Supervisor,
    /// Permission session facts, last reading and watcher switch. See `permissions`.
    pub permissions: permissions::PermissionState,
    pub settings: Mutex<Settings>,
    /// Capture results, exact-once delivery sessions, and their menu-bar lifecycle. Keeping these
    /// under one lock prevents a delayed window acknowledgement from racing a newer capture.
    pub capture_feedback: Mutex<tray::CaptureFeedback>,
    /// Why the login item is not working, if it is not; shown in Settings. Set at launch and
    /// after a toggle.
    pub login_item_outcome: Mutex<Option<autostart::Outcome>>,
    /// One-line note about the old login item that could not be removed automatically.
    pub login_item_note: Mutex<Option<String>>,
    /// Which chord does what, and whether the system accepted it. See `shortcuts::registry`.
    pub shortcuts: Mutex<shortcuts::registry::Registry>,
    /// Payloads stashed for bridge-driven windows (`popup` / `form`), keyed by window label;
    /// the window pulls its payload once via `take_pending_payload` on load.
    pub pending_payloads: Mutex<std::collections::HashMap<String, serde_json::Value>>,
    /// Form requests from the engine bridge awaiting user input.
    pub bridge: bridge::BridgeState,
    /// Connected browser extensions. See `extension`.
    pub extension: extension::ExtensionState,
    pub sync: sync::SyncState,
}

/// Restart into a fresh process. The single-instance socket is released first: `restart` starts
/// the replacement before this process exits, and a replacement that still found our socket
/// would hand its launch to us and quit, leaving nothing running.
pub fn app_restart(app: &tauri::AppHandle) -> ! {
    tauri_plugin_single_instance::destroy(app);
    app.restart()
}

/// Settle the login item once at launch: clear what older versions left behind, then read the
/// native item's status and register it if the setting is on and nothing is registered.
fn login_item_at_launch(app: &tauri::AppHandle, want: bool, existing_install: bool) {
    // A portable copy runs from wherever it was plugged in; it never registers itself.
    if paths::location().portable {
        log::info!("login item at launch: skipped for a portable copy");
        return;
    }
    let autostart = &platform::current().autostart;
    let state = app.state::<AppState>();
    let marker = state.paths.root.join(".login-item-migrated");
    if autostart.migrate_legacy(&marker, existing_install) == autostart::Migration::ManualRemoval {
        *state.login_item_note.lock().unwrap() = Some(autostart::MANUAL_REMOVAL_NOTE.into());
    }
    let outcome = autostart.reconcile(want);
    log::info!("login item at launch: {outcome:?}");
    if let autostart::Outcome::Failed(_) | autostart::Outcome::NeedsApproval = outcome {
        *state.login_item_outcome.lock().unwrap() = Some(outcome);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Started by a browser for the extension: pass messages and nothing else.
    if extension::relay::started_by_browser(std::env::args()) {
        std::process::exit(extension::relay::run());
    }
    launch::start();
    if let Some(Err(e)) = startup::command(std::env::args()) {
        eprintln!("glyphio: {e}");
        std::process::exit(2);
    }
    logging::init();
    log::info!(
        "starting glyphio pid={} exe={}",
        std::process::id(),
        std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "<unknown>".into())
    );

    let paths = AppPaths::resolve().expect("resolve app paths");
    // A fresh install never had the old scripted login item, so it must not be asked about
    // Automation just to look for one. Decided before the stores create their files.
    let existing_install = paths.snippets_db.exists();
    let snippets = Arc::new(SnippetStore::open(&paths.snippets_db).expect("open snippet store"));
    let history: Lazy<HistoryStore> = {
        let paths = paths.clone();
        Lazy::new(Box::new(move || {
            let history = HistoryStore::open(&paths).expect("open history store");
            // Captures taken while history was off are kept only while a window shows them.
            if let Err(e) = history.purge_scratch(None) {
                log::warn!("could not empty the scratch captures: {e}");
            }
            history
        }))
    };
    let clips: Lazy<ClipStore> = {
        let paths = paths.clone();
        Lazy::new(Box::new(move || ClipStore::open(&paths).expect("open clipboard store")))
    };
    let settings = Settings::load(&paths.settings_json);
    let sync = sync::SyncState::new(paths.root.join("sync.toml"));

    // Reflect current snippets into the engine config before the daemon starts, unless the
    // config on disk was already made from exactly these snippets, groups and settings.
    match snippets.render_yaml_if_changed(&paths.engine_config, &settings.expansion_policy()) {
        Ok(rendered) => log::info!("engine config {}", if rendered { "rendered" } else { "unchanged" }),
        Err(e) => panic!("initial engine config render: {e}"),
    }

    launch::mark("state-built");
    let state = AppState {
        paths,
        snippets,
        history,
        clips,
        supervisor: Supervisor::new(),
        permissions: Default::default(),
        settings: Mutex::new(settings),
        capture_feedback: Mutex::new(Default::default()),
        login_item_outcome: Mutex::new(None),
        login_item_note: Mutex::new(None),
        shortcuts: Mutex::new(Default::default()),
        pending_payloads: Mutex::new(std::collections::HashMap::new()),
        palette_view: Mutex::new("clipboard".into()),
        bridge: bridge::BridgeState::default(),
        extension: Default::default(),
        sync,
    };

    tauri::Builder::default()
        // Must be registered first. A second process hands its arguments (including any
        // `glyphio://` link, via the plugin's deep-link feature) to this one and exits during
        // builder setup — before a tray icon, hotkey, engine or window exists. The stores above
        // are already open by then (plugins only run inside the builder); SQLite tolerates that,
        // but see the engine-config render in `run` before moving more work ahead of this point.
        // The callback runs in the surviving copy.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            match startup::second_launch_action(&args) {
                startup::SecondLaunch::ShowSettings => {
                    if let Err(e) = windows::open(app, "settings") {
                        log::warn!("could not surface Settings for a second launch: {e}");
                    }
                }
                startup::SecondLaunch::Run(action) => shortcuts::run(app, action),
                startup::SecondLaunch::Ignore => {}
            }
        }))
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(shortcuts::handler)
                .build(),
        )
        .manage(state)
        .setup(move |app| {
            // First, while the system's launch event is still the current one.
            startup::note_launch_event();

            // The images the windows show come from the data root. The static asset scope in
            // tauri.conf.json covers the macOS profile path only; Linux keeps the root under
            // `~/.local/share` and a portable copy keeps it beside the app.
            let root = app.state::<AppState>().paths.root.clone();
            if let Err(e) = app.asset_protocol_scope().allow_directory(&root, true) {
                log::warn!("could not allow the data folder for images: {e}");
            }
            let ending = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                platform::told_to_end().await;
                ending.exit(0); // the same way out as Quit
            });
            let open_settings_on_start = startup::should_open_settings(std::env::args());

            // Start as a menu-bar agent; opening a window promotes us to a regular app and
            // closing the last one demotes us again (windows::sync_activation_policy).
            platform::current().shell.init_agent(app.handle());

            // Watch the clipboard. The loop re-reads the setting each tick, so this is
            // started unconditionally and does nothing while history is switched off.
            clipboard::watch(app.handle());

            tray::build(app.handle())?;
            permissions::start_watcher(app.handle());
            permissions::sync_tray(app.handle());
            launch::mark("tray-ready");
            open_stores_soon(app.handle());
            // A refused chord is not fatal; it is recorded, logged and shown in Settings.
            shortcuts::register(app.handle());

            let (launch_at_login, setup_done) = {
                let state = app.state::<AppState>();
                let s = state.settings.lock().unwrap();
                (s.launch_at_login, s.onboarding_completed)
            };
            // The setup window asks first; a fresh install registers nothing until it is answered.
            login_item_at_launch(
                app.handle(),
                launch_at_login && startup::may_register_login_item(setup_done),
                existing_install,
            );

            // Notify open windows on store changes. Remote-origin changes (applied by the sync
            // engine, bypassing the command layer) must also regenerate the engine's config here.
            let handle = app.handle().clone();
            {
                let state = app.state::<AppState>();
                let store = state.snippets.clone();
                let engine_config = state.paths.engine_config.clone();
                state.snippets.add_change_listener(move |ev| {
                    if ev.origin == ChangeOrigin::Remote && ev.entity == ChangeEntity::Snippet {
                        let policy = handle
                            .state::<AppState>()
                            .settings
                            .lock()
                            .unwrap()
                            .expansion_policy();
                        if let Err(e) = store.render_yaml_with_policy(&engine_config, &policy) {
                            log::error!("YAML regen after remote sync failed: {e}");
                        }
                    }
                    let event = match ev.entity {
                        ChangeEntity::Snippet => "snippets-changed",
                        ChangeEntity::Group => "groups-changed",
                    };
                    let _ = handle.emit(event, ev.clone());
                });
            }

            // The engine's callback socket must be listening before the daemon starts —
            // a popup/form trigger fired right after launch has to find it.
            bridge::start(app.handle());
            extension::start(app.handle());

            // Launch the supervised expansion-engine daemon off the main thread: clearing a
            // stale daemon can wait briefly for its lock.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let state = handle.state::<AppState>();
                if let Err(e) = state.supervisor.start(&handle, &state.paths) {
                    log::error!("failed to start engine daemon: {e}");
                }
                launch::mark("engine-spawned");
            });

            // Resume a previous sync session silently, if one is configured.
            sync::init(app.handle());

            // Invite links (glyphio://join?...) — forward to the settings window, which shows
            // a confirmation before anything is applied (never silently: any webpage can fire
            // a URL scheme, and reconfiguring sync silently would be a redirection attack).
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let handle = app.handle().clone();
                app.deep_link().on_open_url(move |event| {
                    for u in event.urls() {
                        let _ = windows::open(&handle, "settings");
                        let _ = handle.emit("invite-link", u.to_string());
                    }
                });
            }

            // A login launch keeps Glyphio in the menu bar; an ordinary launch opens Settings.
            let completed = app.state::<AppState>().settings.lock().unwrap().onboarding_completed;
            // A copy running from a disk image or a translocated path, or a second installed
            // copy, is shown in setup whatever its progress: it decides whether grants stick.
            let install_attention = open_settings_on_start && install::current(app.handle()).needs_attention();
            match startup::launch_surface(open_settings_on_start, completed && !install_attention) {
                startup::LaunchSurface::Setup => windows::open_setup(app.handle())?,
                startup::LaunchSurface::Settings => windows::open(app.handle(), "settings")?,
                startup::LaunchSurface::Nothing => {}
            }

            // The palette is deliberately NOT built ahead of time: a macOS window can only be
            // shown on the Space it was created on, so a pre-built one is invisible the moment
            // the user is in a full-screen app. See windows::toggle_palette.

            // Park the silent-capture worker while we're launching anyway: creating its
            // window activates the app, and a capture is the wrong moment for that.
            if app
                .state::<AppState>()
                .settings
                .lock()
                .unwrap()
                .wants_silent_worker()
            {
                if let Err(e) = windows::ensure_silent_editor(app.handle()) {
                    log::warn!("could not park the silent capture worker: {e}");
                }
            }

            // Look for a newer release, quietly. Nothing is downloaded and no window opens —
            // the answer waits in Settings → About until the user goes looking for it.
            updates::check_in_background(app.handle());
            watchdog::start(app.handle());
            // Started by a command with no copy running yet: do it now that everything is up.
            if let Some(Ok(action)) = startup::command(std::env::args()) {
                shortcuts::run(app.handle(), action);
            }
            launch::mark("setup-done");
            Ok(())
        })
        .invoke_handler(watched(tauri::generate_handler![
            commands::list_snippets,
            commands::create_snippet,
            commands::update_snippet,
            commands::delete_snippet,
            commands::list_groups,
            commands::create_group,
            commands::update_group,
            commands::delete_group,
            commands::export_snippets,
            commands::preview_import,
            commands::import_snippets,
            commands::get_settings,
            extension::manifests::extension_status,
            extension::manifests::extension_connect,
            extension::manifests::extension_disconnect,
            extension::manifests::extension_reveal,
            commands::save_settings,
            commands::save_capture,
            commands::update_capture,
            commands::list_captures,
            commands::get_capture,
            commands::render_banner_strip,
            commands::read_capture_png,
            commands::copy_stored_capture,
            commands::export_stored_capture,
            commands::save_file,
            commands::copy_image_to_clipboard,
            commands::ocr_image,
            commands::delete_capture,
            commands::close_editor,
            commands::clear_captures,
            commands::trigger_capture,
            commands::login_item_notice,
            onboarding::onboarding_state,
            onboarding::onboarding_update,
            onboarding::open_setup,
            install::install_status,
            paths::app_mode,
            shortcuts::shortcut_test,
            commands::diagnostics,
            install::install_move,
            install::install_dismiss_duplicates,
            onboarding::onboarding_set_login_item,
            onboarding::onboarding_open_team,
            permissions::permission_status,
            permissions::permission_watch,
            permissions::permission_request,
            permissions::permission_open_settings,
            permissions::permission_confirm_enabled,
            permissions::permission_repair,
            permissions::permission_import_legacy_flags,
            commands::shortcut_status,
            commands::keyboard_layout,
            commands::scroll_capture_run,
            commands::scroll_capture_cancel,
            commands::scroll_overlay_blurred,
            commands::app_accessibility_status,
            commands::request_accessibility,
            commands::open_window,
            commands::open_history_view,
            commands::open_capture,
            commands::take_pending_capture,
            commands::check_for_update,
            commands::install_update,
            commands::capture_delivery_finished,
            commands::preview_edit,
            commands::preview_discard,
            commands::preview_close,
            commands::take_pending_payload,
            commands::list_clips,
            commands::palette_view,
            commands::palette_view_set,
            commands::clipboard_use,
            commands::clip_set_pinned,
            commands::delete_clip,
            commands::clear_clips,
            commands::form_submit,
            commands::form_cancel,
            commands::accessibility_status,
            commands::secure_input_status,
            commands::engine_exhausted,
            commands::engine_blocked,
            commands::open_accessibility_settings,
            commands::restart_engine,
            commands::screen_recording_status,
            commands::request_screen_recording,
            commands::open_screen_recording_settings,
            commands::relaunch_app,
            commands::palette_hide,
            commands::palette_exec,
            commands::palette_capture,
            commands::reload_all,
            sync::get_sync_config,
            sync::save_sync_config,
            sync::sync_status,
            sync::sync_now,
            sync::sync_sign_in,
            sync::sync_set_token,
            sync::sync_sign_out,
            sync::sync_team_members,
            sync::sync_join_team,
            sync::sync_leave_team,
            sync::personal_sync_create,
            sync::personal_sync_join,
            sync::personal_sync_disable,
            sync::personal_sync_key,
            sync::sync_device_link,
            sync::copy_sync_secret,
            sync::set_group_team,
            sync::parse_invite,
            sync::apply_invite,
        ]))
        .build(tauri::generate_context!())
        .expect("error building Glyphio")
        .run(|app_handle, event| match event {
            // Closing the main window HIDES it instead of destroying it: Glyphio is a menu-bar
            // service, so the window is a surface that comes and goes while the app keeps
            // running (expansion, hotkeys, tray all stay live). Hiding (vs. destroying) also
            // keeps the app from ever dropping to zero windows — the state where macOS could
            // tear the process down — and makes reopening from the tray instant. Transient
            // windows (editor/capture/popup/form/palette) close normally.
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::CloseRequested { api, .. },
                ..
            } => {
                // Last chance to measure the frame — after this the window is hidden or gone.
                windows::save_geometry(app_handle, &label);
                if label == "settings" {
                    if let Some(win) = app_handle.get_webview_window(&label) {
                        let _ = win.hide();
                    }
                    api.prevent_close();
                    windows::settings_hidden(app_handle);
                }
                // With this window going away Glyphio may be back to a menu-bar-only service:
                // drop the Dock icon unless another real window is still up.
                windows::sync_activation_policy(app_handle, Some(&label));
            }
            // A destroyed window (editor, capture viewer) leaves the same question open —
            // CloseRequested doesn't fire when a window is closed programmatically.
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::Destroyed,
                ..
            } => {
                // The selection overlay going away by any route Glyphio did not ask for (focus
                // lost, closed by the system) must not leave the capture waiting on it.
                if windows::scroll_overlay_destroyed_unexpectedly(app_handle, &label) {
                    tray::capture_selection_abandoned(app_handle);
                }
                // A capture taken with history off lives only as long as a window showing it.
                let shown = label == "editor"
                    || label == windows::PREVIEW
                    || label.starts_with("capture-");
                if shown && !windows::shows_a_capture(app_handle, &label) {
                    let _ = app_handle.state::<AppState>().history.purge_scratch(None);
                }
                windows::sync_activation_policy(app_handle, Some(&label));
            }
            // Relaunching the app (`open -a Glyphio`, Launchpad, Finder) while it's already
            // running fires Reopen — surface the settings window frontmost, like clicking
            // a Dock icon would for a regular app.
            ref event if platform::is_reopen(event) => {
                let _ = windows::open(app_handle, "settings");
            }
            // The settings window is opened during setup, but an accessory app can lose
            // the initial focus race (macOS hands focus back to the previously active app
            // while we're still launching). Re-assert once launch completes.
            tauri::RunEvent::Ready => {
                if startup::should_open_settings(std::env::args()) {
                    for label in ["setup", "settings"] {
                        if let Some(win) = app_handle.get_webview_window(label) {
                            let _ = win.set_focus();
                        }
                    }
                }
            }
            // Belt-and-suspenders: should every window still end up closed, keep the process
            // alive on a window-driven exit. Only an explicit quit (tray) carries a code.
            tauri::RunEvent::ExitRequested { code, api, .. } => {
                if code.is_none() {
                    api.prevent_exit();
                } else {
                    windows::save_all_geometry(app_handle);
                    capture::restore_browser_accessibility();
                    {
                        let state = app_handle.state::<AppState>();
                        state.supervisor.stop(&state.paths);
                    }
                }
            }
            // Tray "Quit" and ⌘Q (both predefined menu items) fire `Exit` — clean up the engine
            // here, else the daemon/worker are orphaned and block the next launch.
            tauri::RunEvent::Exit => {
                windows::save_all_geometry(app_handle);
                capture::restore_browser_accessibility();
                {
                        let state = app_handle.state::<AppState>();
                        state.supervisor.stop(&state.paths);
                    }
            }
            _ => {}
        });
}

/// The command handler, with each command noted for the debug main-thread watchdog.
fn watched(
    handler: impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    move |invoke| {
        watchdog::note_command(invoke.message.command());
        handler(invoke)
    }
}

/// A store opened the first time it is used. See [`AppState::history`].
pub type Lazy<T> = std::sync::LazyLock<T, Box<dyn FnOnce() -> T + Send>>;

/// Open History and the clipboard store off the main thread once the menu bar is up, so the
/// first capture or palette does not pay for it either.
fn open_stores_soon(app: &tauri::AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        std::sync::LazyLock::force(&state.history);
        std::sync::LazyLock::force(&state.clips);
        launch::mark("stores-open");
    });
}
