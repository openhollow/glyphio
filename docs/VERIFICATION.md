# macOS release verification

This is the release gate for Glyphio behavior that depends on macOS permissions, focus, the
menu bar, the pasteboard, and real target applications. Automated tests cover the portable
contracts; a release candidate is not verified until this matrix passes against the exact signed
app that will be shipped.

## Record the candidate

Run from a clean checkout at the release commit and record the following in the release issue or
pull request. Keep failed rows: a rerun should add evidence rather than erase it.

| Field | Value |
| --- | --- |
| Commit | `<full git SHA>` |
| Glyphio version | `<version>` |
| Artifact SHA-256 | `<sha256>` |
| macOS version and build | `<sw_vers output>` |
| Hardware | `<Apple silicon model or Intel model>` |
| Tester and date | `<name, YYYY-MM-DD>` |
| App signature | `<codesign authority/designated requirement>` |
| Engine signature | `<codesign authority/designated requirement>` |

Use a dedicated macOS test account or test Mac so permission resets do not disrupt a working
installation. Build with `npm run release` for a release candidate, or build the app bundle and
run `scripts/sign-bundle.sh` with the stable Glyphio development identity for a development
candidate. Verify the exact artifact before opening it:

```bash
codesign --verify --deep --strict --verbose=2 /path/to/Glyphio.app
codesign -d -r- /path/to/Glyphio.app
codesign -d -r- /path/to/Glyphio.app/Contents/MacOS/glyphio-engine
```

Record each row as `PASS`, `FAIL`, or `BLOCKED`, with a short observation and a screenshot or log
link for any failure. `BLOCKED` does not satisfy the release gate.

## Instance matrix

| State and action | Expected observation | Result / evidence |
| --- | --- | --- |
| Glyphio running; execute `Glyphio.app/Contents/MacOS/glyphio` directly, twice | `pgrep -x glyphio` lists one pid; one menu-bar icon; Settings comes to the front; the log shows one startup line | |
| Glyphio running; open a `glyphio://join?...` link | The existing copy shows the invite confirmation; no second process | |
| Glyphio running; run the binary with `--hidden` | Nothing visible happens and no second process remains | |
| **Relaunch Glyphio** (Screen Recording banner) | Exactly one `glyphio` process afterwards, with a menu-bar icon | |
| Install an update, let it restart | Exactly one `glyphio` process afterwards, with a menu-bar icon | |

## Performance sampling

Quote release builds only (`--release`). The unit under test is the log line, not a stopwatch.

```bash
cargo run --release --manifest-path src-tauri/Cargo.toml --example bench_encode 10
cargo run --release --manifest-path src-tauri/Cargo.toml --example bench_capture 10   # needs Screen Recording for the terminal
grep -E 'capture-trace|launch-timing' ~/Library/Logs/Glyphio/glyphio.log | tail
xctrace record --template 'Time Profiler' --attach <pid> --time-limit 30s
footprint <pid>
```

Idle CPU and energy: Activity Monitor → Energy column with no windows open, after five minutes.

| Metric (budget) | Baseline | Source |
| --- | --- | --- |
| PNG encode, synthetic 5120×2880 (part of 400 ms) | p50 91 ms, p90 91 ms, 19.3 MB (Apple M4, macOS 27.2.1, n=10) | `bench_encode` |
| Pixels acquired, `visible` 3440×1440 (150 ms budget is shortcut to pixels) | acquire p50 83 ms, p90 97 ms; encode p50 11 ms, p90 12 ms (Apple M4, n=10, backend only, not 5K) | `bench_capture` |
| Pixels acquired, `frontWindow` 1714×1440 | acquire p50 73 ms, p90 75 ms; encode p50 5 ms, p90 6 ms | `bench_capture` |
| Shortcut to pixels end to end | not measured (needs `capture-trace` from a real shortcut press) | `capture-trace` |
| Pixels to clipboard and history, 5K (400 ms) | not measured | |
| Cold launch to tray ready (600 ms) | not measured | `launch-timing tray-ready` |
| Idle CPU / idle memory / scrolling peak memory | not measured | Activity Monitor, `footprint` |

## Engine supervision matrix

