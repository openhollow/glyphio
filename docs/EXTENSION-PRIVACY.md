# Privacy policy: Glyphio browser extension

Last updated 24 December 2026. This covers the Glyphio extension for Chrome and other Chromium
browsers, and for Firefox.

**The extension sends nothing over the internet.** There is no server, account, analytics,
advertising or tracking. Its makers never receive your captures or learn which pages you visit.

## What it handles, and when

Only when you take a capture, from its toolbar button, its shortcuts or a shortcut of the Glyphio
app, the extension handles:

| Data | Why |
| --- | --- |
| A picture of the page you capture | It is the capture. |
| That page's title | To name the capture. |
| That page's address | So the app can print it on the capture, if you turned that on in Glyphio. |

It does not read or record any other page, and it keeps no history of pages.

## Where it goes

- **With the Glyphio app connected**, the capture goes to the app on the same computer, through the
  browser's native messaging. The app copies it to the clipboard, opens it or keeps it in its local
  capture history, as you set it up. You can delete captures there. The page address is discarded
  unless you turned on the browser details in Glyphio's settings.
- **Without the app**, the capture opens in a new tab for you to save or copy. The extension holds
  the latest one in memory until the browser puts the extension to sleep, and writes it nowhere.

The extension stores two things in the browser: whether "Copy straight to the clipboard" is ticked,
and the message from a capture that failed, until you have seen it.

Nothing is sold, shared with or transferred to anyone.

## Access to pages

By default the extension can see a page only when you use it there. "Let Glyphio's own shortcuts
capture full pages here" asks the browser for access to all sites, because a shortcut pressed in
the app is not a click in the browser. It is off unless you turn it on, and unticking it gives the
access back. Even then, pages are read only while a capture you asked for is running.

In Firefox the extension does not run in private windows.

## Limited use

The use of information received from Google APIs will adhere to the
[Chrome Web Store User Data Policy](https://developer.chrome.com/docs/webstore/program-policies/user-data-faq),
including the Limited Use requirements.

## Questions and changes

Ask by opening an [issue](https://github.com/openhollow/glyphio/issues). Changes to this policy are
made in this file, whose history is public.
