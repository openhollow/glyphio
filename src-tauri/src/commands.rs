//! Tauri command surface exposed to the webview frontend.

use tauri::{AppHandle, Manager, State};

use snippet_store::{Group, GroupUpdate, NewGroup, NewSnippet, Snippet, SnippetUpdate};
use tauri::Emitter;

use crate::history::{CaptureMeta, NewCapture};
use crate::settings::Settings;
use crate::AppState;

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ---- snippets --------------------------------------------------------------
// Every mutation regenerates the engine config; its file-watcher hot-reloads it.

fn regen_yaml(state: &AppState) -> CmdResult<()> {
    let policy = state.settings.lock().unwrap().expansion_policy();
    state
        .snippets
        .render_yaml_with_policy(&state.paths.engine_config, &policy)
        .map_err(err)
}

#[tauri::command]
pub fn list_snippets(state: State<AppState>) -> CmdResult<Vec<Snippet>> {
    state.snippets.list().map_err(err)
}

#[tauri::command]
pub fn create_snippet(state: State<AppState>, snippet: NewSnippet) -> CmdResult<Snippet> {
    let s = state.snippets.create(snippet).map_err(err)?;
    regen_yaml(&state)?;
    Ok(s)
}

#[tauri::command]
pub fn update_snippet(
    state: State<AppState>,
    id: String,
    patch: SnippetUpdate,
) -> CmdResult<Snippet> {
    let s = state.snippets.update(&id, patch).map_err(err)?;
    regen_yaml(&state)?;
    Ok(s)
}

#[tauri::command]
pub fn delete_snippet(state: State<AppState>, id: String) -> CmdResult<()> {
    state.snippets.soft_delete(&id).map_err(err)?;
    regen_yaml(&state)
}

// ---- groups ----------------------------------------------------------------
// Groups are organizational (UI only) — they don't change the generated YAML, so no regen needed.

#[tauri::command]
pub fn list_groups(state: State<AppState>) -> CmdResult<Vec<Group>> {
    state.snippets.list_groups().map_err(err)
}

#[tauri::command]
pub fn create_group(app: AppHandle, state: State<AppState>, group: NewGroup) -> CmdResult<Group> {
    let g = state.snippets.create_group(group).map_err(err)?;
    let _ = app.emit("groups-changed", ());
    Ok(g)
}

#[tauri::command]
pub fn update_group(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    patch: GroupUpdate,
) -> CmdResult<()> {
    state.snippets.update_group(&id, patch).map_err(err)?;
    let _ = app.emit("groups-changed", ());
    Ok(())
}

#[tauri::command]
pub fn delete_group(app: AppHandle, state: State<AppState>, id: String) -> CmdResult<()> {
    state.snippets.soft_delete_group(&id).map_err(err)?;
    let _ = app.emit("groups-changed", ());
    Ok(())
}

// ---- portability -------------------------------------------------------------

/// Export snippets (all, or one group) to a Glyphio JSON file at a user-chosen path.
///
/// Org export policy (server-attested via `/v1/me`, see `docs/ARCHITECTURE.md`) gates
/// **team-shared** content: `open` (anyone), `managers` (manager+ of that team), `disabled`.
/// Personal snippets always export. A full export silently excludes unpermitted team groups;
/// exporting a specific unpermitted group errors so the user learns why.
#[tauri::command]
pub fn export_snippets(
    state: State<AppState>,
    path: String,
    group_id: Option<String>,
) -> CmdResult<()> {
    use sync_proto::Role;
    let status = state.sync.status();
    let (roles, policy) = match &status.identity {
        Some(me) => (
            me.roles.clone(),
            me.policy
                .as_ref()
                .map(|p| p.export_team_groups.clone())
                .unwrap_or_default(),
        ),
        None => (Default::default(), String::new()),
    };
    let allow_team = move |team: &str| match policy.as_str() {
        "" | "open" => true,
        "disabled" => false,
        _ /* "managers" */ => roles.get(team).is_some_and(|r| *r >= Role::Manager),
    };

    if let Some(gid) = &group_id {
        if let Some(team) = state
            .snippets
            .get_group(gid)
            .map_err(err)?
            .and_then(|g| g.team)
        {
            if !allow_team(&team) {
                return Err(format!(
                    "Export of team-shared groups is restricted by your organization \
                     (team “{team}”). Ask a team manager or your org owner."
                ));
            }
        }
    }
    let json = state
        .snippets
        .export_json(group_id.as_deref(), &allow_team)
        .map_err(err)?;
    std::fs::write(&path, json).map_err(err)
}

/// Read a Glyphio JSON export or a `matches:`-style YAML file (chosen by extension, with a
/// content-sniff fallback).
fn read_import(path: &str) -> CmdResult<snippet_store::ParsedImport> {
    let text = std::fs::read_to_string(path).map_err(err)?;
    let looks_json = path.ends_with(".json") || text.trim_start().starts_with('{');
    if looks_json {
        snippet_store::parse_json(&text).map_err(err)
    } else {
        snippet_store::parse_matches_yaml(&text).map_err(err)
    }
}

