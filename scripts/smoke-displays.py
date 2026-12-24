#!/usr/bin/env python3
"""Check a built Glyphio on Windows with two displays at different scales.

    smoke-displays.py <portable Glyphio folder>

Needs two displays and Pillow. Puts the second display left of the main one (so its coordinates
are negative) at 150 %, shows a window of known colours there, and compares what each capture
mode saves with the pixels that window put on screen. It moves the pointer and presses keys, so
leave the machine alone meanwhile.
"""

import ctypes
import json
import pathlib
import sqlite3
import subprocess
import sys
import time
from ctypes import wintypes as w

from PIL import Image

user32, shcore, dwm = ctypes.windll.user32, ctypes.windll.shcore, ctypes.windll.dwmapi
user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))  # pixels everywhere, never scaled ones

# Four colours in a borderless window of exact pixels: X Y W H on the command line.
PATTERN = """
import ctypes, sys, tkinter
ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
x, y, w, h, title = *map(int, sys.argv[1:5]), sys.argv[5]
root = tkinter.Tk()
root.title(title)
root.geometry(f"{w}x{h}+{x}+{y}")
if title == "Pattern":
    root.overrideredirect(True)
root.attributes("-topmost", True)
c = tkinter.Canvas(root, highlightthickness=0, bg="#102030")
c.pack(fill="both", expand=True)
for i, colour in enumerate(("#c81e1e", "#1ec81e", "#1e1ec8", "#c8c81e")):
    c.create_rectangle(i % 2 * w // 2, i // 2 * h // 2, (i % 2 + 1) * w // 2, (i // 2 + 1) * h // 2, fill=colour, width=0)
root.after(300, root.focus_force)
root.mainloop()
"""
COLOURS = [(200, 30, 30), (30, 200, 30), (30, 30, 200), (200, 200, 30)]
WINDOW = 800, 600


class MonitorInfo(ctypes.Structure):
    _fields_ = [("size", w.DWORD), ("rect", w.RECT), ("work", w.RECT), ("flags", w.DWORD), ("device", w.WCHAR * 32)]


class DevMode(ctypes.Structure):
    _fields_ = [
        ("name", w.WCHAR * 32), ("spec", w.WORD), ("driver", w.WORD), ("size", w.WORD), ("extra", w.WORD),
        ("fields", w.DWORD), ("x", w.LONG), ("y", w.LONG), ("orientation", w.DWORD), ("fixed", w.DWORD),
        ("color", w.SHORT), ("duplex", w.SHORT), ("yres", w.SHORT), ("tt", w.SHORT), ("collate", w.SHORT),
        ("form", w.WCHAR * 32), ("logpixels", w.WORD), ("bits", w.DWORD), ("width", w.DWORD), ("height", w.DWORD),
        ("rest", w.DWORD * 10),
    ]


class Header(ctypes.Structure):
    _fields_ = [("type", ctypes.c_int32), ("size", w.UINT), ("low", w.DWORD), ("high", w.LONG), ("id", w.UINT)]


class DpiGet(ctypes.Structure):
    _fields_ = [("header", Header), ("least", ctypes.c_int32), ("now", ctypes.c_int32), ("most", ctypes.c_int32)]


class DpiSet(ctypes.Structure):
    _fields_ = [("header", Header), ("to", ctypes.c_int32)]


class SourceName(ctypes.Structure):
    _fields_ = [("header", Header), ("name", w.WCHAR * 32)]


def displays():
    """(device, (left, top, right, bottom), dpi, is main), the main one first."""
    found = []

    @ctypes.WINFUNCTYPE(w.BOOL, w.HMONITOR, w.HDC, ctypes.POINTER(w.RECT), w.LPARAM)
    def each(monitor, *_):
        info = MonitorInfo(size=ctypes.sizeof(MonitorInfo))
        user32.GetMonitorInfoW(monitor, ctypes.byref(info))
        x, y = w.UINT(), w.UINT()
        shcore.GetDpiForMonitor(monitor, 0, ctypes.byref(x), ctypes.byref(y))
        r = info.rect
        found.append((info.device, (r.left, r.top, r.right, r.bottom), x.value, bool(info.flags & 1)))
        return True

    user32.EnumDisplayMonitors(None, None, each, 0)
    return sorted(found, key=lambda d: not d[3])


