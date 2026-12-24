#!/usr/bin/env python3
"""Drive a built Glyphio the way a person would, on Windows or on Linux under X11.

    smoke.py <portable Glyphio folder>

Uses a portable folder (its data sits beside the app), so no installed copy or profile is
touched. Checks, in order: the app starts with its engine; a typed trigger expands in another
app; a capture of the screen lands in History; and the engine does not outlive the app, even one
that is killed (Windows) or told to end by a signal (Linux). It types on the real keyboard
queue, so leave the machine alone meanwhile.
"""

import json
import os
import pathlib
import sqlite3
import subprocess
import sys
import tempfile
import time

WINDOWS = sys.platform == "win32"
TRIGGER, TEXT = ":gsmoke", "Glyphio typed this"

# A window with one text box, whose contents it keeps in a file.
SINK = """
import sys, tkinter
root = tkinter.Tk()
root.title("Glyphio smoke test")
root.geometry("600x200+100+100")
root.attributes("-topmost", True)
box = tkinter.Text(root)
box.pack()
def keep():
    root.lift()
    if root.focus_get() is None:
        box.focus_force()
    open(sys.argv[1], "w", encoding="utf-8").write(box.get("1.0", "end"))
    root.after(100, keep)
box.focus_force()
keep()
root.mainloop()
"""


def until(what, check, seconds=30):
    deadline = time.time() + seconds
    while True:
        value = check()
        if value:
            print(f"ok: {what}", flush=True)
            return value
        if time.time() > deadline:
            raise SystemExit(f"FAILED: {what} (waited {seconds}s)")
        time.sleep(0.25)


def engines(folder):
    """Pids of the engine processes started from `folder`."""
    if WINDOWS:
        query = "Get-CimInstance Win32_Process -Filter \"Name='glyphio-engine.exe'\" | % { \"$($_.ProcessId)|$($_.ExecutablePath)\" }"
        out = subprocess.run(["powershell", "-NoProfile", "-Command", query], capture_output=True, text=True).stdout
        rows = [line.split("|", 1) for line in out.splitlines() if "|" in line]
        return [int(pid) for pid, path in rows if path.lower().startswith(str(folder).lower())]
    found = []
    for link in pathlib.Path("/proc").glob("[0-9]*/exe"):
        try:
            if os.readlink(link).startswith(f"{folder}/glyphio-engine"):
                found.append(int(link.parent.name))
        except OSError:
            pass
    return found


def report(data):
    """What there is to go on after a failure."""
    for log in (data / "logs").glob("*.log"):
        print(f"--- {log.name}\n" + "\n".join(log.read_text("utf-8", "replace").splitlines()[-80:]))
    if WINDOWS:
        for title, query in (
            ("processes", "Get-CimInstance Win32_Process -Filter \"Name like 'glyphio%'\" | Format-List ProcessId,ParentProcessId,CommandLine,ExecutablePath"),
            ("crashes", "Get-WinEvent -MaxEvents 5 -FilterHashtable @{LogName='Application'; ProviderName='Application Error','Windows Error Reporting'} | Format-List TimeCreated,Message"),
        ):
            done = subprocess.run(["powershell", "-NoProfile", "-Command", query], capture_output=True, text=True)
            print(f"--- {title}\n{done.stdout.strip()}\n{done.stderr.strip()}")


def type_keys(text):
    if not WINDOWS:
        subprocess.run(["xdotool", "type", "--delay", "60", text], check=True)
        return
    import ctypes

    user32 = ctypes.windll.user32
    for ch in text:
        scan = user32.VkKeyScanW(ord(ch))
        key, shift = scan & 0xFF, scan >> 8 & 1
        strokes = [(0x10, 0)] * shift + [(key, 0), (key, 2)] + [(0x10, 2)] * shift
        for vk, up in strokes:
            user32.keybd_event(vk, user32.MapVirtualKeyW(vk, 0), up, 0)
        time.sleep(0.06)


def rows(db, sql):
    try:
        with sqlite3.connect(f"file:{db.as_posix()}?mode=ro", uri=True) as c:
            return c.execute(sql).fetchall()
    except sqlite3.Error:
        return []


def main():
    folder = pathlib.Path(sys.argv[1]).resolve()
    exe = folder / ("glyphio.exe" if WINDOWS else "glyphio")
    data = folder / "Glyphio Data"
    if not data.is_dir():
        raise SystemExit(f"{folder} is not a portable copy: it has no `Glyphio Data`")
    if any(data.iterdir()):
        raise SystemExit("this portable copy has been used; unpack a fresh one")

    (data / "settings.json").write_text(json.dumps({"onboardingCompleted": True}))
    # The first run makes the stores; the trigger is added while the app is closed.
    first = subprocess.Popen([exe, "--at-login"])
    try:
        until("the app starts and makes its stores", lambda: rows(data / "snippets.db", "SELECT 1 FROM sqlite_master WHERE name='snippets'"))
        until("the engine starts", lambda: len(engines(folder)) >= 2)
    except SystemExit:
        report(data)
        raise
    finally:
        first.kill()
        first.wait()
    if WINDOWS:
        until("the engine ends with an app that was killed", lambda: not engines(folder), 10)
    with sqlite3.connect(data / "snippets.db") as c:
        c.execute(
            "INSERT INTO snippets (id, trigger, replacement, updated_at) VALUES (?, ?, ?, ?)",
            ("00000000-0000-4000-8000-000000000001", TRIGGER, TEXT, "2026-01-01T00:00:00Z"),
        )

    app = subprocess.Popen([exe, "--at-login"])
    sink = None
    try:
        config = data / "espanso"
        until("the trigger reaches the engine", lambda: any(TRIGGER in f.read_text("utf-8") for f in config.glob("match/**/*.yml")))
        if WINDOWS:
            # Off by default, so the engine ignores typing that comes from no keyboard: ours.
            default = config / "config" / "default.yml"
            default.write_text(default.read_text("utf-8") + "\nwin32_exclude_orphan_events: false\n", "utf-8")
        until("the engine is up", lambda: len(engines(folder)) >= 2)
        time.sleep(6)

        with tempfile.TemporaryDirectory() as tmp:
            typed = pathlib.Path(tmp) / "typed.txt"
            sink = subprocess.Popen([sys.executable, "-c", SINK, str(typed)])
            until("a text box opens", typed.exists)
            time.sleep(2)
            read = lambda: typed.read_text("utf-8").strip()
            type_keys("hi ")
            until("typing reaches the text box", lambda: read() == "hi", 10)
            type_keys(TRIGGER)
            try:
                until("a typed trigger expands", lambda: read() == f"hi {TEXT}", 15)
            except SystemExit:
                print(f"the box holds {read()!r}")
                raise
            sink.kill()
            sink.wait()

        subprocess.run([exe, "--capture", "visible", "--silent"], check=True, timeout=30)
        shots = until("a capture lands in History", lambda: rows(data / "history" / "history.db", "SELECT full_path, image_width_px, image_height_px FROM captures"))
        path, width, height = shots[0]
        size = pathlib.Path(path).stat().st_size
        print(f"captured {width}x{height}, {size} bytes")
        if min(width, height) < 100 or size < 1000:
            raise SystemExit("FAILED: the capture is empty")
        if not WINDOWS:
            app.terminate()
            until("the engine ends with an app told to end", lambda: app.poll() is not None and not engines(folder), 10)
    except BaseException:
        report(data)
        raise
    finally:
        if sink and sink.poll() is None:
            sink.kill()
        app.kill()
        app.wait()
        for pid in engines(folder):
            os.kill(pid, 9)
    print("all good")


main()