/// What importing this file would do, without writing anything. The import dialog needs the
/// answer up front: which snippets are new, which are already here byte-for-byte, and which
/// triggers collide with different content and so need the user's decision.
#[tauri::command]
pub fn preview_import(
    state: State<AppState>,
    path: String,
) -> CmdResult<snippet_store::ImportPlan> {
    state
        .snippets
        .plan_import(&read_import(&path)?)
        .map_err(err)
}

/// Import snippets. `options` carries the destination group (all snippets land there,
/// inheriting its team) and the triggers the user chose to overwrite; anything else that
/// collides is left exactly as it is.
#[tauri::command]
pub fn import_snippets(
    state: State<AppState>,
    path: String,
    options: Option<snippet_store::ImportOptions>,
) -> CmdResult<snippet_store::ImportReport> {
    let parsed = read_import(&path)?;
    let report = state
        .snippets
        .apply_import(&parsed, &options.unwrap_or_default())
        .map_err(err)?;
    regen_yaml(&state)?;
    Ok(report)
}

// ---- settings --------------------------------------------------------------

#[tauri::command]
pub fn get_settings(state: State<AppState>) -> Settings {
    state.settings.lock().unwrap().clone()
}

/// Why a portable copy has no login item, for Settings and setup.
pub const PORTABLE_LOGIN_NOTE: &str =
    "This is a portable copy of Glyphio, so it doesn't open at login. Install it to use Launch at Login.";

pub(crate) fn set_login_item(_app: &AppHandle, state: &AppState, want: bool) -> CmdResult<()> {
    if crate::paths::location().portable {
        // Turning it off is always true already; turning it on would point login at a folder
        // that may be on a stick in someone's pocket.
        return if want { Err(PORTABLE_LOGIN_NOTE.into()) } else { Ok(()) };
    }
    let outcome = crate::platform::current().autostart.set_enabled(want);
    let failure = match &outcome {
        crate::autostart::Outcome::Failed(e) => Some(e.clone()),
        _ => None,
    };
    *state.login_item_outcome.lock().unwrap() = match outcome {
        crate::autostart::Outcome::NeedsApproval | crate::autostart::Outcome::Failed(_) => Some(outcome),
        _ => None,
    };
    // A refusal means the setting did not take: say so rather than save a lie.
    if let Some(e) = failure {
        return Err(format!("Could not change Launch at Login: {e}"));
    }
    Ok(())
}

/// What Settings should say under "Launch Glyphio at login": a pending approval, a refusal, or the
/// note about an old item that has to be removed by hand. `None` when there is nothing to say.
#[tauri::command]
pub fn login_item_notice(state: State<AppState>) -> Option<String> {
    use crate::autostart::Outcome;
    if crate::paths::location().portable {
        return Some(PORTABLE_LOGIN_NOTE.into());
    }
    let outcome = state.login_item_outcome.lock().unwrap().clone();
    let note = state.login_item_note.lock().unwrap().clone();
    let first = match outcome {
        Some(Outcome::NeedsApproval) => Some(
            "Approve Glyphio in System Settings → General → Login Items to start it at login."
                .to_string(),
        ),
        Some(Outcome::Failed(e)) => Some(format!("Launch at Login is not working: {e}")),
        _ => None,
    };
    match (first, note) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    }
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    state: State<AppState>,
    settings: Settings,
) -> CmdResult<Vec<crate::shortcuts::registry::ShortcutStatus>> {
    crate::shortcuts::validate_settings(&settings).map_err(err)?;
    // The login item changes only when the user changes the setting, not on every save.
    let toggled = state.settings.lock().unwrap().launch_at_login != settings.launch_at_login;
    if toggled {
        set_login_item(&app, &state, settings.launch_at_login)?;
    }
    settings.save(&state.paths.settings_json).map_err(err)?;
    let wants_worker = settings.wants_silent_worker();
    *state.settings.lock().unwrap() = settings;
    // Delivery preferences are engine configuration, not only UI state. Regenerate immediately;
    // the managed engine's watcher hot-reloads the changed default/app-specific files.
    regen_yaml(&state)?;
    // Apply shortcut edits immediately. Only chords that changed are touched.
    let shortcuts = crate::shortcuts::register(&app);
    // Park (or dismiss) the silent-capture worker now, while the user is looking at this
    // window — creating it during a capture would pull Glyphio in front of what they're
    // capturing. See `windows::ensure_silent_editor`.
    if wants_worker {
        if let Err(e) = crate::windows::ensure_silent_editor(&app) {
            log::warn!("could not park the silent capture worker: {e}");
        }
    } else {
        crate::windows::close_silent_editor(&app);
    }
    Ok(shortcuts)
}

/// How each configured shortcut fared with the system, for Settings.
/// What each character key types on the active keyboard layout, as `{ code: text }`, so
/// Settings can label a shortcut with the key the user actually presses. Empty when the
/// platform cannot tell. Synchronous on purpose: macOS only answers on the main thread.
#[tauri::command]
pub fn keyboard_layout() -> std::collections::BTreeMap<String, String> {
    crate::platform::current()
        .keyboard
        .key_labels()
        .unwrap_or_default()
        .into_iter()
        .collect()
}

#[tauri::command]
pub fn shortcut_status(app: AppHandle) -> Vec<crate::shortcuts::registry::ShortcutStatus> {
    crate::shortcuts::status(&app)
}