def place(device, x, y, width, height):
    mode = DevMode(size=ctypes.sizeof(DevMode), fields=0x20 | 0x80000 | 0x100000, x=x, y=y, width=width, height=height)
    mode.size = ctypes.sizeof(DevMode)
    result = user32.ChangeDisplaySettingsExW(device, ctypes.byref(mode), None, 1, None)
    print(f"placing {device} at {x},{y} {width}x{height}: {result}")


def scale(device, percent):
    """Set one display's scale the way Settings does."""
    steps = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500]
    paths, modes = w.UINT(), w.UINT()
    user32.GetDisplayConfigBufferSizes(2, ctypes.byref(paths), ctypes.byref(modes))
    path, mode = (ctypes.c_ubyte * (72 * paths.value))(), (ctypes.c_ubyte * (64 * modes.value))()
    user32.QueryDisplayConfig(2, ctypes.byref(paths), path, ctypes.byref(modes), mode, None)
    for i in range(paths.value):
        low, high, source = (int.from_bytes(bytes(path[i * 72 + o : i * 72 + o + 4]), "little") for o in (0, 4, 8))
        high -= (high >> 31) << 32
        name = SourceName(Header(1, ctypes.sizeof(SourceName), low, high, source))
        user32.DisplayConfigGetDeviceInfo(ctypes.byref(name))
        if name.name != device:
            continue
        got = DpiGet(Header(-3, ctypes.sizeof(DpiGet), low, high, source))
        user32.DisplayConfigGetDeviceInfo(ctypes.byref(got))
        want = steps.index(percent) + got.least  # steps are counted from the recommended one
        to = DpiSet(Header(-4, ctypes.sizeof(DpiSet), low, high, source), want)
        print(f"scaling {device} to {percent} % (steps {got.least}..{got.most}, now {got.now}):", user32.DisplayConfigSetDeviceInfo(ctypes.byref(to)))


def until(what, check, seconds=20):
    deadline = time.time() + seconds
    while True:
        value = check()
        if value:
            return value
        if time.time() > deadline:
            raise SystemExit(f"FAILED: {what} (waited {seconds}s)")
        time.sleep(0.2)


def titled(title):
    hwnds = []

    @ctypes.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    def each(hwnd, _):
        text = ctypes.create_unicode_buffer(200)
        user32.GetWindowTextW(hwnd, text, 200)
        if text.value == title and user32.IsWindowVisible(hwnd):
            hwnds.append(hwnd)
        return True

    user32.EnumWindows(each, 0)
    return hwnds


def frame(hwnd):
    """The window as seen, without the invisible resize border."""
    r = w.RECT()
    dwm.DwmGetWindowAttribute(w.HWND(hwnd), 9, ctypes.byref(r), ctypes.sizeof(r))
    return r.left, r.top, r.right, r.bottom


def move(x, y):
    user32.SetCursorPos(x, y)
    user32.mouse_event(1, 1, 0, 0, 0)
    user32.mouse_event(1, ctypes.c_uint32(-1), 0, 0, 0)
    user32.SetCursorPos(x, y)
    time.sleep(0.15)


