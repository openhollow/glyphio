# Installing Glyphio

Glyphio is **not yet notarized by Apple**. Notarization requires a Developer ID at $99/year,
and the project is donation-funded — so until that's covered, macOS will treat a downloaded
build as untrusted. Everything below is about getting past that cleanly.

Nothing here is a security bypass in the alarming sense: you are telling macOS that you trust
software whose publisher Apple hasn't vouched for. Decide that on the usual grounds — the
source is public, the build is reproducible from it, and the checksums are published with each
release.

## Option 1 — DMG from GitHub Releases

1. Download `Glyphio_<version>_universal.dmg` from
   [Releases](https://github.com/glyphiohq/glyphio/releases). It runs natively on both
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

## Option 2 — Build from source

No Gatekeeper involvement at all, because you built it.

```bash
git clone https://github.com/glyphiohq/glyphio.git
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
3. Firefox (128 or later): open `about:debugging#/runtime/this-firefox`, choose **Load Temporary
   Add-on** and pick `manifest.json` in that folder. Firefox removes it when it quits; keeping it
   needs a copy signed by Mozilla, which Glyphio does not publish yet.
4. To let Glyphio's own Scrolling Page shortcut use it, tick **Let Glyphio's own shortcuts capture
   full pages here** in the extension's popup.

## Updates

Glyphio checks GitHub on launch for a newer release and tells you in **Settings → About**. It
sends nothing but the request; there is no telemetry. Turn the check off with the toggle in
that same section if you'd rather look yourself.

Updates are verified against Glyphio's own signing key before anything is installed. That key
is independent of Apple's, which is why updates work correctly on an unsigned build.

## When Glyphio becomes notarized

Nothing about installing will change except that the warnings stop. One thing *will* be
visible: signing identity is part of how macOS remembers permission grants, so switching to a
Developer ID resets them. You'll be asked for Accessibility and Screen Recording once more,
and everything else — snippets, history, settings, sync — is untouched.