// ---- history ---------------------------------------------------------------

/// Run blocking image or file work off the async runtime's worker threads, so a large PNG
/// never stalls other commands, and flatten the join error into the command's error.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(err)?
        .map_err(|e| format!("{e:#}"))
}

#[derive(serde::Deserialize)]
struct SaveCaptureArgs {
    meta: NewCapture,
}

/// Save a capture the editor rendered (the legacy delivery path). Body: the content PNG.
/// Header: `{ meta }`. The thumbnail is made here, not in the page.
#[tauri::command]
pub async fn save_capture(app: AppHandle, request: tauri::ipc::Request<'_>) -> CmdResult<CaptureMeta> {
    let (full, args): (Vec<u8>, SaveCaptureArgs) = crate::ipc_bytes::read(&request)?;
    blocking(move || {
        let state = app.state::<AppState>();
        let thumb = crate::capture::thumbnail_from_png(&full, crate::capture::THUMB_WIDTH)?;
        let (max_count, max_bytes) = {
            let s = state.settings.lock().unwrap();
            (s.history_max_count, s.history_max_bytes)
        };
        state.history.save(args.meta, &full, &thumb, max_count, max_bytes)
    })
    .await
}

#[derive(serde::Deserialize)]
struct UpdateCaptureArgs {
    id: String,
    patch: crate::history::CaptureUpdate,
}

/// Edit a stored capture after the fact: note, banner on/off, and optionally a replacement
/// content PNG (re-crop / redact) as the body, empty for none. Header: `{ id, patch }`. The
/// original `captured_at` timestamp is never touched; a new thumbnail is made here.
#[tauri::command]
pub async fn update_capture(app: AppHandle, request: tauri::ipc::Request<'_>) -> CmdResult<CaptureMeta> {
    let (full, args): (Vec<u8>, UpdateCaptureArgs) = crate::ipc_bytes::read(&request)?;
    blocking(move || {
        let state = app.state::<AppState>();
        let full = (!full.is_empty()).then_some(full);
        let thumb = full
            .as_deref()
            .map(|png| crate::capture::thumbnail_from_png(png, crate::capture::THUMB_WIDTH))
            .transpose()?;
        state
            .history
            .update(&args.id, args.patch, full.as_deref(), thumb.as_deref())
    })
    .await
}

#[tauri::command]
pub fn list_captures(state: State<AppState>) -> CmdResult<Vec<CaptureMeta>> {
    state.history.list().map_err(err)
}

/// What the editor knows about the capture it is showing, for [`render_banner_strip`].
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BannerRequest {
    pub captured_at: String,
    #[serde(default)]
    pub window_title: String,
    #[serde(default)]
    pub page_title: String,
    #[serde(default)]
    pub page_url: String,
    #[serde(default)]
    pub profile: String,
    pub dpr: f64,
    #[serde(default)]
    pub note: String,
    pub width: u32,
}

/// The banner strip for a capture `width` pixels wide, as PNG bytes, drawn natively with the
/// current settings. Empty when there is nothing to show; the editor then shows the capture alone.
#[tauri::command]
pub async fn render_banner_strip(state: State<'_, AppState>, request: BannerRequest) -> CmdResult<tauri::ipc::Response> {
    let style = crate::capture::banner::Style::from(&*state.settings.lock().unwrap());
    let png = tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let meta = crate::capture::banner::Meta {
            captured_at: request.captured_at,
            window_title: request.window_title,
            page_title: request.page_title,
            page_url: request.page_url,
            profile: request.profile,
            dpr: request.dpr,
        };
        let dates = &*crate::platform::current().dates;
        let Some(strip) = crate::capture::banner::render_strip(&style, &meta, &request.note, request.width, dates) else {
            return Ok(Vec::new());
        };
        let mut out = std::io::Cursor::new(Vec::new());
        strip.write_to(&mut out, image::ImageFormat::Png)?;
        Ok(out.into_inner())
    })
    .await
    .map_err(err)?
    .map_err(err)?;
    Ok(tauri::ipc::Response::new(png))
}

/// One stored capture (history or scratch), for the editor opening it. `None` once it has been
/// deleted or evicted.
#[tauri::command]
pub fn get_capture(state: State<AppState>, id: String) -> CmdResult<Option<CaptureMeta>> {
    state.history.get(&id).map_err(err)
}

