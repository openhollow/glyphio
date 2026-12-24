#!/usr/bin/env bash
# Tests for check-signing-identity.sh; runs anywhere, no macOS tools needed.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
want='identifier "io.glyphio.app" and certificate leaf = H"aaaa"'
printf '# comment\n%s\n' "$want" > "$T/record"
check() { bash check-signing-identity.sh "$1" "$T/record" >/dev/null 2>&1; }

check "$want" || { echo "the recorded certificate was refused"; exit 1; }
printf 'Executable=/x\ndesignated => %s\n' "$want" | bash check-signing-identity.sh - "$T/record" >/dev/null \
  || { echo "codesign output was not understood"; exit 1; }
! check "${want/aaaa/bbbb}" || { echo "another certificate was accepted"; exit 1; }
! check '# designated => cdhash H"12"' || { echo "an ad-hoc signature was accepted"; exit 1; }
printf '# nothing yet\n' > "$T/record"
! check "$want" || { echo "an empty record was accepted"; exit 1; }
echo "check-signing-identity: ok"
