# Installing Glyphio

On a Mac, read on. For the others, go to [Windows](#windows) or [Linux](#linux).

Glyphio is **not yet notarized by Apple**. Notarization requires a Developer ID at $99/year,
and the project is donation-funded — so until that's covered, macOS will treat a downloaded
build as untrusted. Everything below is about getting past that cleanly.

Nothing here is a security bypass in the alarming sense: you are telling macOS that you trust
software whose publisher Apple hasn't vouched for. Decide that on the usual grounds — the
source is public, the build is reproducible from it, and the checksums are published with each
release.

## macOS: DMG from GitHub Releases

1. Download `Glyphio_<version>_universal.dmg` from
   [Releases](https://github.com/openhollow/glyphio/releases). It runs natively on both
   Apple Silicon and Intel Macs with macOS 14 (Sonoma) or later. Releases up to 1.2.4 were
   Apple Silicon only and are named `_aarch64.dmg`.
2. Verify the checksum against the one in the release notes:
   ```bash
   shasum -a 256 ~/Downloads/Glyphio_*.dmg
   ```
3. Open the DMG and drag Glyphio to Applications.
4. Launch it. macOS will refuse the first time — this is expected.
5. Open **System Settings → Privacy & Security**, scroll down, and click **Open Anyway** next
   to the message about Glyphio. Confirm.

On macOS 15 and later this System Settings step is the only route: the old
Control-click → Open shortcut no longer overrides Gatekeeper for unsigned apps.

You do this once. Updates installed through Glyphio's own updater are verified against the
project's signing key and don't repeat it.

## macOS: Homebrew

```bash
brew install --cask openhollow/tap/glyphio
```

This installs the same DMG, so steps 4 and 5 above still apply. Glyphio goes on updating itself.
`brew uninstall --cask glyphio` keeps your snippets and captures; adding `--zap` removes them.

The cask lives in [openhollow/homebrew-tap](https://github.com/openhollow/homebrew-tap), which
looks for a new release every day. After publishing one, run its **Update** workflow to have it
there at once.

## Windows

1. Download `Glyphio_<version>_x64-setup.exe` from
   [Releases](https://github.com/openhollow/glyphio/releases) and run it. It installs for your
   account only and never asks for an administrator.
2. SmartScreen says the publisher is unknown, because Glyphio has no Windows certificate. Choose
   **More info**, then **Run anyway**. This happens once.

Windows 10 (2004) or later. `Glyphio_<version>_x64_portable.zip` is the same app without an
installer: unpack it anywhere, and its data stays in the folder. See
[Windows support](WINDOWS.md).

## Linux

From the same page, for 64-bit Intel and AMD:

- **AppImage**: `chmod +x Glyphio_*.AppImage` and run it. It can update itself.
- **Debian and Ubuntu**: `sudo apt install ./Glyphio_*_x86_64.deb`
- **Portable**: unpack `Glyphio_*_portable.tar.gz` anywhere; its data stays in the folder.

Everything works on X11. Wayland does not let apps see or drive other windows, so capture goes
through your desktop's own picker, and scrolling capture and pasting for you are off. Install
`tesseract-ocr` to select text in images. See [Linux support](LINUX.md).

Expanding snippets on Wayland needs the `wl-clipboard` package and access to your keyboard, which
the system gives to the `input` group. Any app you run can then read what you type, so decide
whether you want that:

```bash
sudo usermod -aG input $USER
# only for the AppImage and the portable copy; the .deb installs this rule
echo 'KERNEL=="uinput", GROUP="input", MODE="0660", OPTIONS+="static_node=uinput"' | sudo tee /etc/udev/rules.d/70-glyphio-uinput.rules
```

Then restart the computer. Until this is done, Glyphio's settings say what is missing. Snippets
don't expand in terminals on Wayland.

### Commands

A running Glyphio also takes commands, for a script or a shortcut set in your desktop's own
settings. They work on every system:

```bash
glyphio --capture snip              # fullWindow, frontWindow, visible, pageOnly, scrollingPage, scrolling
glyphio --capture snip --silent     # straight to the clipboard and History
glyphio --open palette              # history, clipboard
```

## macOS: build from source

No Gatekeeper involvement at all, because you built it.

```bash
git clone https://github.com/openhollow/glyphio.git
cd glyphio
npm install
npm run engine        # build + sign the expansion engine sidecar
npm run release       # → dist/Glyphio_<version>_universal.dmg
                      #   (add `-- --native` for a quicker build for this Mac only)
```

Requires Rust stable, Node 18+, and macOS Command Line Tools (full Xcode is not needed).

## First run

Glyphio asks for two macOS permissions, each with an in-app explanation:

| Permission | Why | Without it |
|---|---|---|
| **Accessibility** | Typing expansions into other apps | Snippets don't expand |
| **Screen Recording** | Capturing the screen | Captures come out black |

Screen Recording only takes effect on the **next** launch — macOS caches the answer for the
life of the process. Glyphio offers to relaunch itself when you grant it.

## Portable copy

To run Glyphio from a USB stick or any folder without it touching your user profile, create a
folder named `Glyphio Data` next to `Glyphio.app`. That copy then keeps all of its data and
its log in that folder, and it never registers itself to open at login. Sync sign-ins still go
to the keychain of the Mac you're on. See [Linux support](LINUX.md#portable-copy-done) for
the details.

## Browser extension (optional)

Page captures work without it. The extension makes full-page captures exact, works in Firefox, and
adds snip, visible area, full page and full window to the browser's toolbar.

1. In Glyphio, open **Settings › Capture › Browser extension** and press **Connect browsers**, then
   **Show extension folder**.
2. Chrome, Edge, Brave, Vivaldi, Arc, Opera: open `chrome://extensions`, turn on **Developer
   mode**, and drop the `extension` folder on the page.
3. Firefox (140 or later): open `about:debugging#/runtime/this-firefox`, choose **Load Temporary
   Add-on** and pick `manifest.json` in that folder. Firefox removes it when it quits; keeping it
   needs a copy signed by Mozilla, which is not [published](EXTENSION-STORES.md) yet.
4. To let Glyphio's own Scrolling Page shortcut use it, tick **Let Glyphio's own shortcuts capture
   full pages here** in the extension's popup.

## Updates

Glyphio checks GitHub on launch for a newer release and tells you in **Settings → About**. It
sends nothing but the request; there is no telemetry. Turn the check off with the toggle in
that same section if you'd rather look yourself.

Updates are verified against Glyphio's own signing key before anything is installed. That key
is independent of Apple's, which is why updates work correctly on an unsigned build.

To keep those permissions across updates, every release is signed with the same certificate:
macOS files them under it. `scripts/release.sh` refuses to package a build signed with any
other (`packaging/macos-signing-requirement.txt` records the right one).

## When Glyphio becomes notarized

Nothing about installing will change except that the warnings stop. One thing *will* be
visible: signing identity is part of how macOS remembers permission grants, so switching to a
Developer ID resets them. You'll be asked for Accessibility and Screen Recording once more,
and everything else — snippets, history, settings, sync — is untouched.