/// The full stored PNG of one capture, as raw bytes (history Open/Copy/Download, and the
/// editor when the file URL cannot be fetched).
#[tauri::command]
pub async fn read_capture_png(app: AppHandle, id: String) -> CmdResult<tauri::ipc::Response> {
    let bytes = blocking(move || {
        let meta = app
            .state::<AppState>()
            .history
            .get(&id)?
            .ok_or_else(|| anyhow::anyhow!("capture not found"))?;
        Ok(std::fs::read(&meta.full_path)?)
    })
    .await?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Copy a stored capture as History shows it (banner included when on), natively.
#[tauri::command]
pub async fn copy_stored_capture(app: AppHandle, id: String) -> CmdResult<()> {
    blocking(move || {
        let png = crate::capture::export_stored(&app, &id)?;
        put_png_on_clipboard(&app, &png)
    })
    .await
}

/// Save a stored capture as History shows it (banner included when on) to `path`.
#[tauri::command]
pub async fn export_stored_capture(app: AppHandle, id: String, path: String) -> CmdResult<()> {
    blocking(move || {
        let png = crate::capture::export_stored(&app, &id)?;
        Ok(std::fs::write(&path, png)?)
    })
    .await
}

/// Put a PNG (the raw body) on the system clipboard.
///
/// Copying goes through the OS rather than `navigator.clipboard`, whose write is gated on a
/// *transient user activation* — a real click in the page. Copy-on-open has no click behind
/// it, so the web API refused it ("not allowed by the user agent") and every capture opened
/// with an apologetic error instead of the image on the clipboard.
///
/// The PNG goes on the pasteboard as it is (with a TIFF beside it) when the platform can do
/// that, so nothing is decoded; otherwise it is decoded to RGBA for the clipboard plugin.
#[tauri::command]
pub async fn copy_image_to_clipboard(app: AppHandle, request: tauri::ipc::Request<'_>) -> CmdResult<()> {
    let (bytes, _): (Vec<u8>, serde_json::Value) = crate::ipc_bytes::read(&request)?;
    blocking(move || put_png_on_clipboard(&app, &bytes)).await
    // Deliberately NOT suppressed from clipboard history. It was, to keep a screenshot from
    // appearing twice in the merged History — and that traded a small redundancy for the
    // clipboard list misreporting what is on the clipboard. Captures auto-copy when the editor
    // opens, so the effect was that you took a screenshot, it went to the clipboard, and the
    // one place you'd look to confirm that showed nothing. A duplicate row is a much smaller
    // problem than a list that lies.
}

/// The PNG as it is, with a TIFF beside it, when the platform can do that (nothing decoded);
/// otherwise decoded to RGBA for the clipboard plugin.
fn put_png_on_clipboard(app: &AppHandle, png: &[u8]) -> anyhow::Result<()> {
    if crate::platform::current().pasteboard.write_png(png).is_ok() {
        return Ok(());
    }
    use tauri_plugin_clipboard_manager::ClipboardExt;
    let img = image::load_from_memory(png)?.to_rgba8();
    let (w, h) = img.dimensions();
    app.clipboard()
        .write_image(&tauri::image::Image::new(&img.into_raw(), w, h))?;
    Ok(())
}

#[derive(serde::Deserialize)]
struct SaveFileArgs {
    path: String,
}

/// Write PNG bytes (the body) to a user-chosen path (editor and history Download).
/// Header: `{ path }`.
#[tauri::command]
pub async fn save_file(request: tauri::ipc::Request<'_>) -> CmdResult<()> {
    let (bytes, args): (Vec<u8>, SaveFileArgs) = crate::ipc_bytes::read(&request)?;
    blocking(move || Ok(std::fs::write(&args.path, bytes)?)).await
}

/// Recognize text in an image, on this machine (`platform::TextRecognizer`). Nothing leaves it;
/// OCR runs on demand, never automatically. Takes the editor's current content pixels (so it
/// reflects crops/redactions) and returns recognized lines with normalized bounding boxes, for
/// the selectable text overlay.
#[tauri::command]
pub async fn ocr_image(request: tauri::ipc::Request<'_>) -> CmdResult<serde_json::Value> {
    let (bytes, _): (Vec<u8>, serde_json::Value) = crate::ipc_bytes::read(&request)?;
    blocking(move || {
        let tmp = std::env::temp_dir().join(format!("glyphio-ocr-{}.png", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, &bytes)?;
        let lines = crate::platform::current().text.recognize(&tmp);
        let _ = std::fs::remove_file(&tmp);
        Ok(serde_json::json!({ "lines": lines? }))
    })
    .await
}

#[tauri::command]
pub fn delete_capture(state: State<AppState>, id: String) -> CmdResult<()> {
    state.history.delete(&id).map_err(err)
}

/// The preview's Edit: open the capture in the editor, then put the card away. The editor
/// opens first so a scratch capture (history off) is never left without a window showing it.
#[tauri::command]
pub fn preview_edit(app: AppHandle, id: String) -> CmdResult<()> {
    crate::windows::open_capture(&app, &id).map_err(err)?;
    crate::windows::close_preview(&app);
    Ok(())
}

/// The preview's Discard: forget the capture and put the card away. What was copied stays on
/// the clipboard; Discard is about History, not about undoing a paste.
#[tauri::command]
pub fn preview_discard(app: AppHandle, state: State<AppState>, id: String) -> CmdResult<()> {
    crate::windows::close_preview(&app);
    state.history.delete(&id).map_err(err)
}

/// The card timed out or was dismissed.
#[tauri::command]
pub fn preview_close(app: AppHandle) {
    crate::windows::close_preview(&app);
}

/// Close the capture editor after its artifact has been discarded.
#[tauri::command]
pub fn close_editor(app: AppHandle) {
    if let Some(window) = app.get_webview_window("editor") {
        let _ = window.close();
    }
}

#[tauri::command]
pub fn clear_captures(state: State<AppState>) -> CmdResult<()> {
    state.history.clear().map_err(err)
}

// ---- capture ---------------------------------------------------------------

/// Trigger a capture (`visible` | `snip` | `fullWindow` | `scrolling`). Runs the native
/// capture (or opens the scrolling selection overlay), then delivers it.
/// `delivery` (`preview` | `editor` | `silent`) or the older `silent` flag overrides the
/// configured delivery for this one capture.
#[tauri::command]
pub fn trigger_capture(
    app: AppHandle,
    mode: String,
    silent: Option<bool>,
    delivery: Option<String>,
) -> CmdResult<()> {
    let asked = requested_delivery(&app, silent, delivery.as_deref());
    crate::capture::trigger(&app, &mode, asked).map_err(err)
}

/// A frontend's delivery request; `None` means "as configured". A named delivery wins;
/// `silent: false` means "show me this one", which is the editor when the default is silent.
fn requested_delivery(
    app: &AppHandle,
    silent: Option<bool>,
    delivery: Option<&str>,
) -> Option<crate::capture::Delivery> {
    use crate::capture::Delivery;
    if let Some(named) = delivery.and_then(Delivery::parse) {
        return Some(named);
    }
    silent.map(|s| if s { Delivery::Silent } else { Delivery::shown(app) })
}

/// The scrolling-capture overlay reports the selected rect (window-logical px == points,
/// relative to the overlay). We translate to global coords, dismiss the overlay so it's in
/// neither the frames nor the scroll path, then run the capture off the main thread.
#[tauri::command]
pub async fn scroll_capture_run(
    app: AppHandle,
    window: tauri::WebviewWindow,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    delivery: Option<String>,
) -> CmdResult<()> {
    let activity = crate::tray::active_capture(&app)
        .ok_or_else(|| "the scrolling capture is no longer active".to_string())?;
    // The overlay is about to close on purpose; that must not read as an abandoned selection.
    crate::tray::capture_selection_made(&app, activity);
    // Resolving the overlay's origin can fail, and the overlay is the only page that invoked
    // this command: an early `?` return would vanish into it and strand the capture. Every
    // failure from here reports itself.
    let selected = (|| -> Result<crate::platform::Rect, String> {
        // One overlay per display: the one that was dragged on is the one calling.
        let pos = window.inner_position().map_err(err)?;
        let (px, py) = (f64::from(pos.x), f64::from(pos.y));
        let scale = window.scale_factor().map_err(err)?;
        // The page measures in window units; so do global points, unless they are pixels.
        Ok(match crate::platform::current().windows.display_scale(px, py) {
            Some(_) => (px + x * scale, py + y * scale, w * scale, h * scale),
            None => (px / scale + x, py / scale + y, w, h),
        })
    })();
    let rect = match selected {
        Ok(rect) => rect,
        Err(e) => {
            log::error!("capture (scrolling) failed: {e}");
            crate::windows::close_scroll_overlay(&app);
            crate::tray::capture_failed(&app, activity, e.clone());
            return Err(e);
        }
    };
    crate::windows::close_scroll_overlay(&app);
    // Give the compositor a beat to remove the overlay before the first frame.
    tokio::time::sleep(std::time::Duration::from_millis(180)).await;

    // Everything from here on has to report itself. The page that invoked this command is the
    // selection overlay, and it was closed four lines ago — a returned `Err` resolves into a
    // dead webview, so a capture that failed simply looked like a capture that never happened.
    let outcome = match crate::capture::run_scrolling(&app, rect, None, crate::capture::ScrollTarget::Region).await {
        Ok(scrolled) => {
            crate::capture::note_scroll_end(&app, scrolled.reason);
            let shot = scrolled.shot;
            let delivery = crate::capture::Delivery::resolve_for(
                &app,
                requested_delivery(&app, None, delivery.as_deref()),
            );
            crate::capture::finish(
                &app,
                shot,
                crate::capture::lifecycle::CaptureMode::Scrolling,
                delivery,
                activity,
            )
        }
        Err(e) => Err(e),
    };
    if let Err(e) = outcome {
        log::error!("capture (scrolling) failed: {e}");
        if e.downcast_ref::<crate::capture::AlreadyScrolling>().is_none() {
            crate::tray::capture_failed(&app, activity, format!("{e:#}"));
        }
    }
    Ok(())
}

/// An overlay lost focus. Moving to another display's overlay does that too, so the selection is
/// only over when none of them has it.
#[tauri::command]
pub async fn scroll_overlay_blurred(app: AppHandle) {
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    if !crate::windows::scroll_overlay_focused(&app) {
        scroll_capture_cancel(app);
    }
}

#[tauri::command]
pub fn scroll_capture_cancel(app: AppHandle) {
    crate::windows::close_scroll_overlay(&app);
    // Only a capture still waiting on the overlay: the page can report Esc, blur and hide in
    // quick succession, and a later report must not cancel a capture started in between.
    crate::tray::capture_selection_abandoned(&app);
}

/// Whether the APP holds Accessibility. One grant covers both expansion (the engine is a
/// child of the app, so TCC attributes it here) and scrolling capture.
#[tauri::command]
pub fn app_accessibility_status() -> bool {
    crate::platform::current().permissions.accessibility_trusted()
}

/// Show the system Accessibility dialog — macOS adds the "Glyphio" row itself, the user only
/// toggles it. The engine notices within ~2s (its periodic re-check) and expansion turns on.
#[tauri::command]
pub fn request_accessibility() -> bool {
    crate::platform::current().permissions.request_accessibility()
}

// ---- windows ---------------------------------------------------------------

#[tauri::command]
pub fn open_window(app: AppHandle, name: String) -> CmdResult<()> {
    crate::windows::open(&app, &name).map_err(err)
}

/// History now lives inside the main window: open (or focus) it and switch the view.
#[tauri::command]
pub fn open_history_view(app: AppHandle) -> CmdResult<()> {
    crate::windows::open(&app, "settings").map_err(err)?;
    let _ = app.emit("show-history", ());
    Ok(())
}

#[tauri::command]
pub fn open_capture(app: AppHandle, id: String) -> CmdResult<()> {
    crate::windows::open_capture(&app, &id).map_err(err)
}

// ---- snippet palette ---------------------------------------------------------

/// Dismiss the snippet palette (Esc, focus loss, or after an expansion).
///
/// Destroyed rather than hidden: it is rebuilt on the Space the user is on next time it is
/// summoned, which is the only way it can appear over a full-screen app (see
/// `windows::toggle_palette`).
#[tauri::command]
pub fn palette_hide(app: AppHandle) {
    if let Some(win) = app.get_webview_window("palette") {
        let _ = win.destroy();
    }
}

/// Expand a snippet from the palette into the previously focused app. Hides the palette,
/// gives macOS a beat to hand focus back, then asks the engine worker (over its IPC) to run
/// the full match pipeline — exactly as if the trigger had been typed, so variables, forms,
/// popups, and command snippets all behave normally.
#[tauri::command]
pub async fn palette_exec(app: AppHandle, trigger: String) -> CmdResult<()> {
    if let Some(win) = app.get_webview_window("palette") {
        let _ = win.destroy();
    }
    // Deactivate the whole app, not just the palette: if another Glyphio window is open,
    // macOS would hand key focus to it and the expansion would land inside Glyphio instead
    // of the app the user came from.
    crate::platform::current().shell.hide_app(&app);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    let paths = app.state::<AppState>().paths.clone();
    use crate::paths::s;
    use tauri_plugin_shell::ShellExt;
    let output = app
        .shell()
        .sidecar("glyphio-engine")
        .map_err(err)?
        .args(["match", "exec", "--trigger", &trigger])
        .env("ESPANSO_CONFIG_DIR", s(&paths.engine_config))
        .env("ESPANSO_RUNTIME_DIR", s(&paths.engine_runtime()))
        .env("ESPANSO_PACKAGE_DIR", s(&paths.engine_packages()))
        .output()
        .await
        .map_err(err)?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(())
}

/// Run a capture mode from the palette. Hides the palette and deactivates the app first so
/// focus (and the "frontmost window") returns to where the user was, then triggers the same
/// capture pipeline the tray and hotkeys use. `silent` is the palette's ⌘↩.
#[tauri::command]
pub async fn palette_capture(app: AppHandle, mode: String, silent: Option<bool>) -> CmdResult<()> {
    if let Some(win) = app.get_webview_window("palette") {
        let _ = win.destroy();
    }
    crate::platform::current().shell.hide_app(&app);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    // Queues the request for the capture worker; nothing slow runs here.
    if let Err(e) = crate::capture::trigger(&app, &mode, requested_delivery(&app, silent, None)) {
        log::error!("palette capture ({mode}) failed: {e}");
    }
    Ok(())
}

// ---- reload ------------------------------------------------------------------

/// Full reload: re-read settings from disk, regenerate the engine config from the snippet
/// store, re-register hotkeys, restart the engine, and refresh open windows. Wired to the
/// tray's "Reload" item as a one-click recovery/refresh.
pub fn do_reload(app: &AppHandle) -> anyhow::Result<()> {
    let state = app.state::<AppState>();
    *state.settings.lock().unwrap() = Settings::load(&state.paths.settings_json);
    let policy = state.settings.lock().unwrap().expansion_policy();
    state
        .snippets
        .render_yaml_with_policy(&state.paths.engine_config, &policy)?;
    crate::shortcuts::register(app);
    state.supervisor.restart(app, &state.paths)?;
    // Reload is the user's recovery gesture: a capture that never settled must not outlive it.
    crate::tray::capture_reset(app);
    let _ = app.emit("snippets-changed", ());
    let _ = app.emit("groups-changed", ());
    let _ = app.emit("settings-changed", ());
    Ok(())
}

#[tauri::command]
pub fn reload_all(app: AppHandle) -> CmdResult<()> {
    do_reload(&app).map_err(err)
}

// ---- engine / permissions -------------------------------------------------

/// Whether the engine daemon last reported macOS Accessibility as granted.
#[tauri::command]
pub fn accessibility_status(state: State<AppState>) -> bool {
    state.supervisor.accessibility_ok()
}

/// The app currently holding macOS Secure Input (`None` when free). While held, typed
/// triggers cannot expand — the settings banner uses this to explain the pause.
#[tauri::command]
pub fn secure_input_status(state: State<AppState>) -> Option<String> {
    state.supervisor.secure_input_holder()
}

/// Whether the engine crashed too often to be restarted automatically (it stays stopped until
/// the user reloads).
/// Everything the diagnostics view shows and copies: versions, each shortcut and what the
/// system said, the capture state, permissions and engine. No snippet text, capture content,
/// window titles or URLs.
#[tauri::command]
pub fn diagnostics(app: AppHandle) -> serde_json::Value {
    let state = app.state::<AppState>();
    serde_json::json!({
        "version": app.package_info().version.to_string(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "shortcuts": crate::shortcuts::diagnostic_rows(&app),
        "capture": crate::tray::capture_state_text(&app),
        "permissions": crate::permissions::read_status(&app),
        "engine": {
            "stoppedAfterCrashes": state.supervisor.exhausted(),
            "secureInputHeld": state.supervisor.secure_input_holder().is_some(),
        },
    })
}

#[tauri::command]
pub fn engine_exhausted(state: State<AppState>) -> bool {
    state.supervisor.exhausted()
}

/// Why the engine can't run on this system, when the person can fix it.
#[tauri::command]
pub fn engine_blocked() -> Option<crate::platform::EngineBlocked> {
    crate::platform::current().process.engine_blocked()
}

/// Open System Settings at Privacy & Security › Accessibility.
#[tauri::command]
pub fn open_accessibility_settings(app: AppHandle) -> CmdResult<()> {
    open_permission_settings(&app, crate::platform::PermissionKind::Accessibility)
}

/// Restart the expansion-engine daemon (e.g. after granting Accessibility).
#[tauri::command]
pub fn restart_engine(app: AppHandle, state: State<AppState>) -> CmdResult<()> {
    state.supervisor.restart(&app, &state.paths).map_err(err)
}

/// Whether the Screen Recording TCC permission is granted (checked without prompting).
#[tauri::command]
pub fn screen_recording_status() -> bool {
    crate::platform::current().permissions.screen_recording_granted()
}

/// Trigger the OS Screen Recording prompt (also lists Glyphio in System Settings). Returns the
/// possibly-still-false grant state — macOS applies the grant on the app's next launch.
#[tauri::command]
pub fn request_screen_recording() -> bool {
    crate::platform::current().permissions.request_screen_recording()
}

/// Open System Settings at Privacy & Security › Screen Recording.
#[tauri::command]
pub fn open_screen_recording_settings(app: AppHandle) -> CmdResult<()> {
    open_permission_settings(&app, crate::platform::PermissionKind::ScreenRecording)
}

/// Relaunch the app — macOS only applies a fresh Screen Recording grant on the next launch,
/// so the banner offers this instead of asking the user to quit + reopen manually.
#[tauri::command]
pub fn relaunch_app(app: AppHandle) {
    {
        let state = app.state::<AppState>();
        state.supervisor.stop(&state.paths);
    } // don't orphan the engine daemon/worker
    crate::app_restart(&app);
}

/// The editor requests its pending capture payload (set by the capture flow).
// ---- clipboard history ------------------------------------------------------

#[tauri::command]
pub fn list_clips(state: State<AppState>) -> CmdResult<Vec<crate::clipboard::ClipEntry>> {
    state.clips.list().map_err(err)
}

/// Which list the palette should open on, asked for once by the page on load.
#[tauri::command]
pub fn palette_view(state: State<AppState>) -> String {
    state.palette_view.lock().unwrap().clone()
}

/// Remember the list the user just switched to, so the next ⌥Space opens on it.
///
/// The palette window is destroyed when it is dismissed (see `windows::toggle_palette`), so
/// this can't be state in the page — the page is gone.
#[tauri::command]
pub fn palette_view_set(state: State<AppState>, view: String) {
    *state.palette_view.lock().unwrap() = view;
}

/// Put an entry back on the clipboard and paste it where the user was.
///
/// The picker had focus a moment ago, so the same rule as `form_submit` applies: close and
/// step aside *first*, then paste — otherwise ⌘V arrives while Glyphio is still frontmost and
/// nothing appears to happen. `paste: false` just loads the clipboard and leaves it there.
#[tauri::command]
pub async fn clipboard_use(app: AppHandle, id: String, paste: bool) -> CmdResult<()> {
    let entry = app
        .state::<AppState>()
        .clips
        .get(&id)
        .map_err(err)?
        .ok_or_else(|| "that clipboard entry is gone".to_string())?;
    // An image entry is decoded from disk: blocking work, kept off the async workers.
    let handle = app.clone();
    blocking(move || crate::clipboard::put_back(&handle, &entry)).await?;

    if let Some(win) = app.get_webview_window("palette") {
        let _ = win.destroy();
    }
    // Picking an entry always succeeds at the part that matters — it is on the clipboard, ready
    // for ⌘V. Pasting for the user is the bonus, and it needs the Accessibility grant to
    // synthesise the keystroke. Reporting the missing grant as an *error* made a working copy
    // look like a failed one, so acknowledge it the way a silent capture does and stop there.
    if !paste || !crate::clipboard::can_send_paste() {
        crate::tray::flash_ack(&app);
        return Ok(());
    }
    crate::platform::current().shell.hide_app(&app);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    if let Err(e) = crate::clipboard::send_paste() {
        log::warn!("paste keystroke failed: {e}"); // still on the clipboard
        crate::tray::flash_ack(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn clip_set_pinned(state: State<AppState>, id: String, pinned: bool) -> CmdResult<()> {
    state.clips.set_pinned(&id, pinned).map_err(err)
}

#[tauri::command]
pub fn delete_clip(state: State<AppState>, id: String) -> CmdResult<()> {
    state.clips.delete(&id).map_err(err)
}

/// Clear clipboard history, returning how many entries went. `include_pinned` defaults to true
/// so Settings' existing calls keep their meaning; the palette asks for `false` by default.
/// `empty_pasteboard` also empties the system clipboard, and is remembered for next time.
#[tauri::command]
pub fn clear_clips(
    app: AppHandle,
    state: State<AppState>,
    include_pinned: Option<bool>,
    empty_pasteboard: Option<bool>,
) -> CmdResult<u32> {
    let removed = if include_pinned.unwrap_or(true) {
        let count = state.clips.list().map_err(err)?.len() as u32;
        state.clips.clear().map_err(err)?;
        count
    } else {
        state.clips.clear_unpinned().map_err(err)?
    };
    if let Some(empty) = empty_pasteboard {
        let changed = {
            let mut s = state.settings.lock().unwrap();
            let changed = s.clipboard_clear_also_empties_pasteboard != empty;
            s.clipboard_clear_also_empties_pasteboard = empty;
            changed.then(|| s.clone())
        };
        if let Some(s) = changed {
            if let Err(e) = s.save(&state.paths.settings_json) {
                log::warn!("could not remember the clear option: {e}");
            }
        }
        if empty {
            crate::clipboard::empty(&app).map_err(err)?;
        }
    }
    let _ = app.emit("clipboard-changed", String::new());
    if include_pinned.is_some() {
        crate::tray::flash_ack(&app); // the palette's clear; Settings shows its own status
    }
    Ok(removed)
}

/// One-shot payload pull for bridge-driven windows (`popup` / `form`) — same pattern as
/// `take_pending_capture`, keyed by window label.
#[tauri::command]
pub fn take_pending_payload(state: State<AppState>, label: String) -> Option<serde_json::Value> {
    state.pending_payloads.lock().unwrap().remove(&label)
}

/// The form window submits its filled body — completes the engine's blocked expansion.
///
/// Order matters, and it is the opposite of the obvious one. Resolving unblocks the engine,
/// which injects into whatever is frontmost within milliseconds — so the form window has to
/// be gone, and Glyphio deactivated, *before* the answer goes back. Answer first and the
/// expansion lands in the form that asked for it, which looks exactly like nothing happening.
/// Same reasoning and the same beat as [`palette_exec`].
#[tauri::command]
pub async fn form_submit(app: AppHandle, request_id: String, text: String) {
    if let Some(win) = app.get_webview_window("form") {
        let _ = win.close();
    }
    // Not just the window: another open Glyphio window would take key focus instead.
    crate::platform::current().shell.hide_app(&app);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    app.state::<AppState>()
        .bridge
        .resolve(&request_id, crate::bridge::FormReply::Submitted(text));
}

/// The form window was cancelled (Esc / closed) — the expansion aborts cleanly.
#[tauri::command]
pub fn form_cancel(app: AppHandle, state: State<AppState>, request_id: String) {
    state
        .bridge
        .resolve(&request_id, crate::bridge::FormReply::Cancelled);
    if let Some(win) = app.get_webview_window("form") {
        let _ = win.close();
    }
}

#[tauri::command]
pub fn take_pending_capture(
    app: AppHandle,
    session_id: String,
    silent: bool,
) -> Option<crate::capture::PendingCapture> {
    let session_id = crate::capture::delivery::DeliverySessionId::parse(session_id)?;
    crate::tray::take_pending_capture(
        &app,
        &session_id,
        crate::capture::delivery::DeliveryRoute::from_silent(silent),
    )
}

/// The visible editor and invisible worker acknowledge the exact delivery session they loaded.
/// This is the terminal edge of the menu-bar capture lifecycle.
#[tauri::command]
pub fn capture_delivery_finished(
    app: AppHandle,
    session_id: String,
    silent: bool,
    error: Option<String>,
    history_id: Option<String>,
) {
    crate::tray::capture_delivery_finished(&app, &session_id, silent, history_id, error);
}

/// Ask GitHub whether a newer Glyphio exists. Read-only — nothing is downloaded.
#[tauri::command]
pub async fn check_for_update(app: AppHandle) -> crate::updates::Status {
    crate::updates::check(&app).await
}

/// Install the update the user just agreed to, then relaunch into it.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> CmdResult<()> {
    crate::updates::install(&app)
        .await
        .map_err(|e| format!("{e:#}"))
}

pub(crate) fn open_permission_settings(app: &AppHandle, kind: crate::platform::PermissionKind) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let url = crate::platform::current()
        .permissions
        .settings_url(kind)
        .ok_or_else(|| "this platform has no settings page for that permission".to_string())?;
    app.opener().open_url(url, None::<&str>).map_err(err)
}
