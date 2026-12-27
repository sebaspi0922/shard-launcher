#!/usr/bin/env python3
"""Lab only: walks the first run of the real app on the desktop of a machine, with real clicks and keys.

    wizard.py --app DIR --out DIR [--only NAME,…]

DIR of the app holds `shard-ui` (`Shard.app` on macOS). The launchers to import from are made up in the
home folder: on Linux give it a HOME of its own. Each check ends as «ok», «FAIL» or «NOT TRIED»."""

import argparse
import contextlib
import json
import os
import shutil
import subprocess
import sys
import time
import traceback
from pathlib import Path

import psutil
from PIL import Image

if sys.platform == "win32":
    import host_windows as host
elif sys.platform == "darwin":
    import host_macos as host
else:
    import host_linux as host

ROOT = Path(__file__).resolve().parents[2]
T = {l: json.loads((ROOT / f"ui/i18n/app_{l}.arb").read_text(encoding="utf-8")) for l in ("es", "en")}
MAC = sys.platform == "darwin"
rows = []
OUT = None


class NotTried(Exception):
    pass


def until(what, f, seconds=20.0, every=0.15):
    end = time.monotonic() + seconds
    while True:
        if value := f():
            return value
        if time.monotonic() > end:
            raise AssertionError(f"in {seconds:.0f} s: {what}")
        time.sleep(every)


def check(name, f):
    print(f"--- {name}", flush=True)
    try:
        state, detail = "ok", f() or ""
    except NotTried as e:
        state, detail = "NOT TRIED", str(e)
    except Exception as e:
        state, detail = "FAIL", f"{type(e).__name__}: {e}"
        traceback.print_exc()
        with contextlib.suppress(Exception):
            host.shot(OUT / ("fail-" + "".join(c if c.isalnum() else "-" for c in name.lower())[:70] + ".png"))
    print(f"{state}: {name}. {detail}", flush=True)
    rows.append((state, name, detail))
    return state == "ok"


# ---------------------------------------------------------------- made-up launchers

def data_home():
    if sys.platform == "win32":
        return Path(os.environ["APPDATA"])
    return Path.home() / ("Library/Application Support" if MAC else ".local/share")


def minecraft_dir():
    return data_home() / ("minecraft" if MAC else ".minecraft") if sys.platform != "linux" else Path.home() / ".minecraft"


ROXY = data_home() / ".roxy"
BROKEN = ROXY / "game/accounts/acc-a/instances/aventura-1700000600/saves/Costa/level.dat"


def put(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content if isinstance(content, bytes) else content.encode())


def clean_sources():
    for d in (ROXY, minecraft_dir()):
        if d.exists():
            if sys.platform != "win32":
                subprocess.run(["chmod", "-R", "u+rwX", str(d)], check=True)
            shutil.rmtree(d)


def sources(files=40):
    clean_sources()
    for i, (name, mc, loader) in enumerate([("Principal", "1.20.1", "fabric"), ("Aventura", "1.21.4", "vanilla")]):
        ident = f"{name.lower()}-1700000{i}00".replace("aventura-1700000100", "aventura-1700000600")
        d = ROXY / "game/accounts/acc-a/instances" / ident
        put(d / "instance.json", json.dumps({
            "id": ident, "name": name, "mcVersion": mc, "loaderType": loader,
            "loaderVersion": "0.15.0" if loader == "fabric" else None, "createdAt": 1700000000, "lastPlayed": 1700001000,
            "playtimeSeconds": 3600, "iconPath": None, "memoryMb": None, "jvmArgs": None, "resolutionWidth": None,
            "resolutionHeight": None, "devMode": False, "backupAutoEnabled": False, "backupIntervalHours": None,
            "backupMaxCount": None, "deletedAt": None}))
        put(d / "options.txt", "fov:70")
        put(d / f"saves/{'Costa' if i else 'Valle'}/level.dat", "level")
        for n in range(files):
            put(d / f"config/lab/{n // 200}/{n}.json", b"x" * 2048)
    m = minecraft_dir()
    put(m / "versions/1.21.4/1.21.4.json", '{"id":"1.21.4","type":"release"}')
    put(m / "versions/1.21.4/1.21.4.jar", b"j" * 100000)
    put(m / "saves/Mundo de prueba/level.dat", "x")
    put(m / "options.txt", "lang:es_es\n")
    put(m / "resourcepacks/prueba.zip", b"z" * 300000)