| State and action | Expected observation | Result / evidence |
| --- | --- | --- |
| Development build and release build both running; restart the engine in one (tray **Reload**) | The other build's `glyphio-engine` keeps its pid. | |
| Force-quit Glyphio (`kill -9`), relaunch | The orphaned engine is terminated, the new daemon starts and reports Accessibility; the log shows `terminated stale daemon`. | |
| `sudo fs_usage -w -f exec` during a cold launch with no stale engine | No `pkill`; no fixed sleep before the engine starts. | |
| `kill -9` the engine daemon six times in quick succession | After the fifth respawn the tray tooltip says the engine stopped and Settings shows the banner; **Restart engine** or **Reload** recovers. | |
| Kill the engine once, wait over 10 minutes, repeat five more times with gaps | It keeps respawning (the budget refilled). | |

## Login item matrix

| State and action | Expected observation | Result / evidence |
| --- | --- | --- |
| Turn **Launch Glyphio at login** on | A "Glyphio" entry appears in System Settings → General → Login Items; no Automation prompt; no file in `~/Library/LaunchAgents`. | |
| Turn it on, but the entry is switched off in Login Items | Settings says to approve Glyphio in Login Items; relaunching does not prompt or retry. | |
| Log out and in with it on | One `glyphio` process, a menu-bar icon, no Settings window, no Automation prompt. | |
| Save an unrelated setting | The Login Items entry is untouched (no flicker, no new prompt). | |
| Upgrade from a build that used the scripted item | The old "Glyphio" item is gone after first launch, or Settings shows the note to remove it by hand if Automation is denied; later launches run no `osascript`. | |
| Cold launch with the item already registered | `sudo fs_usage -w -f exec` shows no `osascript` or `pkill`. | |
| Upgrade with an old `~/Library/LaunchAgents/*.plist` for Glyphio (any install path) | The plist is removed; a plist for another app with a similar name is left. | |

## Setup window matrix

| State and action | Expected observation | Result / evidence |
| --- | --- | --- |
| Fresh install, first launch | The setup window opens on Accessibility; the Settings window does not. | |
| Upgrade from an existing install | No setup window; Settings opens as before. | |
| Press the Accessibility button, then switch it on in System Settings | The row turns to Granted within 2 s, the setup window comes forward, and a typed snippet expands within 3 s, with no manual restart. | |
| Screen Recording: grant, then return | Granted at once, or one **Relaunch to finish** button; after relaunch the window is on Screen Recording and moves on by itself. | |
| Re-sign the app with another certificate | The affected row says macOS is blocking it and offers **Fix it**; one click and one prompt later it works. | |
| Clear the web view's storage, reopen setup | The same button is offered as before. | |
| Tab through the window with the keyboard; use VoiceOver | Every control is reachable; grant changes are announced. | |
| Skip both permission steps, finish | Setup does not reappear on the next launch; no Automation prompt appeared. | |
| Shortcuts step, fresh install | Capture, palette and clipboard rows each show Ready, or the system's reason when refused. The login item is not in System Settings → General → Login Items yet. | |
| Press the capture shortcut and cancel with Esc | The try-it line does not complete. | |
| Press the capture shortcut and complete a capture | The try-it line completes when the editor opens; the live region announces it. | |
| Leave Launch at login on and press Continue | Glyphio appears in Login Items (or the approval note is read out); turning it off first leaves nothing registered. | |
| Quit during setup and relaunch | Setup reopens; Glyphio is still not in Login Items. | |
| Finish: just me / invite / team sync | Just me closes setup; invite and team sync open Settings (Sync page, or the invite confirmation with nothing applied until Join); Settings shows no second welcome. | |
| Windows: first launch | Setup starts at Shortcuts (1 of 2); no permission rows. | |

## Permission model matrix

Run on macOS 14, 15 and 26.

| State and action | Expected observation | Result / evidence |
| --- | --- | --- |
| Fresh account: read `permission_status` | Accessibility and Screen Recording are `notDetermined`; no system prompt appears. | |
| Request each permission | One system prompt each; afterwards `denied` until granted. | |
| Grant Screen Recording while running | `granted` without a relaunch if the content query succeeds, otherwise `needsRelaunch` after returning from Settings. | |
| Grant Accessibility while the watcher is on | Within about a second the status becomes `granted` and expansion starts without relaunching. | |
| Re-sign the app with another certificate, relaunch | The previously granted permission shows `stale`. | |
| Repair a stale permission | One fresh prompt; one clean Glyphio entry in System Settings; capability works after granting. | |
| Watcher off (no setup or General settings visible) | No polling activity (check with `sample` or Activity Monitor wake-ups). | |

## Permission matrix

Exercise both the first-prompt path and the settings-only path. Reset permissions only in the
dedicated test account, quit Glyphio before a reset, and relaunch the same signed artifact after it.

