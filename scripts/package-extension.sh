#!/usr/bin/env bash
# Pack extension/ for the stores: one zip for the Chrome Web Store (and Edge), one for Mozilla.
#
#   scripts/package-extension.sh        → dist/extension/glyphio-{chrome,firefox}-X.Y.Z.zip
#
# The folder itself serves both kinds of browser when loaded by hand. The stores are stricter, so
# each gets a manifest without the other's fields. How to submit: docs/EXTENSION-STORES.md.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(node -p "require('./extension/manifest.json').version")
OUT=dist/extension
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$OUT"

for browser in chrome firefox; do
  cp -R extension "$STAGE/$browser"
  node - "$STAGE/$browser/manifest.json" "$browser" <<'JS'
const fs = require('fs');
const [path, browser] = process.argv.slice(2);
const m = JSON.parse(fs.readFileSync(path, 'utf8'));
delete m.key; // fixes the ID of a copy loaded by hand; the Chrome Web Store refuses it at first
if (browser === 'chrome') {
  delete m.browser_specific_settings;
  delete m.background.scripts;
} else {
  delete m.minimum_chrome_version;
  delete m.background.service_worker;
  // Mozilla forbids keeping anything from a private window, and Glyphio keeps captures.
  m.incognito = 'not_allowed';
}
fs.writeFileSync(path, JSON.stringify(m, null, 2) + '\n');
JS
  zip="$PWD/$OUT/glyphio-$browser-$VERSION.zip"
  rm -f "$zip"
  (cd "$STAGE/$browser" && zip -qrX "$zip" . -x '*.DS_Store')
  echo "$OUT/glyphio-$browser-$VERSION.zip"
done
