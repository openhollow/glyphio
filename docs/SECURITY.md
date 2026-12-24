# Glyphio security posture

## Threat model (short form)

Glyphio handles two sensitive things: **what you type** (a text expander must observe
keystrokes to detect triggers) and **what's on your screen** (captures may contain PII —
that's why the redaction tools exist). The design goal is that neither ever leaves the
device except content a user *deliberately* shares with a team, over a channel they control.

| asset | exposure | control |
|---|---|---|
| keystrokes | observed locally by the espanso-fork engine (macOS Accessibility) | never stored, never transmitted; engine is a local child process |
| screenshots + history | local disk only (`~/Library/Application Support/Glyphio/history`) | **no sync path exists** for history — not a policy, an absence of code |
| clipboard history | local disk only (`~/Library/Application Support/Glyphio/clipboard`, `0600`) | concealed/transient content never recorded; no sync path; off with one toggle; clearable |
| personal snippets | local SQLite; a sealed copy on *your* backend if you turn that on | off by default; encrypted on the device with a key the server never has; never serialized readable |
| team snippets | synced to *your* configured backend | TLS, bearer auth, server-side team authorization, LWW merge |
| credentials | OS keychain (macOS Keychain / Windows Credential Manager) | never in files, DB, logs, or config |

## Sync security

- **Auth:** OIDC Authorization Code + **PKCE (S256)** with `state` (CSRF) and `nonce`
  (replay) verification, loopback redirect per RFC 8252, ID-token signature/`iss`/`aud`/
  `exp` validation via the IdP's JWKS. Alternative: static API tokens (server stores SHA-256
  hashes only). Session refresh is silent; a revoked session drops to signed-out.
- **Transport:** HTTPS with standard certificate validation, enforced by config validation
  (loopback exempt for development).
- **Server:** validates the credential on every request, derives identity + team membership
  from it exclusively, enforces per-team authorization on read and write, applies input
  validation and size limits, rate-limits, and never logs tokens or record bodies.
  Least-privilege IAM in the reference AWS deployment.
- **Your own snippets, end-to-end encrypted.** Turning on *Sync my own snippets* makes a random
  160-bit key on the first device, kept in the OS keychain and entered by hand on the others.
  Records are sealed with XChaCha20-Poly1305, which also covers their id, time and version, so a
  server can withhold records but not read, alter or invent them. It does see their number, rough
  sizes and edit times. Personal sync is tied to one server and account: connecting to another
  pauses it. There is no recovery for a lost key; the snippets themselves are still on the
  devices. A device link holds the sign-in token but never the sync key.
- **Executable content never syncs.** Command snippets (`kind: command`) and espanso
  `shell`/`script` variables are local-only by design: the server rejects them on push,
  the client excludes them from push and **quarantines** them on pull (executable
  variables stripped, record applied disabled) — so even a malicious or outdated server
  cannot deliver runnable code to a teammate's machine. Imports (JSON/YAML) with
  executable content arrive disabled until the user reviews and explicitly enables each
  one.
- **Trust boundary:** the backend sees team snippet plaintext (team sharing has no E2E
  encryption — documented future work). Deploy it on infrastructure you trust with that content.

## Client hardening

- Sync is **off by default**; a fresh build makes no network calls until configured.
- No telemetry and no third-party services. The one call an unconfigured build makes is the
  launch update check against GitHub Releases, which sends nothing but the request and can be
  turned off in Settings → About. Updates carry a minisign signature verified against a public
  key compiled into the app, so a compromised release host cannot ship a payload that installs.
- **Clipboard history refuses concealed content.** A clipboard manager is a log of what you
  copy, and what people copy includes passwords — so content marked
  `org.nspasteboard.ConcealedType` (the convention password managers use; the Windows
  equivalent is `ExcludeClipboardContentFromMonitorProcessing`) is never recorded, and neither
  is anything marked transient or auto-generated. An unreadable clipboard counts as concealed.
  Apps can additionally be excluded by name, the database and every stored image are `0600`,
  entry and byte caps bound what is kept, and Settings → Clipboard clears the lot. It is on by
  default — a history that starts empty when you first need it is not a clipboard manager —
  and one toggle turns it off.
- Config files carry no secrets; the app refuses `authMode`/URL combinations that would
  downgrade transport security.
- Snippet HTML is **sanitized before rendering** in any app webview (preview, popup and
  form windows): scripts, frames, event handlers, and `javascript:` URLs are stripped.
  Team-synced bodies are treated as untrusted markup — the webviews hold Tauri IPC access.
- The engine↔app bridge (popup/form snippet kinds) is a user-only (`0600`) unix socket in
  the app data dir; it resolves only snippets that exist, are live, and are enabled, so it
  cannot be used to surface content the store doesn't currently expose.
- The browser extension reaches the app through a user-only (`0600`) unix socket, never a network
  port. Browsers let only the extension IDs in Glyphio's manifest start the relay. The extension
  can deliver pictures and ask for a capture of the front window; it cannot read snippets,
  clipboard history or past captures. Parts are size-limited and decoded with memory limits. By
  default it can see a page only when the user invokes it there; access to all sites, which the
  app's own shortcut needs for full pages, is a separate switch the browser asks about. The page's
  address is kept only when a banner line needs it. What users are told:
  [extension privacy policy](EXTENSION-PRIVACY.md).
- The espanso fork stays near-upstream so upstream security fixes rebase quickly.
- **Login launch is the system's native login item (`SMAppService`), not a script or a
  user-written launchd plist.** Upgrades remove the previous Glyphio-owned LaunchAgent only after
  verifying that it runs a `Contents/MacOS/glyphio` inside a bundle identified as `io.glyphio.app`,
  and remove the old scripted login item once. The expansion engine no longer gathers OS-version details on startup.

## Reporting a vulnerability

Open a GitHub security advisory (preferred) or email the maintainer privately. Please do not
file public issues for exploitable problems. You can expect an acknowledgement within a few
days; fixes to the sync server or auth path take priority over everything else.