| State and action | Expected observation | Result / evidence |
| --- | --- | --- |
| Accessibility absent on first launch | One Accessibility row explains text expansion and scrolling capture and offers the legitimate first prompt; no duplicate grant control is present. | |
| Accessibility prompt declined | The row offers only **Open Accessibility settings**. | |
| Accessibility granted in System Settings, then return to Glyphio | The existing view refreshes to **Granted** without navigating away or restarting. | |
| Accessibility revoked after being granted | The row refreshes to not granted and offers settings only; it does not resurrect the spent prompt. | |
| Screen Recording absent on first capture | One Screen Recording row explains that every capture mode needs it and offers the legitimate first prompt. | |
| Screen Recording prompt declined | The row offers only **Open Screen Recording settings**. | |
| Screen Recording accepted | The row offers only **Relaunch Glyphio** until the app has relaunched. | |
| Relaunch after Screen Recording grant | The row reports **Granted** and capture succeeds. | |
| Screen Recording revoked after being granted | The row refreshes to not granted and offers settings only. | |

## Personal sync matrix

Two computers and a sync server.

| State and action | Expected observation | Result / evidence |
| --- | --- | --- |
| Upgrade an install that already uses team sync | *Sync my own snippets* is Off. Nothing of the user's own reaches the server. | |
| Turn it on, then **Add a device…** and follow the steps on the second computer | The link connects it, the key turns sync on, and the same snippets and groups appear and expand there. | |
| Copy the key or the link | It is not in Glyphio's clipboard history. | |
| Edit and delete a snippet on one computer | The other follows within the sync interval, or at once with **Sync now**. | |
| Quit and reopen the app | It is still On, with no keychain prompt beyond the one for the sign-in. | |
| **Stop everywhere** | Both keep their snippets; the second says Paused. | |

## Capture and delivery matrix

For every row, start with another application frontmost. Trigger once from the capture palette and
once from its configured global shortcut. During capture, note the frontmost application before and
after the menu-bar indicator changes.