@contextlib.contextmanager
def unreadable(path):
    """A file of a world that nobody can read while this lasts."""
    if sys.platform == "win32":
        import ctypes
        from ctypes import wintypes as w
        k = ctypes.WinDLL("kernel32", use_last_error=True)
        k.CreateFileW.restype = w.HANDLE
        k.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.DWORD, w.HANDLE]
        k.CloseHandle.argtypes = [w.HANDLE]
        h = k.CreateFileW(str(path), 0x80000000, 0, None, 3, 0, None)
        assert h != w.HANDLE(-1).value, "the file could not be locked"
        try:
            yield
        finally:
            k.CloseHandle(h)
    else:
        path.chmod(0)
        try:
            yield
        finally:
            path.chmod(0o644)


# ---------------------------------------------------------------- the app

class App:
    def __init__(self, exe, name, lang, size=None, keep=False):
        self.name, self.lang, self.exe = name, lang, exe
        self.data = OUT / f"data-{name}"
        if not keep:
            shutil.rmtree(self.data, ignore_errors=True)
            self.data.mkdir(parents=True)
        self.log = OUT / f"{name}.log"
        env = {k: v for k, v in os.environ.items() if not k.startswith(("SHARD_", "SLINT_"))}
        env |= {"SHARD_LOG": "shard_ui=info,lcore=info", "NO_COLOR": "1"}
        with open(self.log, "ab") as f:
            self.pid = host.start(exe, ["--data-dir", str(self.data)], env, f)
        self.proc = psutil.Process(self.pid)
        until("the window", self.window, 60)
        time.sleep(1.5)
        host.front(self.pid)
        if size:
            host.resize(self.pid, *size)
            time.sleep(1.2)

    def t(self, key):
        return T[self.lang][key].replace("{app}", "Shard")

    def window(self):
        found = host.windows(self.pid)
        return max(found, key=lambda b: b[2] * b[3]) if found else None

    def alive(self):
        try:
            return self.proc.is_running() and self.proc.status() != psutil.STATUS_ZOMBIE
        except psutil.NoSuchProcess:
            return False

    def seen(self, text):
        return [b for _, n, b in host.nodes(self.pid) if n.strip() == text and b[2] > 0 and b[3] > 0]

    def says(self, text):
        return any(text in n for _, n, _ in host.nodes(self.pid))

    def box(self, text, near=None, seconds=20):
        boxes = until(f"«{text}» in the window", lambda: self.seen(text), seconds, 0.4)
        return min(boxes, key=near) if near else boxes[0]

    def press(self, text, last=False, seconds=20):
        """Clicks `text`; with `last`, the one closest to the bottom right corner (the actions)."""
        x, y, w, h = self.box(text, (lambda b: -(b[0] + b[1])) if last else None, seconds)
        host.click(x + w / 2, y + h / 2)
        time.sleep(0.9)

    def step(self, title, seconds=20):
        self.box(self.t(title), seconds=seconds)
        time.sleep(0.4)

    def picture(self, name):
        x, y, w, _ = self.window()
        host.move(x + w * 0.6, y + 40)
        time.sleep(1.0)
        whole = OUT / f"{name}.screen.png"
        host.shot(whole)
        with Image.open(whole) as im:
            s = host.SCALE
            x, y, w, h = self.window()
            im.convert("RGB").crop((max(round(x * s), 0), max(round(y * s), 0), min(round((x + w) * s), im.width),
                                    min(round((y + h) * s), im.height))).save(OUT / f"{name}.png")
        whole.unlink()

    def prefs(self):
        try:
            return json.loads((self.data / "ui.json").read_text(encoding="utf-8"))
        except FileNotFoundError:
            return {}

    def instances(self):
        return sorted(p.parent.name for p in (self.data / "instances").glob("*/instance.json"))

    def language(self):
        self.press({"es": "Español", "en": "English"}[self.lang])
        self.step("firstRunWelcomeTitle")

    def kill(self):
        with contextlib.suppress(psutil.NoSuchProcess):
            self.proc.kill()
        time.sleep(1)


