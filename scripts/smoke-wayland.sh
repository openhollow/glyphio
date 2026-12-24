#!/usr/bin/env bash
#
# smoke-wayland.sh <Glyphio .deb> — install the package and expand typed triggers in a Wayland app.
#
# Follows the setup in docs/INSTALL.md: the package's udev rule plus the `input` group. The keys
# come from a virtual keyboard and go through a real compositor (sway, without a screen). Before
# the group is there, Glyphio must say so instead of starting an engine that crashes.
#
# Changes the system (installs packages, writes to the user's Glyphio data): for a throwaway
# machine such as a CI runner. It needs sudo without a password.
set -euo pipefail

DEB=$(realpath "${1:?usage: smoke-wayland.sh <Glyphio .deb>}")
WORK=$(mktemp -d)
LOG="$HOME/.local/state/Glyphio/glyphio.log"
DATA="$HOME/.local/share/Glyphio"
fail() { echo "FAILED: $*"; echo "--- box"; cat "$WORK/typed" 2>/dev/null; echo "--- log"; tail -60 "$LOG" 2>/dev/null; exit 1; }
until_ok() { # <seconds> <what> <command...>
  local end=$((SECONDS + $1)) what=$2; shift 2
  until "$@"; do [ $SECONDS -lt $end ] || fail "$what"; sleep 0.5; done
  echo "ok: $what"
}

sudo modprobe uinput
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends "$DEB" sway seatd wl-clipboard python3-evdev python3-gi gir1.2-gtk-3.0 >/dev/null
[ "$(stat -c %G:%a /dev/uinput)" = input:660 ] || fail "the package gives /dev/uinput to the input group ($(stat -c %G:%a /dev/uinput))"
echo "ok: the package gives /dev/uinput to the input group"

cat > "$WORK/keyboard.py" <<'P'
import sys, time
from evdev import UInput, ecodes as e
board = UInput({e.EV_KEY: list(range(1, 120))}, name="Glyphio test keyboard")
print("ready", flush=True)
for line in iter(sys.stdin.readline, ""):
    for ch in line.rstrip("\n"):
        code = {":": e.KEY_SEMICOLON, " ": e.KEY_SPACE}.get(ch) or getattr(e, "KEY_" + ch.upper())
        strokes = [(code, 1), (code, 0)]
        if ch == ":":
            strokes = [(e.KEY_LEFTSHIFT, 1), *strokes, (e.KEY_LEFTSHIFT, 0)]
        for key, down in strokes:
            board.write(e.EV_KEY, key, down)
            board.syn()
            time.sleep(0.03)
P
cat > "$WORK/box.py" <<'P'
import sys, gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gtk
window, view = Gtk.Window(title="Glyphio smoke test"), Gtk.TextView()
window.add(view)
text = view.get_buffer()
keep = lambda *_: open(sys.argv[1], "w").write(text.get_text(*text.get_bounds(), True))
text.connect("changed", keep)
window.show_all()
keep()
Gtk.main()
P
# The keyboard must exist before the compositor and the engine look for one.
mkfifo "$WORK/keys"
sudo /usr/bin/python3 "$WORK/keyboard.py" < "$WORK/keys" > "$WORK/keyboard.log" 2>&1 &
exec 3> "$WORK/keys"
until_ok 10 "a virtual keyboard" grep -q ready "$WORK/keyboard.log"
sudo seatd -g "$(id -gn)" > "$WORK/seatd.log" 2>&1 &
sleep 1

export XDG_RUNTIME_DIR="$WORK/run" XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=sway
mkdir -m 700 "$XDG_RUNTIME_DIR"
echo "exec env GDK_BACKEND=wayland /usr/bin/python3 $WORK/box.py $WORK/typed > $WORK/box.log 2>&1" > "$WORK/sway.conf"
LIBSEAT_BACKEND=seatd WLR_BACKENDS=headless,libinput WLR_RENDERER=pixman sway -c "$WORK/sway.conf" > "$WORK/sway.log" 2>&1 &
until_ok 20 "a text box opens" test -f "$WORK/typed"
WAYLAND_DISPLAY=$(basename "$(find "$XDG_RUNTIME_DIR" -name 'wayland-?')")
export WAYLAND_DISPLAY
export GDK_BACKEND=wayland
box_has() { grep -qF "$1" "$WORK/typed"; }
sleep 2
# A new keyboard's first key can get lost.
echo " " >&3
sleep 1
echo "hello " >&3
until_ok 10 "typing reaches the text box" box_has hello

if ! id -nG | grep -qw input; then
  glyphio --at-login > "$WORK/first.log" 2>&1 &
  until_ok 30 "without the group, Glyphio says what is missing" grep -qs "not started: On Wayland" "$LOG"
  pkill -x glyphio
  sleep 1
  pgrep -f glyphio-engine && fail "an engine was started anyway"
fi

/usr/bin/python3 - "$DATA/snippets.db" <<'P'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as c:
    for n, (trigger, text) in enumerate([(":gshort", "Glyphio typed this"), (":glong", "A longer text " * 12 + "end of it")]):
        c.execute(
            "INSERT INTO snippets (id, trigger, replacement, updated_at) VALUES (?, ?, ?, ?)",
            (f"00000000-0000-4000-8000-00000000000{n}", trigger, text, "2026-01-01T00:00:00Z"),
        )
P
sudo usermod -aG input "$USER"
# `sg` gives this one process what the person gets at the next start of the computer.
sg input -c "glyphio --at-login" > "$WORK/second.log" 2>&1 &
engine_up() { pgrep -f "glyphio-engine-wayland worker" > /dev/null; }
until_ok 30 "with the group, the engine starts" engine_up
sleep 6
echo ":gshort" >&3
until_ok 15 "a typed trigger expands" box_has "hello Glyphio typed this"
echo " :glong" >&3
until_ok 15 "a long one expands" box_has "end of it"
pkill -x glyphio || true
echo "all good"