def drag(a, b):
    move(*a)
    user32.mouse_event(2, 0, 0, 0, 0)
    for i in range(1, 9):
        move(a[0] + (b[0] - a[0]) * i // 8, a[1] + (b[1] - a[1]) * i // 8)
    user32.mouse_event(4, 0, 0, 0, 0)


def main():
    folder = pathlib.Path(sys.argv[1]).resolve()
    exe, data = folder / "glyphio.exe", folder / "Glyphio Data"
    found = displays()
    print("displays:", found)
    if len(found) != 2:
        raise SystemExit(f"FAILED: this needs two displays, not {len(found)}")
    place(found[1][0], -1920, 120, 1920, 1080)
    time.sleep(3)
    scale(found[1][0], 150)
    time.sleep(3)
    main_display, second = displays()
    print("now:", main_display, second)
    if second[2] == main_display[2] or second[1][0] >= 0:
        raise SystemExit("FAILED: the second display is not on the left at its own scale")
    left, top, right, bottom = second[1]

    (data / "settings.json").write_text(json.dumps({"onboardingCompleted": True, "clipboardHistory": False}))
    app = subprocess.Popen([exe, "--at-login"])
    x, y, (width, height) = left + 200, top + 150, WINDOW
    pattern = [subprocess.Popen([sys.executable, "-c", PATTERN, *map(str, (x, y, width, height)), "Pattern"])]
    faults, seen = [], 0

    def shot(mode, act=None):
        nonlocal seen
        subprocess.run([exe, "--capture", mode, "--silent"], check=True, timeout=30)
        if act:
            until("the picker opens", lambda: titled("Glyphio: choose what to capture"))
            time.sleep(1)
            act()

        def taken():
            try:
                with sqlite3.connect(f"file:{(data / 'history' / 'history.db').as_posix()}?mode=ro", uri=True) as c:
                    rows = c.execute("SELECT full_path FROM captures ORDER BY rowid").fetchall()
            except sqlite3.Error:
                return None
            return rows if len(rows) > seen else None

        rows = until(f"{mode} lands in History", taken)
        seen = len(rows)
        time.sleep(0.5)
        return Image.open(rows[-1][0]).convert("RGB")

    def expect(what, image, size, origin):
        """`origin`: where the pattern's corner should be in the image."""
        wrong = [] if image.size == size else [f"it is {image.size}, not {size}"]
        for i, colour in enumerate(COLOURS):
            for dx, dy in ((2, 2), (width // 2 - 3, height // 2 - 3)):
                at = origin[0] + i % 2 * width // 2 + dx, origin[1] + i // 2 * height // 2 + dy
                if not (0 <= at[0] < image.size[0] and 0 <= at[1] < image.size[1]):
                    continue
                got = image.getpixel(at)
                if max(abs(g - c) for g, c in zip(got, colour)) > 2:
                    wrong.append(f"{at} is {got}, not {colour}")
        print(("FAILED: " if wrong else "ok: ") + what, "; ".join(wrong), flush=True)
        if wrong:
            faults.append(what)
            image.save(f"displays-{len(faults)}.png")

    try:
        until("the app starts", lambda: (data / "snippets.db").exists())
        until("the pattern shows", lambda: titled("Pattern"))
        time.sleep(6)
        move(x + 50, y + 50)
        expect("visible screen, pointer on the second display", shot("visible"), (right - left, bottom - top), (x - left, y - top))
        # Both ends of a drag are part of the region, hence the odd sizes.
        a, b = (x + 100, y + 80), (x + 700, y + 520)
        expect("region on the second display", shot("snip", lambda: drag(a, b)), (601, 441), (-100, -80))
        a, b = (-300, top + 100), (260, top + 500)
        move(50, 400)
        image = shot("snip", lambda: drag(a, b))
        print(("ok: " if image.size == (561, 401) else "FAILED: ") + f"region across both displays is {image.size}")
        if image.size != (561, 401):
            faults.append("region across both displays")
        expect("picked window on the second display", shot("fullWindow", lambda: drag((x + 300, y + 300), (x + 300, y + 300))), (width, height), (0, 0))

        # A framed window in front there: its picture is the frame Windows draws.
        pattern[0].kill()
        pattern.append(subprocess.Popen([sys.executable, "-c", PATTERN, *map(str, (x, y, width, height)), "Framed"]))
        hwnd = until("the framed window shows", lambda: titled("Framed"))[0]
        time.sleep(2)
        user32.SetForegroundWindow(w.HWND(hwnd))
        time.sleep(1)
        l, t, r, b = frame(hwnd)
        corner = w.POINT(0, 0)
        user32.ClientToScreen(w.HWND(hwnd), ctypes.byref(corner))
        expect("front window on the second display", shot("frontWindow"), (r - l, b - t), (corner.x - l, corner.y - t))

        subprocess.run([exe, "--capture", "scrolling"], check=True, timeout=30)
        until("the scrolling selection opens on both displays", lambda: len(titled("Select scrolling region")) == 2)
        time.sleep(1)
        covers = sorted(frame(h) for h in titled("Select scrolling region"))
        want = sorted(d[1] for d in displays())
        print(("ok: " if covers == want else "FAILED: ") + f"the scrolling selection covers {covers}, displays are {want}")
        if covers != want:
            faults.append("scrolling selection")
    finally:
        for p in pattern:
            p.kill()
        app.kill()
        for log in (data / "logs").glob("*.log"):
            print("\n".join(line for line in log.read_text("utf-8", "replace").splitlines() if "[engine]" not in line))
    if faults:
        raise SystemExit("FAILED: " + ", ".join(faults))
    print("all good")


main()
