#!/usr/bin/env bash
#
# release-windows.sh — build the Windows packages into dist/ (run it in Git Bash):
#
#   Glyphio_<version>_x64-setup.exe      installer, for the current user, no administrator
#   Glyphio_<version>_x64_portable.zip   unpack anywhere; data stays in its `Glyphio Data`
#   latest-windows.json                  updater entry, only when the signing key is set
#
# Neither is signed with a Windows certificate, so SmartScreen asks once (docs/INSTALL.md).
#
# TAURI_SIGNING_PRIVATE_KEY (and its _PASSWORD) sign the installer for the updater. Without it
# the packages are the same, but copies already installed are not offered them.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
log()  { printf '\033[36m[release-windows]\033[0m %s\n' "$*"; }
fail() { printf '\033[31m[release-windows] FATAL:\033[0m %s\n' "$*" >&2; exit 1; }
[[ "$(uname -s)" == MINGW* || "$(uname -s)" == MSYS* ]] || fail "run this on Windows, in Git Bash"

VERSION=$(node -p "require('./package.json').version")
ARCH=x64
BUNDLE="src-tauri/target/release/bundle"

bash scripts/build-engine.sh --release
rm -rf "$BUNDLE"

# Updater artifacts can only be made with the key; the packages themselves don't need it.
UPDATER=false
[[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]] && UPDATER=true
npx tauri build --config "{\"bundle\":{\"createUpdaterArtifacts\":$UPDATER}}"

mkdir -p dist
OUT="Glyphio_${VERSION}_${ARCH}"
cp "$BUNDLE"/nsis/*-setup.exe "dist/$OUT-setup.exe"

# The portable copy is the app, its engine, the browser extension and an empty data folder,
# which is what makes it portable.
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/Glyphio/Glyphio Data"
cp src-tauri/target/release/glyphio.exe "$STAGE/Glyphio/"
cp "src-tauri/binaries/glyphio-engine-$(rustc -Vv | sed -n 's/host: //p').exe" "$STAGE/Glyphio/glyphio-engine.exe"
cp -R extension "$STAGE/Glyphio/extension"
cp LICENSE NOTICES.md "$STAGE/Glyphio/"
rm -f "dist/${OUT}_portable.zip"
(cd "$STAGE" && 7z a -tzip -bso0 "$OLDPWD/dist/${OUT}_portable.zip" Glyphio)

if [[ "$UPDATER" == true ]]; then
  node -e '
    const fs = require("fs");
    const [sigPath, url] = process.argv.slice(1);
    const entry = { "windows-x86_64": { signature: fs.readFileSync(sigPath, "utf8").trim(), url } };
    fs.writeFileSync("dist/latest-windows.json", JSON.stringify(entry, null, 2) + "\n");
  ' "$(ls "$BUNDLE"/nsis/*-setup.exe.sig)" \
    "https://github.com/openhollow/glyphio/releases/download/v${VERSION}/$OUT-setup.exe"
else
  log "no updater entry (TAURI_SIGNING_PRIVATE_KEY is not set)"
fi

log "built:"
(cd dist && sha256sum "$OUT"*)
