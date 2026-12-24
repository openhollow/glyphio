#!/usr/bin/env bash
#
# build-engine.sh — build the headless Glyphio engine (espanso fork) sidecar, place it where Tauri
# expects it, and sign it with the stable dev identity so the macOS Accessibility grant survives.
#
# On Linux it builds two engines instead, because espanso chooses X11 or Wayland when it is
# compiled: `glyphio-engine` and `glyphio-engine-wayland`. On Windows (in Git Bash) it builds one.
# Nothing is signed on either.
#
# Usage:  scripts/build-engine.sh                        # debug build (for `npm run dev`)
#         scripts/build-engine.sh --release              # release build for this Mac
#         scripts/build-engine.sh --release --universal  # Apple Silicon + Intel, for releases
#
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TRIPLE="$(rustc -Vv | sed -n 's/host: //p')"

PROFILE_DIR="debug"
CARGO_PROFILE_FLAG=""
UNIVERSAL=0
for arg in "$@"; do
  case "$arg" in
    --release)   PROFILE_DIR="release"; CARGO_PROFILE_FLAG="--release" ;;
    --universal) UNIVERSAL=1 ;;
    *) echo "[build-engine] unknown argument: $arg" >&2; exit 1 ;;
  esac
done

log() { printf '\033[36m[build-engine]\033[0m %s\n' "$*"; }

build() { # [target triple]
  (cd "$REPO_ROOT/espanso" && \
    cargo build $CARGO_PROFILE_FLAG ${1:+--target "$1"} --no-default-features --features native-tls -p espanso)
}

if [[ "$(uname -s)" == "Linux" ]]; then
  mkdir -p "$REPO_ROOT/src-tauri/binaries"
  for session in x11 wayland; do
    name="glyphio-engine" features="vendored-tls"
    [[ "$session" == "wayland" ]] && name="glyphio-engine-wayland" features="vendored-tls,wayland"
    log "Building engine ($PROFILE_DIR, $session)…"
    (cd "$REPO_ROOT/espanso" && cargo build $CARGO_PROFILE_FLAG --no-default-features --features "$features" -p espanso)
    install -m 755 "$REPO_ROOT/espanso/target/$PROFILE_DIR/espanso" "$REPO_ROOT/src-tauri/binaries/$name-$TRIPLE"
    log "Copied → src-tauri/binaries/$name-$TRIPLE"
    if [[ -d "$REPO_ROOT/src-tauri/target/$PROFILE_DIR" ]]; then
      install -m 755 "$REPO_ROOT/espanso/target/$PROFILE_DIR/espanso" "$REPO_ROOT/src-tauri/target/$PROFILE_DIR/$name"
    fi
  done
  exit 0
fi

if [[ "$(uname -s)" == MINGW* || "$(uname -s)" == MSYS* ]]; then
  log "Building engine ($PROFILE_DIR, Windows)…"
  build
  mkdir -p "$REPO_ROOT/src-tauri/binaries"
  cp "$REPO_ROOT/espanso/target/$PROFILE_DIR/espanso.exe" "$REPO_ROOT/src-tauri/binaries/glyphio-engine-$TRIPLE.exe"
  log "Copied → src-tauri/binaries/glyphio-engine-$TRIPLE.exe"
  if [[ -d "$REPO_ROOT/src-tauri/target/$PROFILE_DIR" ]]; then
    cp "$REPO_ROOT/espanso/target/$PROFILE_DIR/espanso.exe" "$REPO_ROOT/src-tauri/target/$PROFILE_DIR/glyphio-engine.exe"
  fi
  exit 0
fi

# 1. Build the headless espanso fork (no modulo/wxWidgets — no full Xcode needed).
if [[ "$UNIVERSAL" == "1" ]]; then
  # A universal app needs every sidecar universal too: Tauri looks for
  # `glyphio-engine-universal-apple-darwin` and copies it into the bundle as is.
  log "Building engine ($PROFILE_DIR, arm64 + x86_64)…"
  rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
  build aarch64-apple-darwin
  build x86_64-apple-darwin
  SRC="$REPO_ROOT/espanso/target/universal/$PROFILE_DIR/espanso"
  mkdir -p "$(dirname "$SRC")"
  lipo -create -output "$SRC" \
    "$REPO_ROOT/espanso/target/aarch64-apple-darwin/$PROFILE_DIR/espanso" \
    "$REPO_ROOT/espanso/target/x86_64-apple-darwin/$PROFILE_DIR/espanso"
  TRIPLE="universal-apple-darwin"
  # `tauri build --target universal-apple-darwin` compiles each architecture on its own, and
  # each of those builds checks for its own `-<arch>-apple-darwin` sidecar before the
  # universal one is bundled. Leave the thin slices there too.
  mkdir -p "$REPO_ROOT/src-tauri/binaries"
  for t in aarch64-apple-darwin x86_64-apple-darwin; do
    cp "$REPO_ROOT/espanso/target/$t/$PROFILE_DIR/espanso" "$REPO_ROOT/src-tauri/binaries/glyphio-engine-$t"
    chmod +x "$REPO_ROOT/src-tauri/binaries/glyphio-engine-$t"
  done
else
  log "Building engine ($PROFILE_DIR)…"
  build
  SRC="$REPO_ROOT/espanso/target/$PROFILE_DIR/espanso"
fi

# 2. Copy it in with Tauri's sidecar naming, and next to the dev exe for raw `cargo run`.
DEST_BIN="$REPO_ROOT/src-tauri/binaries/glyphio-engine-$TRIPLE"
DEST_EXE="$REPO_ROOT/src-tauri/target/$PROFILE_DIR/glyphio-engine"

mkdir -p "$(dirname "$DEST_BIN")"
cp "$SRC" "$DEST_BIN"
chmod +x "$DEST_BIN" # cp preserves a pre-existing destination's mode — force executable
log "Copied → $DEST_BIN"
if [[ -d "$(dirname "$DEST_EXE")" ]]; then
  cp "$SRC" "$DEST_EXE"
  chmod +x "$DEST_EXE"
  log "Copied → $DEST_EXE"
fi

# 3. Sign with the stable dev identity (creates it on first run).
"$REPO_ROOT/scripts/dev-sign.sh"
