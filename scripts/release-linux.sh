#!/usr/bin/env bash
#
# release-linux.sh — build the Linux packages into dist/:
#
#   Glyphio_<version>_<arch>.AppImage           one file, updates itself
#   Glyphio_<version>_<arch>.deb                Debian, Ubuntu and derivatives
#   Glyphio_<version>_<arch>_portable.tar.gz    unpack anywhere; data stays in its `Glyphio Data`
#   latest-linux.json                           updater entry, only when the signing key is set
#
# Run it on the oldest distribution the packages should support: the binaries need at least
# the glibc they were built against. `.github/workflows/packages.yml` uses Ubuntu 22.04.
#
# Usage: scripts/release-linux.sh [--bundles deb,appimage]
#
# TAURI_SIGNING_PRIVATE_KEY (and its _PASSWORD) sign the AppImage for the updater. Without it
# the packages are the same, but copies already installed are not offered them.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
log()  { printf '\033[36m[release-linux]\033[0m %s\n' "$*"; }
fail() { printf '\033[31m[release-linux] FATAL:\033[0m %s\n' "$*" >&2; exit 1; }

BUNDLES="deb,appimage"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --bundles) BUNDLES="${2:?--bundles needs a list}"; shift 2 ;;
    *) fail "unknown argument: $1" ;;
  esac
done
[[ "$(uname -s)" == "Linux" ]] || fail "run this on Linux"

VERSION=$(node -p "require('./package.json').version")
ARCH=$(uname -m)
BUNDLE="src-tauri/target/release/bundle"

bash scripts/build-engine.sh --release
rm -rf "$BUNDLE"

# Updater artifacts can only be made with the key; the packages themselves don't need it.
UPDATER=false
[[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]] && UPDATER=true
# linuxdeploy is itself an AppImage; this lets it run where FUSE is missing (containers, CI).
export APPIMAGE_EXTRACT_AND_RUN=1
npx tauri build --bundles "$BUNDLES" --config "{\"bundle\":{\"createUpdaterArtifacts\":$UPDATER}}"

mkdir -p dist
OUT="dist/Glyphio_${VERSION}_${ARCH}"
if [[ ",$BUNDLES," == *,deb,* ]]; then
  cp "$BUNDLE"/deb/*.deb "$OUT.deb"
fi
if [[ ",$BUNDLES," == *,appimage,* ]]; then
  cp "$BUNDLE"/appimage/*.AppImage "$OUT.AppImage"
  chmod +x "$OUT.AppImage"
fi

# The portable copy is the executable, its engines, the browser extension and an empty data
# folder, which is what makes it portable (docs/LINUX.md). It uses the system's WebKitGTK, like the .deb.
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/Glyphio/Glyphio Data"
install -m 755 src-tauri/target/release/glyphio "$STAGE/Glyphio/glyphio"
TRIPLE=$(rustc -Vv | sed -n 's/host: //p')
for engine in glyphio-engine glyphio-engine-wayland; do
  install -m 755 "src-tauri/binaries/$engine-$TRIPLE" "$STAGE/Glyphio/$engine"
done
cp -R extension "$STAGE/Glyphio/extension"
cp LICENSE NOTICES.md "$STAGE/Glyphio/"
tar -C "$STAGE" -czf "${OUT}_portable.tar.gz" Glyphio

if [[ "$UPDATER" == true && -f "$OUT.AppImage" ]]; then
  node -e '
    const fs = require("fs");
    const [arch, sigPath, url] = process.argv.slice(1);
    const entry = { [`linux-${arch}`]: { signature: fs.readFileSync(sigPath, "utf8").trim(), url } };
    fs.writeFileSync("dist/latest-linux.json", JSON.stringify(entry, null, 2) + "\n");
  ' "$ARCH" "$(ls "$BUNDLE"/appimage/*.AppImage.sig)" \
    "https://github.com/openhollow/glyphio/releases/download/v${VERSION}/$(basename "$OUT").AppImage"
else
  log "no updater entry (TAURI_SIGNING_PRIVATE_KEY is not set)"
fi

log "built:"
(cd dist && sha256sum "Glyphio_${VERSION}_${ARCH}"*)
