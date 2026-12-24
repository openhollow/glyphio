# Publishing the browser extension

`scripts/package-extension.sh` writes one package per store to `dist/extension/`. Both stores need
a new version only when `extension/` changed; a release that leaves it alone needs no upload.

The Chrome package also suits Edge, Brave, Vivaldi, Arc and Opera, which install from the Chrome
Web Store.

## Extension IDs

The app talks only to extensions whose ID it knows (`src-tauri/src/extension/mod.rs`).

- **Firefox:** `extension@glyphio.app`, set in the manifest. The Mozilla copy works with every app
  version that has the extension (1.3.0 on).
- **Chrome:** the store chooses the ID on the first upload, and it never changes after. Until that ID
  is in `CHROMIUM_IDS` and released, the store's copy cannot reach the app and only saves captures
  from a tab. Browsers already connected learn of the new ID the next time the updated app starts.
  The `key` in `extension/manifest.json` keeps the ID of a copy loaded by hand; the package leaves
  it out because the store refuses it on a first upload.

## First submission: Mozilla

1. Sign in at <https://addons.mozilla.org/developers/> and choose **Submit a New Add-on**, **On this
   site**.
2. Upload the `firefox` package. Compatibility: **Firefox** only, not Android.
3. "Do you use minifiers, bundlers…": **No**. The files are the source.
4. Fill in the listing from [Listing](#listing). Category: **Photos, Music & Videos** or the nearest
   offered. License: **GNU General Public License v3.0**.
5. Tick **This add-on has a privacy policy** and paste [the policy](EXTENSION-PRIVACY.md).
6. Paste [Notes for reviewers](#notes-for-reviewers) and submit.

## First submission: Chrome Web Store

1. Sign in at <https://chrome.google.com/webstore/devconsole>. The first time, accept the developer
   agreement and pay Google's one-time registration fee. The account needs 2-Step Verification.
2. **New item**, upload the `chrome` package. This only makes a draft.
3. Copy the **item ID** into `CHROMIUM_IDS` and release the app.
4. Store listing: from [Listing](#listing). Category: **Tools**. Language: English.
5. Privacy: from [Privacy answers](#privacy-answers).
6. **Submit for review**, once the release from step 3 is out.

## Listing

**Name:** Glyphio

**Summary** (from the manifest): Capture just the page: a region, the visible area or the whole
scrolling page, straight into the Glyphio app.

**Description:**

> Glyphio captures the web page and nothing around it: no tabs, no address bar, no bookmarks.
>
> • Snip: drag over the part you want
> • Visible area: the page as you see it
> • Full page: scrolls from top to bottom and joins it into one image, with a sticky header shown once
> • Full window: tabs and toolbar included (needs the Glyphio app)
>
> With the free Glyphio app for Mac, Windows and Linux, captures go straight to its editor,
> clipboard and capture history on your computer. In Glyphio, open Settings › Capture › Browser
> extension and press Connect browsers.
>
> Without the app, each capture opens in a tab, ready to save as PNG or copy.
>
> Private by design: captures stay on your computer. The extension has no server, account, ads or
> analytics, and sees a page only when you capture it. To capture, it handles the page's picture,
> title and address, and passes them to the Glyphio app on the same computer if you have connected
> it.
>
> Open source (GPL-3.0): https://github.com/openhollow/glyphio

**Homepage:** <https://github.com/openhollow/glyphio> · **Support:**
<https://github.com/openhollow/glyphio/issues>

**Images** (`packaging/extension-store/`): the three 1280 × 800 screenshots in order, and
`promo-440x280.png` as Chrome's small promo tile. The icon is `extension/icons/128.png`.

## Privacy answers

**Single purpose:** Captures images of the web page the user is viewing (a region, the visible area
or the full page) and hands them to the user's Glyphio app or a tab to save.

| Permission | Justification |
| --- | --- |
| `activeTab` | Takes the picture of the current tab when the user clicks a capture button or presses the extension's shortcut. |
| `scripting` | Runs the extension's own packaged code in that tab: the overlay for choosing a region, and the scrolling and measuring that a full-page capture needs. The page is put back afterwards. |
| `nativeMessaging` | Hands the capture to the Glyphio app on the same computer, and lets the app's shortcuts ask for one. |
| `storage` | Remembers the "Copy straight to the clipboard" tick box and the last error message. |
| Host permissions (`<all_urls>`, optional) | Off by default. Asked for only if the user ticks "Let Glyphio's own shortcuts capture full pages here". A shortcut pressed in the desktop app gives the extension no activeTab access, and the user may capture any site. |

**Remote code:** No, I am not using remote code.

**Data usage:** tick **Website content** (the picture) and **Web history** (the captured page's title
and address). Neither leaves the computer. Tick all three certifications.

**Privacy policy:** <https://github.com/openhollow/glyphio/blob/main/docs/EXTENSION-PRIVACY.md>

## Notes for reviewers

> The extension works without the companion app: click the toolbar button on any page, choose Snip,
> Visible area or Full page, and the capture opens in a tab to save or copy. "Full window" needs the
> app and is disabled without it. No account is needed.
>
> With the Glyphio app installed (https://github.com/openhollow/glyphio/releases), press Settings ›
> Capture › Browser extension › Connect browsers in the app, and captures go to the app by native
> messaging. They stay on the computer. The page's picture, title and address are declared as
> websiteContent and browsingActivity in Firefox because they are passed to that app.
>
> The code is not minified or bundled. Source: https://github.com/openhollow/glyphio/tree/main/extension

## Later versions

Run the script, then upload the package to the existing item in each store. If the permissions or
what is sent to the app changed, update the answers here and
[the privacy policy](EXTENSION-PRIVACY.md) first.
