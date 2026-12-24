# Windows support

Status: **built and tested in CI**. GitHub builds the app, the engine and the installer on
Windows, runs the platform's tests there, starts the built app, types a trigger into another
program and takes a capture (`scripts/smoke.py`). It has not yet been used day to day on a PC,
and the checks in [Still to check by hand](#still-to-check-by-hand) need one.

## How each part works

Everything is in `src-tauri/src/platform/windows/`.

| Capability | How | File |
| --- | --- | --- |
| Screen and window capture | `BitBlt` from the desktop, which includes layered windows. Window edges come from DWM, without the invisible resize border | `screen.rs`, `window_list.rs` |
| Region and window picker | Windows has none an app can call. A still of every display is shown dimmed in one topmost window, and the choice is cut out of the still. The arithmetic is in `platform/selection.rs`, tested on every system | `picker.rs` |
| Clipboard | Sequence number for changes. Content marked `ExcludeClipboardContentFromMonitorProcessing`, `Clipboard Viewer Ignore` or `CanIncludeInClipboardHistory` = 0 is not recorded. Images are written as PNG and DIB | `clipboard.rs` |
| Paste and scrolling | `SendInput`. The wheel turns in whole clicks, never further than asked | `input.rs` |
| Page details and scroll position | UI Automation: the browser's document element has the address, the frame and the scroll percentage | `inspect.rs` |
| Text recognition | `Windows.Media.Ocr`, offline, in the user's installed languages | `ocr.rs` |
| Engine | The espanso fork built with MSVC. It is put in a job object that ends it with the app, however the app ends | `process.rs` |
| Engine and browser connections | Named pipes that only the current user can open | `platform/local_socket.rs` |
| Login item | A value under the user's `Run` key, which Task Manager can switch off | `autostart.rs` |
| Browser extension | Manifest files under `%LOCALAPPDATA%\Glyphio\browsers`, named in the registry | `install.rs` |

There are no permissions to ask for, so setup has only Shortcuts and Finish.

## Coordinates

Global points are **physical pixels**, as on X11. With displays at different scales there is no
other single coordinate space. Windows are placed in units of the display they are on, so
`windows.rs` keeps positions together with their `Screen`, and `WindowQuery::display_scale`
says how many pixels make one unit. Every call that reads coordinates holds `screen::aware()`,
because Windows gives scaled-down numbers to a thread that has not declared itself per-monitor
aware.

## Building

Needs Rust (MSVC), the Visual Studio C++ build tools, Node, and Git Bash:

```sh
npm install
bash scripts/build-engine.sh
npx tauri dev
bash scripts/release-windows.sh       # installer and portable zip, into dist/
```

`.github/workflows/packages.yml` does the same and attaches the packages to each published
release. With the `TAURI_SIGNING_PRIVATE_KEY` secret set, the installer also joins the updater
manifest. Without it, Windows users update by downloading.

From Linux or macOS, `cargo clippy --target x86_64-pc-windows-msvc` type-checks all of it.

## Still to check by hand

- Where the palette, preview and editor open with two displays at different scales. Captures
  across them are tested for every package (`scripts/smoke-displays.py`).
- Scrolling Page in Chrome, Edge and Firefox to the end of a long page.
- Text selection from an image in the editor.
- An update from one installed version to the next.

## Known limits

- No Windows code-signing certificate, so SmartScreen warns about the installer once.
- Windows drops input sent to a program running as administrator, so pasting and scrolling do
  not work there unless Glyphio runs as administrator too.
- Protected video shows black in captures, as it does in every capture tool.