| Scenario | Expected observation | Result / evidence |
| --- | --- | --- |
| Visible Area, editor delivery | The Glyphio menu-bar icon becomes active immediately; the target app remains frontmost; the editor opens only after pixels are captured; history and clipboard both contain the image; success is shown briefly. | |
| Region (snip), editor delivery | Selection works without an early editor/settings window surfacing; the menu-bar lifecycle and final delivery match Visible Area. | |
| Full Window picker, editor delivery | The picker remains usable, Glyphio does not cover the target, and the selected window is delivered to history and clipboard. | |
| Frontmost Window, editor delivery | The originally frontmost non-Glyphio window is captured without Glyphio stealing focus. | |
| Browser Page, editor delivery | Only browser content is captured and the active/success states remain visible in the menu bar. | |
| Browser Page after scrolling down, bookmarks bar shown (Safari, Chrome, Firefox; windowed and full screen) | No row of tabs, address bar or bookmarks at the top, and no page row missing. | |
| Frontmost Window and Full Window on a browser, "just the page" on, then off | On: the page alone. Off: the whole window. An app that is not a browser is always whole. | |
| Extension: snip, visible area, full page, full window (Chrome, Firefox) | Each reaches History, clipboard and the configured surface; the page returns to where it was. | |
| Scrolling Page with the extension connected and allowed on all sites | The log shows no pixel fallback; Escape keeps the rows so far; a private window falls back to Glyphio's own capture. | |
| Scrolling Area, editor delivery | The indicator stays active through selection and scrolling; progress is not silent; stitched output reaches history and clipboard. | |
| Scrolling Page, editor delivery | The indicator stays active for the whole page capture and the target browser remains frontmost. | |
| Escape during Scrolling Area and Scrolling Page | Escape finishes early, retains frames already captured, produces a usable history item, and returns Escape to the target app afterwards. | |
| Duplicate scrolling request | The running capture continues undamaged and the second request reports non-disruptively. | |
| Capture error (for example missing permission) | The menu-bar icon shows failure, the status row exposes details, and Glyphio does not activate itself merely to report the error. | |
| Every mode, silent delivery | No editor appears; active feedback remains visible; the image reaches history and clipboard before success is shown. | |
| Clipboard write failure after history save | Failure replaces success, the exact capture remains in history, and the menu-bar recovery action opens that saved capture so **Copy** can retry. | |
| Recovery copy after the pasteboard is available | **Copy** places the saved image on the clipboard and confirms success. | |
| Delayed/stale editor or silent worker | It cannot consume or acknowledge a newer capture; each capture settles at most once. | |
| Editor web process killed during delivery (Activity Monitor → Glyphio Web Content, Force Quit) | Within 20 s the menu-bar icon shows failure and the log has a `timed out while delivering` error; the next shortcut press starts a capture. | |
| Region picker left open for over 150 s | The capture fails with a timeout, the icon returns to ready, and the next capture starts. | |
| Stuck capture, then tray **Reload** | The icon returns to ready immediately and the next capture starts. | |
| Tray menu and Settings while the Full Window or Region picker is open | The Glyphio tray menu opens and Settings repaints and can be clicked while the picker waits; picking or Esc then completes or cancels normally. | |
| Captures taken off the main thread (ScreenCaptureKit) | Visible Area, Frontmost Window and Browser Page captures taken from the worker contain the same pixels as before and no main-thread assertion appears in the log. | |
| Scrolling Area: close the selection overlay without dragging (Esc, click another app, Mission Control, switch Space) | The menu-bar icon returns to ready within a moment and the next capture starts; no failure indicator. | |
| Scrolling Area: drag a selection | The capture runs; closing the overlay to start it does not cancel it. | |
| Area or Window picker: press Esc | The menu-bar icon returns to ready with no `!` and no failure details. | |
| Progress oracle per browser: `cargo run --example page_probe -- --capture` over a long page in Safari, Chrome, Edge, Arc and Firefox | Each frame line prints `progress offset=… extent=… viewport=…` with the offset rising between frames; record the result per browser in the pull request. A browser that prints `NONE` falls back to pixels. | |
| Scrolling Page / Area on a long page in each browser where the oracle printed `NONE` or an extent equal to the viewport | The whole page is captured, not just the visible screen; the log shows the pixel fallback, not `reached the end of the page` after one frame. | |
| Progress oracle over a nested scroller (a code block under the pointer) | The offset does not move while the nested block scrolls and the page does not. | |
| Progress oracle in a native scroll view (Notes, Mail) | The offset rises as the list scrolls; `NONE` is acceptable and means pixels only. | |
| Scrolling Page on an infinite feed (Safari, Chrome) | Ends at the height limit; the menu bar says the capture is ready but stopped at the height limit; the log has `scrolling capture ended: stopped at the height limit`. | |
| Scrolling Page with progress | While capturing, the menu row reads `Capturing … N%` on a page with an oracle (or a frame count without one) and rises. | |
| Scrolling Page on a lazily rendered or smooth-scrolling page | No torn or half-moved frame in the result and the capture is not cut short. | |
| Scrolling Page where scrolling is blocked (modal open) | Ends as stalled with the reason shown, not after the 5-minute cap. | |
| Set `scrollMaxHeightPt` to 3000 in settings.json, restart, capture a long page | The capture ends at about 3000 pt and says so. | |
| Scrolling Page on a window with a fixed header, a fixed composer bar and sidebars (chat app or web app) | The header and composer bar appear once, at the top and bottom; no content block is duplicated; fixed sidebars are not used to join frames (they may still repeat down the image: pick the main pane with Scrolling Area). | |
| Scrolling Page on a long article, last scroll partial (Safari, Chrome) | The page reaches the footer once with no repeated band at the bottom. | |
| Scrolling Page with a sticky header (Safari, Chrome) | The header appears once. | |
| Scrolling Page on a page with a repeated block (cookie-cutter cards, duplicated code sample) | The block appears as many times as on the page, not more. | |
| Scrolling Page on a very long page (over 30 s of frames) | The capture is not cut off while frames keep arriving; it stops by itself after at most 5 minutes. | |
| Scrolling Page on a 30 000 pt page at 2x (long article or feed, Retina display) | Glyphio's memory in Activity Monitor stays under 400 MB for the whole capture; the result reaches the editor. | |
| Scrolling Area dragged across two displays | Frames are correct on both sides of the seam for the whole capture; unplugging the second display mid-capture ends it with an error or finishes with the frames taken, never black frames. | |
| Resize the window during a Scrolling Page capture | The capture ends with the frames taken and says the region changed size. | |

The clipboard-failure row requires a debugger or development-only fault injection at the native
clipboard command boundary; do not corrupt the user's pasteboard database or install a pasteboard
replacement to provoke it. The automated delivery tests remain the authoritative repeatable check
for the exact failure payload and recovery target.

## Shortcut matrix

