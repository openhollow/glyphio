# Linux support

Status: **built and tested in CI on X11**. Every piece below exists. The packages are built by
GitHub, and the built app is started there under X11, where a typed trigger must expand and a
capture must reach History (`scripts/smoke.py`). What Wayland offers differs between desktops;
[what was tried by hand](#wayland-desktops) is listed below.

## The short version

Most of Glyphio is already portable (see `WINDOWS.md`, "What ports unchanged"): the Tauri shell,
all of `ui/`, the stores, sync and capture orchestration. On Linux, two things decide how much
works: whether the session is **X11 or Wayland**, and the fact that **Wayland gives apps no
global view of the screen or input**. X11 gets everything. Wayland gets what the desktop
portals offer, and the rest is switched off with an explanation instead of failing silently.

| Capability | X11 | Wayland |
| --- | --- | --- |
| Visible screen, front window, region | `GetImage` over `x11rb`. The region picker is the screenshot portal, or `slop` where there is no portal | `org.freedesktop.portal.Screenshot`. Its interactive mode is the region picker, and stands in when the desktop refuses a picture without asking. "Visible" is the whole desktop, since Wayland won't say where the cursor is |
| Front window details (title, pid, bounds) | `_NET_ACTIVE_WINDOW`, `_NET_WM_PID`, `_NET_WM_NAME` | Not available. Window modes fall back to the portal picker |
| Scrolling capture | XTest scroll events plus the pure stitcher | Off: there is no input injection |
| Paste into the front app | XTest Ctrl+V | Off: Glyphio copies and says "press Ctrl+V" |
| Clipboard history | Text and images through the clipboard plugin. XFixes owner-change events stand in for macOS's change counter | Owner changes are seen through XWayland, which most compositors keep in sync with the Wayland clipboard. A native `wl-data-control` watcher is a later option |
| Concealed clipboard (password managers) | `x-kde-passwordManagerHint` target | Same |
| Global hotkeys | `tauri-plugin-global-shortcut` | `org.freedesktop.portal.GlobalShortcuts` (Plasma 6, GNOME 48+), else a [command](INSTALL.md#commands) the user binds in their desktop's settings |
| Text expansion (engine) | espanso's X11 backend | espanso's Wayland backend: it reads the keyboards and types through `/dev/uinput`, which needs the `input` group and a [udev rule](../packaging/linux/70-glyphio-uinput.rules), plus `wl-clipboard`. [Setup](INSTALL.md#linux) |
| Page identity (URL, title) | Window-title parsing only. AT-SPI is a later option | Not available |
| Text recognition | `tesseract` if installed, otherwise the action says how to install it | Same |
| Launch at login | XDG autostart entry (done) | Same (done) |
| Permissions | None to ask for | The portal asks per capture. The engine is not started until its keyboard access is there, and Settings says what to run |

## Wayland desktops

Portals decide per app, by an app id. Glyphio is always `Glyphio`: it registers that name with the
portal (`portal.rs`, `introduce`), because the name the portal works out by itself changes with how
the app was started, and is empty at login. The portal looks the name up in the installed
`.desktop` files, so an AppImage writes a hidden one for itself (`entry.rs`). A portable copy
writes nothing and gets what the desktop offers without a name.

| Desktop | Shortcuts | Captures |
| --- | --- | --- |
| GNOME 46 (Ubuntu 24.04) | No portal: bind `glyphio --capture <mode>` in Settings | Visible screen, region and window |
| GNOME 50 (Ubuntu 26.04) | GNOME asks once, then remembers | Region and window through GNOME's picker. GNOME asks whether to allow pictures of the whole screen only while a Glyphio window is in front; until that is allowed, "Visible" opens the picker |
| Plasma 5.27 | Its portal never assigns any, so Glyphio doesn't ask: bind the command | Not confirmed: its test session could not draw one |
| Plasma 6.6 | Plasma asks once, then remembers. Change them in System Settings | Plasma asks once whether to allow pictures of the whole screen, and has its own dialog for the rest. The first gives a picture of the whole desktop; taking one through the dialog is not confirmed |

Checked on 2026-12-24 in test sessions without a graphics card.

Expanding snippets was checked with a virtual keyboard under sway, and is checked again for every
package (`scripts/smoke-wayland.sh`). It does not work in terminals: the text is pasted with
Ctrl+V, which terminals ignore, and Wayland doesn't say that a terminal is in front.

## Portable copy (done)

A copy is **portable** when a folder named `Glyphio Data` sits next to it: beside
`Glyphio.app` on macOS, beside the `.AppImage` on Linux, or inside the unpacked portable
tarball. All data lives in that folder: snippets, history, clipboard, settings, the engine's
config, and the log (`logs/`). A portable copy never registers a login item and is never
offered a move into Applications or warned about other installed copies. `src/paths.rs`
(`choose_location`) decides this once per process.

These still live in the user's profile, not the data folder:

- **Sync credentials** stay in the OS keychain (macOS Keychain, Secret Service on Linux),
  deliberately. A token on a USB stick is a token anyone who finds the stick can use. A portable
  copy signs in again on each new computer.
- **The webview's own storage** (WebKit caches, and the handful of `localStorage` flags the
  setup window keeps). Nothing a user would miss is there.

On macOS, a quarantined app run from a download or a stick may be *translocated*: Gatekeeper
runs it from a random read-only path, where the data folder can't be seen. Remove the
quarantine (`xattr -dr com.apple.quarantine Glyphio.app`) or copy it with Finder first.

## Order of work

Each step is one pull request and leaves the tree green on all three CI jobs.

1. **Foundation and portable mode** (done). `src/platform/linux/` with process control, autostart
   and install. The platform's log folder (`~/.local/state/Glyphio`). The portable data folder.
   The data root is added to the asset-protocol scope at runtime. The engine's runtime folder
   moves to `$XDG_RUNTIME_DIR` (or the temp folder) when a deep data root would make its
   socket paths too long. An `App (Linux)` CI job builds and tests the app on Ubuntu.
2. **Capture, clipboard and paste** (done). An X11 backend with `x11rb`
   (`src/platform/linux/x11.rs`) and the portal with `ashpd` (`portal.rs`), chosen once from
   `WAYLAND_DISPLAY`/`XDG_SESSION_TYPE`. Rather than drawing our own overlay, the region picker
   is the desktop's own, through the portal. That works on X11 and Wayland, and `slop` is the
   fallback on bare window managers. What Wayland can't do refuses with a reason. The CI job
   runs the tests under Xvfb, so the X11 code is exercised for real.
3. **Hotkeys** (done). `shortcuts.rs` binds through the GlobalShortcuts portal on Wayland; the
   desktop shows its own dialog and may assign other keys. `glyphio --capture <mode>` and
   `--open <view>` reach the running app through the single-instance plugin, so any desktop can
   bind a key to them.
4. **Engine sidecar** (done). Two builds, `glyphio-engine` (X11) and `glyphio-engine-wayland`,
   because espanso picks one when it is compiled. The supervisor chooses by session type.
5. **Packaging and CI** (done). `scripts/release-linux.sh` makes the AppImage, the `.deb` and the
   portable tarball; `.github/workflows/packages.yml` runs it and attaches the packages to each
   published release. With the `TAURI_SIGNING_PRIVATE_KEY` secret set, the AppImage also joins
   the updater manifest. Without it, Linux users update by downloading.

## Building on Linux

```sh
sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
  librsvg2-dev libxdo-dev libx11-dev libxtst-dev libxkbcommon-dev libdbus-1-dev patchelf xdg-utils
npm install
bash scripts/build-engine.sh          # both engines
cargo test --manifest-path src-tauri/Cargo.toml --workspace
bash scripts/release-linux.sh         # packages, into dist/
```

To run only the tests, placeholders do for the engines:

```sh
mkdir -p src-tauri/binaries
for n in glyphio-engine glyphio-engine-wayland; do
  f=src-tauri/binaries/$n-x86_64-unknown-linux-gnu; printf '#!/bin/sh\nexit 1\n' > "$f"; chmod +x "$f"
done
```