def offline_account(app, name):
    app.press(app.t("firstRunUseOffline"))
    app.box(app.t("offlineBody"))
    app.picture(f"{app.name}-3b-offline")
    host.text(name)
    time.sleep(0.3)
    host.key("enter")
    until("the account in the list", lambda: app.seen(name), 15, 0.4)
    time.sleep(0.6)


# ---------------------------------------------------------------- the runs

def whole(exe, lang, size=None, tag=""):
    """The four steps, importing everything."""
    sources()
    app = App(exe, f"{lang}{tag}", lang, size)

    def welcome():
        app.language()
        app.picture(f"{app.name}-1-welcome")
        saved = until("the language saved", lambda: (app.data / "settings.json").exists()
                      and json.loads((app.data / "settings.json").read_text(encoding="utf-8")).get("language") == lang, 5)
        return f"window {app.window()[2:]}, language saved: {saved}"

    def imports():
        app.press(app.t("firstRunStart"), last=True)
        app.step("firstRunImportTitle")
        app.box("Principal")
        app.press(app.t("firstRunMinecraft"))
        time.sleep(1)
        app.picture(f"{app.name}-2-import")
        app.press(app.t("firstRunImportAction"), last=True)
        said = {"es": "3 instancias importadas", "en": "3 instances imported"}[lang]
        until("the import ends", lambda: app.seen(said), 60, 0.4)
        app.picture(f"{app.name}-2c-imported")
        assert len(app.instances()) == 3, app.instances()
        return ", ".join(app.instances())

    def account():
        app.press(app.t("next"), last=True)
        app.step("firstRunAccountTitle")
        app.picture(f"{app.name}-3-account")
        offline_account(app, "Prueba")
        app.picture(f"{app.name}-3c-account")

    def done():
        app.press(app.t("next"), last=True)
        app.step("firstRunDoneTitle")
        app.picture(f"{app.name}-4-done")
        app.press(app.t("firstRunGoHome"), last=True)
        time.sleep(1.5)
        app.picture(f"{app.name}-5-home")
        until("first run marked as done", lambda: app.prefs().get("first_run_done") is True, 5)
        assert not app.seen(app.t("firstRunSkip")), "the wizard is still there"

    label = f"{lang}{tag}"
    ok = check(f"{label}: welcome", welcome) and check(f"{label}: import", imports) \
        and check(f"{label}: account", account) and check(f"{label}: done", done)
    app.kill()
    return ok


def failing(exe, lang="es"):
    """A source that cannot be read, tried again when it can."""
    sources()
    app = App(exe, f"fail-{lang}", lang)

    def fails():
        app.language()
        app.press(app.t("firstRunStart"), last=True)
        app.step("firstRunImportTitle")
        app.press(app.t("firstRunImportAction"), last=True)
        app.box(app.t("retry"), seconds=60)
        app.picture(f"{app.name}-1-failed")
        return ", ".join(app.instances())

    def other_language():
        """The error follows the language (#733)."""
        app.press(app.t("back"))
        app.lang = {"es": "en", "en": "es"}[app.lang]
        app.language()
        app.press(app.t("firstRunStart"), last=True)
        app.step("firstRunImportTitle")
        app.box(app.t("retry"))
        app.picture(f"{app.name}-2-failed-other-language")

    def again():
        app.press(app.t("retry"), last=True)
        until("no error left", lambda: not app.seen(app.t("retry")), 60, 0.5)
        app.picture(f"{app.name}-3-retried")
        assert len(app.instances()) == 2, app.instances()
        return ", ".join(app.instances())

    with unreadable(BROKEN):
        ok = check("a source that fails says so", fails) and check("its error follows the language", other_language)
    if ok:
        check("trying again brings it whole", again)
    app.kill()