| Scenario | Expected observation | Result / evidence |
| --- | --- | --- |
| Record a capture shortcut | Selecting the recorder and pressing Command-Shift-S records and displays `⌘⇧S`; typed text is never accepted as shortcut input. | |
| Modifier-only press | Nothing is saved and the recorder asks for a non-modifier key. | |
| Reserved macOS chord | The recorder explains the reservation and leaves the prior shortcut unchanged. | |
| Existing Glyphio chord | The recorder identifies the conflict and leaves the prior shortcut unchanged. | |
| Clear and save | The capture action has no global binding after save and relaunch. | |
| Reset and save | The documented default returns and works immediately. | |
| Existing pre-recorder settings | Existing serialized shortcut strings load, display in macOS notation, and still fire. | |
| Refused chord is visible | Bind a capture action to a chord another app holds (for example a launcher's), save: Settings shows "Not registered" with a reason beside it, the log has one line for it, and the tray status row reads "Some shortcuts could not be registered — open Settings". | |
| Saving an unrelated setting | Change a non-shortcut setting and save: every working shortcut keeps firing, and no shortcut is dropped even briefly. | |
| Save during a scrolling capture | Save any setting while a scrolling capture runs: Esc still stops the capture. | |
| Setup: refuse a default (hold the palette chord in another app first) | The setup row says "Not registered" with the reason and offers up to three alternatives plus **Record another**; choosing one registers it and the row turns Ready. | |
| Setup: record a reserved chord (macOS Command-Space; Windows Alt+Space) | The recorder explains the reservation and keeps the old chord. | |
| Fresh install palette default | `Control+Shift+Space` opens the palette on macOS and Windows; `Alt+Space` still opens the window menu on Windows. | |
| Upgrade from a build whose palette shortcut was `Alt+Space` | The stored `Alt+Space` is kept; Settings still shows it. | |
| Key held down | Holding a capture shortcut starts one capture, not several. | |

## Clipboard palette matrix

Open the palette on the Clipboard list with five entries, two of them pinned, one of them an image.

| Scenario | Expected observation | Result / evidence |
| --- | --- | --- |
| Clear, confirm | `⌘⇧⌫` replaces the list with "Clear 5 clipboard entries? 2 pinned entries are kept."; `Enter` leaves the two pinned entries; the tray shows its acknowledgement; the palette stays open. | |
| Clear including pinned | `⌘⇧⌫` then `⌥↩` leaves no entries and shows the empty state. | |
| Cancel | `⌘⇧⌫` then `Esc` (or any other key) changes nothing and returns to the list; the palette stays open. | |
| Clear control visibility | The Clear button is absent in the Capture and Snippets lists and when the clipboard list is empty; clicking it asks the same question. | |
| Image files | After clearing, the images of removed entries are gone from the clipboard images folder and pinned images remain. | |
| Also empty the clipboard | With "and empty the current clipboard" on, pasting after clearing pastes nothing, no new history row appears, and the choice is still on at the next clear. | |
| Search active | With a search typed, the question states the total count, and the whole history is cleared, not just the matches. | |

## Expansion delivery matrix

Create a snippet containing ASCII, non-ASCII, multiple lines, and punctuation. Test in TextEdit and
one second application whose bundle identifier is recorded in the evidence.

| Scenario | Expected observation | Result / evidence |
| --- | --- | --- |
| General delivery is Paste, no application override | The expansion is complete in both apps; Glyphio restores the previous clipboard after the configured delay. | |
| Add a `keys` override for TextEdit's bundle identifier | TextEdit receives typed-key delivery while the second app continues using Paste. | |
| Add a `paste` override while the general method is Keys | Only that exact bundle identifier uses Paste; a similarly named app does not match. | |
| Remove an override and reload/relaunch | The removed application returns to the general method; no stale generated rule remains. | |

## Automated gates

Run these against the same commit before the signed session:

```bash
npm test
bash scripts/verify-edr-surface.sh
cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --workspace
cargo clippy --manifest-path espanso/Cargo.toml -p espanso-config --all-targets -- -D warnings
cargo test --manifest-path espanso/Cargo.toml -p espanso-config
```

The frontend tests cover capture delivery outcomes, permission presentation, and shortcut event
recording. The app workspace covers lifecycle state, exact-once sessions, scrolling, persisted
settings, and generated delivery configuration. The expansion-engine test pins how application
configuration contributes to the active match set.

For a managed-device release candidate, additionally verify that enabling **Launch at Login**
creates a visible entry in **System Settings → General → Login Items** and does not create a file
in `~/Library/LaunchAgents`. Record the app's SHA-256 and Developer ID authority in the release
evidence. A self-signed development build is appropriate for local development, but is not
suitable evidence for an enterprise EDR allow rule.
