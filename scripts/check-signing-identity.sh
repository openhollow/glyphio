#!/usr/bin/env bash
#
# check-signing-identity.sh — is this app signed by the certificate people already trust?
#
# macOS files Accessibility and Screen Recording grants under the app's designated requirement,
# which names the signing certificate. An update signed with another one (a dev keychain that
# was recreated, a different Mac) installs fine and then silently loses both permissions for
# everyone. release.sh runs this before it packages anything.
#
# Usage: check-signing-identity.sh "<designated requirement>" [record]
#        codesign -d -r- Glyphio.app 2>&1 | check-signing-identity.sh - [record]
#
# The record, packaging/macos-signing-requirement.txt, holds the requirement of the shipped app.
# Change it only on purpose (a Developer ID): everyone then grants both permissions once more.
set -euo pipefail

RECORD="${2:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/packaging/macos-signing-requirement.txt}"
ACTUAL="${1:?usage: check-signing-identity.sh <requirement|-> [record]}"
[[ "$ACTUAL" == "-" ]] && ACTUAL=$(cat)

requirement() { sed -n -e 's/^designated => //p' -e '/^identifier /p' | head -1; }
EXPECTED=$(grep -v '^#' "$RECORD" | requirement)
ACTUAL=$(printf '%s\n' "$ACTUAL" | requirement)

fail() { printf '\033[31m[signing]\033[0m %s\n' "$@" >&2; exit 1; }
[[ -n "$EXPECTED" ]] || fail "no requirement recorded in $RECORD"
[[ -n "$ACTUAL" ]] || fail "the app has no designated requirement: it is not signed with a certificate"
[[ "$ACTUAL" == "$EXPECTED" ]] || fail \
  "this build is signed with a different certificate from the released app." \
  "  released: $EXPECTED" \
  "  this one: $ACTUAL" \
  "Everyone who updates would lose their Accessibility and Screen Recording grants." \
  "Restore the original keychain, or change $RECORD if the switch is intended."
echo "[signing] signed with the recorded certificate"