def skip(exe):
    sources()
    app = App(exe, "skip", "es")

    def it():
        app.language()
        app.press(app.t("firstRunSkip"))
        time.sleep(1)
        app.picture("skip-home")
        assert not app.seen(app.t("firstRunSkip"))
        until("done saved", lambda: app.prefs().get("first_run_done") is True, 5)
        assert app.instances() == []
    check("skipping goes to Home", it)

    def reopen():
        app.kill()
        b = App(exe, "skip", "es", keep=True)
        time.sleep(1)
        shown = b.seen(b.t("firstRunSkip"))
        b.kill()
        assert not shown, "the wizard is back"
    check("skipped, it does not come back", reopen)

    def double():
        a = App(exe, "skip-double", "es")
        a.language()
        before = a.window()
        x, y, w, h = a.box(a.t("firstRunSkip"))
        host.double_click(x + w / 2, y + h / 2)
        time.sleep(2)
        after = a.window()
        a.picture("skip-double-click")
        a.kill()
        assert after == before, f"the window changed: {before} → {after}"
    check("a double click on Skip only skips", double)


def cut(exe):
    """Closed halfway: on the account step and in the middle of a copy."""
    sources(files=6000)
    app = App(exe, "cut", "en")

    def middle():
        app.language()
        app.press(app.t("firstRunStart"), last=True)
        app.box("Principal")
        x, y, w, h = app.box(app.t("firstRunImportAction"), lambda b: -(b[0] + b[1]))
        host.click(x + w / 2, y + h / 2)
        until("the first one arrives", lambda: any((app.data / "instances").glob("*")), 20, 0.005)
        app.proc.suspend()  # so that it does not end while the picture is taken
        host.shot(OUT / "cut-1-copying.png")
        app.kill()
        return f"killed with {app.instances()}; done = {app.prefs().get('first_run_done')}"

    def back():
        nonlocal app
        app = App(exe, "cut", "en", keep=True)
        app.step("firstRunWelcomeTitle")
        app.press(app.t("firstRunStart"), last=True)
        app.box("Principal")
        time.sleep(1)
        app.picture("cut-2-back")
        if app.seen(app.t("firstRunNotNow")):
            app.press(app.t("firstRunImportAction"), last=True)
            # «Next» is there while it copies, only that it does nothing.
            until("the import ends", lambda: app.says("instances imported") or app.says("1 instance imported"), 90, 0.5)
        app.picture("cut-3-finished")
        assert len(app.instances()) == 2, app.instances()
        app.press(app.t("next"), last=True)
        app.step("firstRunAccountTitle")
        app.kill()

    def account():
        nonlocal app
        app = App(exe, "cut-account", "en")
        app.language()
        app.press(app.t("firstRunStart"), last=True)
        app.step("firstRunImportTitle")
        app.press(app.t("firstRunNotNow"), last=True)
        app.step("firstRunAccountTitle")
        offline_account(app, "Prueba")
        app.kill()
        app = App(exe, "cut-account", "en", keep=True)
        app.step("firstRunWelcomeTitle")
        app.press(app.t("firstRunSkip"))
        until("done saved", lambda: app.prefs().get("first_run_done") is True, 5)
        app.kill()
    if check("killed while it copies", middle) and check("it comes back and finishes, nothing twice", back):
        check("closed on the account step, it comes back", account)
    app.kill()


def keyboard(exe):
    """Only keys, from the language to Home."""
    clean_sources()
    put(minecraft_dir() / "versions/1.21.4/1.21.4.json", '{"id":"1.21.4","type":"release"}')
    put(minecraft_dir() / "saves/M/level.dat", "x")
    app = App(exe, "keys", "en")

    def it():
        x, y, w, _ = app.window()
        host.move(x + w * 0.6, y + 40)
        # Shift+Tab from nothing: the last one, which is Skip; before it, the action and the language.
        for n, keys in enumerate([("tab",)] * 5):
            host.key(*keys)
            time.sleep(0.3)
            app.picture(f"keys-{n + 1}")
        return "see the pictures"
    check("keyboard: Tab goes round", it)
    app.kill()


def repaint(exe, rounds=8, size=None):
    """Changes the language again and again: what is painted has to be the one chosen."""
    sources()
    app = App(exe, "repaint", "en", size)  # with a size, Shard changes its own scale

    def it():
        at = {l: app.box(n) for l, n in (("es", "Español"), ("en", "English"))}
        shots, bad = {}, []
        path = OUT / "repaint.screen.png"
        for i in range(rounds):
            for lang in ("en", "es"):
                x, y, w, h = at[lang]
                host.click(x + w / 2, y + h / 2)
                time.sleep(0.35 if i % 2 else 0.7)
                if i % 4 > 1:  # with somebody reading the elements, as a screen reader does
                    host.nodes(app.pid)
                host.shot(path)
                im = crop(path, app.window())
                # Without the languages, whose row under the pointer is lighter.
                im = im.crop((0, 0, im.width, im.height * 26 // 100))
                if lang not in shots:
                    shots[lang] = im
                elif im.tobytes() != shots[lang].tobytes():
                    bad.append(f"{i}{lang}")
                    whole = crop(path, app.window())
                    whole.save(OUT / f"repaint-bad-{i}-{lang}.png")
        path.unlink()
        for lang, im in shots.items():
            im.save(OUT / f"repaint-{lang}.png")
        # The title and the text under it, right of the drawing: a band that is always stale is the
        # same in every shot of its language, so it has to differ between both.
        for name, top, bottom in (("the title", 13, 18), ("the text", 18, 26)):
            es, en = (shots[k].crop((im.width * 45 // 100, shots[k].height * top // 26,
                                     im.width, shots[k].height * bottom // 26)) for k in ("es", "en"))
            assert es.tobytes() != en.tobytes(), f"{name} looks the same in both languages"
        assert not bad, f"{len(bad)} of {rounds * 2} are not repainted whole: {bad}"
        return f"{rounds * 2} changes"
    check("the language is repainted whole every time", it)
    app.kill()


def crop(path, box):
    with Image.open(path) as im:
        x, y, w, h = (round(v * host.SCALE) for v in box)
        return im.convert("RGB").crop((max(x, 0), max(y, 0), min(x + w, im.width), min(y + h, im.height)))


def macos(exe):
    sources()
    app = App(exe, "mac", "es")
    pid = app.pid
    overlap = lambda a, b: a[0] < b[0] + b[2] and b[0] < a[0] + a[2] and a[1] < b[1] + b[3] and b[1] < a[1] + a[3]  # noqa: E731

    def buttons():
        app.language()
        found = host.frame_buttons(pid)
        names = {"AXCloseButton", "AXMinimizeButton"}
        assert names <= set(found) and ("AXFullScreenButton" in found or "AXZoomButton" in found), found
        assert all(enabled for _, enabled in found.values()), found
        boxes = [b for b, _ in found.values()]
        for key in ("firstRunSkip", "firstRunWelcomeTitle", "firstRunStepWelcome"):
            for text in app.seen(app.t(key)):
                assert not any(overlap(b, text) for b in boxes), f"{key} {text} under {boxes}"
        x, y, w, h = app.window()
        rel = {n: (round(b[0] - x), round(b[1] - y), b[2], b[3]) for n, (b, _) in found.items()}
        app.picture("mac-1-buttons")
        return f"window {(w, h)}, buttons {rel}, skip at {round(app.seen(app.t('firstRunSkip'))[0][0] - x)}"
    if not check("macOS: the three buttons of the system, on nothing", buttons):
        app.kill()
        return
    normal = app.window()

    def wait_full(value):
        until(f"fullscreen = {value}", lambda: host.fullscreen(pid) is value, 12, 0.3)
        time.sleep(2)

    def green():
        b = host.frame_buttons(pid)
        x, y, w, h = b.get("AXFullScreenButton", b.get("AXZoomButton"))[0]
        host.click(x + w / 2, y + h / 2)
        wait_full(True)
        host.shot(OUT / "mac-2-fullscreen-green.png")
        size = app.window()
        sw, sh = host.setup()["screen"]
        assert size[2] >= sw - 1, f"{size} on a screen of {(sw, sh)}"
        host.move(sw / 2, 0)  # the title bar comes down
        time.sleep(1.5)
        host.shot(OUT / "mac-3-fullscreen-bar.png")
        b = host.frame_buttons(pid)
        x, y, w, h = b.get("AXFullScreenButton", b.get("AXZoomButton"))[0]
        host.click(x + w / 2, y + h / 2)
        wait_full(False)
        assert app.window() == normal, f"{normal} → {app.window()}"
        return f"fullscreen {size}, and back to {app.window()}"
    check("macOS: the green button goes in and out of fullscreen", green)

    def shortcut():
        host.front(pid)
        host.key("f", "ctrl", "cmd")
        wait_full(True)
        host.move(400, 400)
        time.sleep(1)
        host.shot(OUT / "mac-4-fullscreen-keys.png")
        size = app.window()
        host.key("f", "ctrl", "cmd")
        wait_full(False)
        app.picture("mac-5-back")
        assert app.window() == normal, f"{normal} → {app.window()}"
        return f"fullscreen {size}, and back to {app.window()}"
    check("macOS: Ctrl+Cmd+F goes in and out of fullscreen", shortcut)

    def moved():
        x, y, w, h = app.window()
        host.drag(x + w * 0.6, y + 20, x + w * 0.6 + 60, y + 20 + 25)
        a = app.window()
        assert a[2:] == (w, h) and abs(a[0] - x - 60) <= 6 and abs(a[1] - y - 25) <= 6, f"{(x, y, w, h)} → {a}"
        return f"{(x, y)} → {a[:2]}"
    check("macOS: dragging the top strip moves the window", moved)

    def resized():
        x, y, w, h = app.window()
        host.drag(x + w - 2, y + h - 2, x + w - 2 - 90, y + h - 2 - 30)
        a = app.window()
        assert abs(a[2] - (w - 90)) <= 8 and abs(a[3] - (h - 30)) <= 8, f"{(w, h)} → {a[2:]}"
        x, y, w, h = a
        host.drag(x + 1, y + h / 2, x + 1 - 40, y + h / 2)
        b = app.window()
        assert abs(b[2] - (w + 40)) <= 8, f"left edge: {a} → {b}"
        app.picture("mac-6-resized")
        host.drag(b[0] + b[2] - 2, b[1] + b[3] - 2, b[0] + 300, b[1] + 200)
        c = app.window()
        assert c[2] >= 950 and c[3] >= 590, f"below the minimum: {c}"
        app.picture("mac-7-minimum")
        return f"{normal[2:]} → {a[2:]} → {b[2:]}, and no smaller than {c[2:]}"
    check("macOS: the edges resize the window", resized)

    def zoomed():
        """A double click on the strip does what the system says: here, zoom and back."""
        x, y, w, h = before = app.window()
        host.double_click(x + w * 0.6, y + 20)
        time.sleep(1.5)
        big = app.window()
        host.double_click(big[0] + big[2] * 0.6, big[1] + 20)
        time.sleep(1.5)
        assert big != before and app.window() == before, f"{before} → {big} → {app.window()}"
        return f"{before} → {big} → {app.window()}"
    check("macOS: a double click on the strip zooms, and back", zoomed)

    def yellow():
        b, _ = host.frame_buttons(pid)["AXMinimizeButton"]
        host.click(b[0] + b[2] / 2, b[1] + b[3] / 2)
        until("minimized", lambda: host.minimized(pid), 6)
        time.sleep(1)
        assert not app.window()
        subprocess.run(["open", "-a", str(exe / "Shard.app")], check=True)
        until("the window comes back", app.window, 8)
        time.sleep(1.5)
        app.picture("mac-8-after-minimize")
    check("macOS: the yellow button minimizes, and the Dock brings it back", yellow)

    def home():
        host.front(pid)
        app.press(app.t("firstRunSkip"))
        time.sleep(1.5)
        boxes = [b for b, _ in host.frame_buttons(pid).values()]
        for text in ("Shard", app.t("navHome")):
            for t in app.seen(text):
                if t[2] < 300:
                    assert not any(overlap(b, t) for b in boxes), f"{text} {t} under {boxes}"
        app.picture("mac-9-home")
    check("macOS: on Home the buttons cover nothing", home)

    def hidden_from_fullscreen():
        """Kept in the background from fullscreen, it comes back whole."""
        host.key("f", "ctrl", "cmd")
        wait_full(True)
        host.move(host.setup()["screen"][0] / 2, 0)
        time.sleep(1.5)
        b, _ = host.frame_buttons(pid)["AXCloseButton"]
        host.click(b[0] + b[2] / 2, b[1] + b[3] / 2)
        app.box(app.t("closeDialogTitle"))
        app.press(app.t("closeDialogMinimize"))
        time.sleep(2.5)
        host.shot(OUT / "mac-12-hidden-from-fullscreen.png")
        assert not app.window(), "still there"
        with Image.open(OUT / "mac-12-hidden-from-fullscreen.png") as im:
            assert max(im.convert("L").resize((64, 36)).tobytes()) > 40, "an empty black Space stays"
        subprocess.run(["open", "-a", str(exe / "Shard.app")], check=True)
        until("the window comes back", app.window, 8)
        time.sleep(2.5)
        host.shot(OUT / "mac-13-back-from-hidden.png")
        full = host.fullscreen(pid)
        if full:
            host.key("f", "ctrl", "cmd")
            wait_full(False)
        app.picture("mac-14-window-again")
        return f"fullscreen when it comes back: {full}; then {app.window()}"
    check("macOS: in the background from fullscreen, and back", hidden_from_fullscreen)

    def red():
        host.key("f", "ctrl", "cmd")
        wait_full(True)
        host.shot(OUT / "mac-10-home-fullscreen.png")
        host.key("f", "ctrl", "cmd")
        wait_full(False)
        b, _ = host.frame_buttons(pid)["AXCloseButton"]
        host.click(b[0] + b[2] / 2, b[1] + b[3] / 2)
        app.box(app.t("closeDialogTitle"))
        app.picture("mac-11-close")
        app.press(app.t("closeDialogQuit"))
        until("Shard ends", lambda: not app.alive(), 15)
    check("macOS: the red button asks, and quits", red)
    app.kill()


def sample_home(exe):
    """Home with the sample data, for the picture of the pull request."""
    data = OUT / "data-sample"
    shutil.rmtree(data, ignore_errors=True)
    subprocess.run([str(exe / host.EXE), "--seed", str(data)], check=True, timeout=60)
    app = App(exe, "sample", "es", (1024, 640), keep=True)

    def it():
        app.box(app.t("homeRecent"))
        time.sleep(2)
        app.picture("sample-home")
    check("Home with the sample data", it)
    app.kill()


def main():
    global OUT
    p = argparse.ArgumentParser()
    p.add_argument("--app", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--only", default="")
    a = p.parse_args()
    OUT = a.out.resolve()
    OUT.mkdir(parents=True, exist_ok=True)
    exe = a.app.resolve()
    if not check("the desktop can be driven", lambda: str(host.setup())):
        return finish()
    runs = {"mac": lambda: macos(exe), "sample": lambda: sample_home(exe)} if MAC else {}
    runs |= {"es": lambda: whole(exe, "es"), "en": lambda: whole(exe, "en"),
             "small-es": lambda: whole(exe, "es", SMALL(), "-small"), "small-en": lambda: whole(exe, "en", SMALL(), "-small"),
             "fail": lambda: failing(exe), "skip": lambda: skip(exe), "cut": lambda: cut(exe),
             "keys": lambda: keyboard(exe), "repaint": lambda: repaint(exe),
             "repaint-big": lambda: repaint(exe, size=(1300, 820))}
    for name, run in runs.items():
        if not a.only or name in a.only.split(","):
            try:
                run()
            except Exception as e:
                traceback.print_exc()
                rows.append(("FAIL", f"the run {name} stopped", f"{type(e).__name__}: {e}"))
                with contextlib.suppress(Exception):
                    host.shot(OUT / f"fail-run-{name}.png")
                subprocess.run(["taskkill", "/f", "/im", "shard-ui.exe"] if sys.platform == "win32"
                               else ["pkill", "-9", "-f", f"shard-ui .*{OUT}"], check=False)
    return finish()


def SMALL():
    """The smallest window, 960 x 600; on a smaller screen Shard already opens as big as it."""
    if sys.platform == "linux" and int(host.setup()["screen"].split()[0]) < 960:
        return None
    return 960, 600


def finish():
    cell = lambda s: str(s).replace("|", "/").replace("\n", " ")  # noqa: E731
    text = "\n".join([f"## First run · {sys.platform}", "", "| | What was tried | Detail |", "|---|---|---|"]
                     + [f"| {s} | {cell(n)} | {cell(d)} |" for s, n, d in rows]) + "\n"
    (OUT / "result.md").write_text(text, encoding="utf-8")
    print(text)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as f:
            f.write(text)
    return 0 if rows and all(s == "ok" for s, _, _ in rows) else 1


if __name__ == "__main__":
    sys.exit(main())
