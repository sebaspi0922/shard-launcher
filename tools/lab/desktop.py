#!/usr/bin/env python3
"""Tries the published Shard on the desktop of a machine, with real clicks, and compares it with
the previous one. Windows and macOS (and Linux with X11, to try this script).

    desktop.py tour    --before DIR --after DIR --out DIR   every section, the same in both
    desktop.py tray    --before DIR --after DIR --out DIR   the icon, its menu, closing and quitting
    desktop.py measure --before DIR --after DIR --out DIR   startup, memory on Home and size

DIR holds what is published: `shard-ui` and `shard` (`Shard.app` on macOS). `tray` also needs a JDK
in JAVA_HOME. It works with sample data in OUT and never touches the data of the person.

Each check ends as «ok», «FAIL» or «NOT TRIED» (the machine does not allow it). It exits with 1
unless all are «ok», and `OUT/result.md` says what happened."""

import argparse
import hashlib
import json
import os
import shutil
import statistics
import subprocess
import sys
import time
import traceback
import zipfile
from pathlib import Path

import psutil
from PIL import Image, ImageChops, ImageStat

if sys.platform == "win32":
    import host_windows as host
elif sys.platform == "darwin":
    import host_macos as host
else:
    import host_linux as host

HERE = Path(__file__).resolve().parent
TEXTS = json.loads((HERE.parents[1] / "ui/i18n/app_es.arb").read_text(encoding="utf-8"))
MANIFEST = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"
LAST = "Survival con amigos"  # the last instance of the sample data
MC, FABRIC = "1.21.4", "fabric-loader-0.16.10-1.21.4"


class NotTried(Exception):
    """The machine does not allow it: it proves nothing about Shard."""


def now():
    """Microseconds since 1970, by the clock of the stamps of Shard. On Windows `time` lags up to
    16 ms behind it."""
    if sys.platform != "win32":
        return time.time_ns() // 1000
    import ctypes

    ticks = ctypes.c_uint64()  # of 100 ns, since 1601
    ctypes.windll.kernel32.GetSystemTimePreciseAsFileTime(ctypes.byref(ticks))
    return ticks.value // 10 - 11_644_473_600_000_000


class Report:
    def __init__(self, out):
        self.out, self.rows, self.text = out, [], []

    def check(self, name, f, ends=False):
        """With `ends`, whatever `f` leaves open is closed, once there is a picture of what failed."""
        print(f"--- {name}", flush=True)
        before = len(App.opened)
        try:
            state, detail = "ok", f() or ""
        except NotTried as e:
            state, detail = "NOT TRIED", str(e)
        except Exception as e:
            state, detail = "FAIL", f"{type(e).__name__}: {e}"
            traceback.print_exc()
            self.evidence(name)
        if ends:
            for app in App.opened[before:]:
                app.kill()
        print(f"{state}: {name}. {detail}", flush=True)
        self.rows.append((state, name, detail))
        return state == "ok"

    def evidence(self, name):
        """The whole screen and the list of windows, to see what was there."""
        base = self.out / ("fail-" + "".join(c if c.isalnum() else "-" for c in name.lower())[:60])
        try:
            host.shot(base.with_suffix(".png"))
            base.with_suffix(".txt").write_text("\n".join(host.describe()), encoding="utf-8")
        except Exception:
            traceback.print_exc()

    def finish(self, title):
        cell = lambda s: str(s).replace("|", "/").replace("\n", " ")  # noqa: E731
        lines = [f"## {title}", "", "| | What was tried | Detail |", "|---|---|---|"]
        lines += [f"| {s} | {cell(n)} | {cell(d)} |" for s, n, d in self.rows] + [""] + self.text
        text = "\n".join(lines) + "\n"
        (self.out / "result.md").write_text(text, encoding="utf-8")
        print(text)
        if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
            with open(summary, "a", encoding="utf-8") as f:
                f.write(text)
        return 0 if self.rows and all(s == "ok" for s, _, _ in self.rows) else 1


def until(what, f, seconds=20.0, every=0.1):
    """The first true value of `f`, or an error that says `what` did not come."""
    end = time.monotonic() + seconds
    while True:
        if value := f():
            return value
        if time.monotonic() > end:
            raise AssertionError(f"in {seconds:.0f} s: {what}")
        time.sleep(every)


def sha1(data):
    return hashlib.sha1(data).hexdigest()


# ---------------------------------------------------------------- sample data


def tool(folder, name):
    exe = folder / host.EXE
    return exe.with_name(name + exe.suffix)


def seed(folder, data):
    """The sample instances, in Spanish, with «to the tray» when closing."""
    subprocess.run([str(folder / host.EXE), "--seed", str(data)], check=True, timeout=60)
    return data


def installed_game(folder, data):
    """Leaves the last instance ready to play without network: an account without Microsoft and,
    instead of Minecraft, a program of ours that the real Java opens."""
    java_home = Path(os.environ["JAVA_HOME"])
    suffix = ".exe" if sys.platform == "win32" else ""
    java = java_home / "bin" / f"java{suffix}"
    work = data / "lab"
    work.mkdir()
    subprocess.run([str(java), "-m", "jdk.compiler/com.sun.tools.javac.Main",
                    "-d", str(work), str(HERE / "game/Main.java")], check=True)
    jar = work / "game.jar"
    with zipfile.ZipFile(jar, "w") as z:
        z.write(work / "Main.class", "Main.class")
    subprocess.run([str(tool(folder, "shard")), "--data-dir", str(data), "account", "add-offline", "Prueba"],
                   check=True, timeout=60, stdout=subprocess.DEVNULL)

    def write(path, content):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)

    client, index = jar.read_bytes(), b'{"objects":{}}'
    vanilla = json.dumps({
        "id": MC, "mainClass": "Main", "type": "release",
        "minecraftArguments": "--username ${auth_player_name}",
        "downloads": {"client": {"url": "https://lab.invalid/c.jar", "sha1": sha1(client), "size": len(client)}},
        "assetIndex": {"id": "lab", "url": "https://lab.invalid/lab.json", "sha1": sha1(index), "size": len(index)},
        "libraries": [],
    }).encode()
    versions = data / "versions"
    write(versions / MC / f"{MC}.json", vanilla)
    write(versions / MC / f"{MC}.jar", client)
    write(versions / FABRIC / f"{FABRIC}.json", json.dumps({"id": FABRIC, "inheritsFrom": MC}).encode())
    write(data / "assets/indexes/lab.json", index)
    manifest = {"latest": {"release": MC, "snapshot": MC},
                "versions": [{"id": MC, "type": "release", "url": "https://lab.invalid/v.json", "sha1": sha1(vanilla)}]}
    entry = {"url": MANIFEST, "etag": None, "last_modified": None, "fetched_at": int(time.time()),
             "body": json.dumps(manifest)}
    name = hashlib.sha256(MANIFEST.encode()).hexdigest()[:32]
    write(data / "cache/http" / f"{name}.json", json.dumps(entry).encode())

    path = data / "instances/survival-amigos/instance.json"
    instance = json.loads(path.read_text(encoding="utf-8"))
    instance["game"]["loader_version"] = "0.16.10"
    instance["java"] = {**(instance.get("java") or {}), "path": str(java)}
    path.write_text(json.dumps(instance), encoding="utf-8")


# ---------------------------------------------------------------- the app


class App:
    opened = []

    def __init__(self, folder, data, log, *args, direct=False, **env):
        env = {k: v for k, v in os.environ.items() if not k.startswith(("SHARD_", "SLINT_"))} | {
            "SHARD_TIMING": "1", "SHARD_LOG": "shard_ui=info,lcore=info", "NO_COLOR": "1"} | env
        self.log, self.data = Path(log), data
        with open(self.log, "wb") as f:
            self.started = now()
            self.pid = host.start(folder, ["--data-dir", str(data), *args], env, f, direct=direct)
        self.opened.append(self)
        self.proc = psutil.Process(self.pid)

    def alive(self):
        try:
            return self.proc.is_running() and self.proc.status() != psutil.STATUS_ZOMBIE
        except psutil.NoSuchProcess:
            return False

    def stamp(self, tag):
        """When (µs) it wrote the stamp that starts like this, or None."""
        for line in self.log.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.startswith(tag) and "unix_us=" in line:
                return int(line.split("unix_us=")[1].split()[0])
        return None

    def window(self):
        found = host.windows(self.pid)
        return max(found, key=lambda b: b[2] * b[3]) if found else None

    def ready(self):
        until("Home with its instances", lambda: self.stamp("SHARD_READY") and self.window(), 60)
        time.sleep(2.5)  # its pictures come a moment later
        return self

    def hidden(self):
        until("the window is hidden", lambda: not self.window(), 10)
        time.sleep(0.5)
        assert not self.window(), "the window came back by itself"
        assert self.alive(), "Shard ended instead of hiding"

    def icon(self):
        """Its only icon in the tray."""
        until("the icon is in the tray", lambda: host.tray(self.pid), 15)
        time.sleep(0.5)
        icons = host.tray(self.pid)
        assert len(icons) == 1, f"{len(icons)} icons in the tray"
        return icons[0]

    def find(self, text, seconds=15, near=None):
        """The middle of the element that says `text`; of several, the one that `near` likes most."""
        def look():
            return [box for _, name, box in host.nodes(self.pid) if name.strip() == text and box[2] > 0 and box[3] > 0]
        boxes = until(f"«{text}» in the window", look, seconds, 0.4)
        x, y, w, h = min(boxes, key=near) if near else boxes[0]
        return x + w / 2, y + h / 2

    def close_button(self):
        x, y, w, _ = self.window()
        return self.find(TEXTS["windowClose"], near=lambda b: abs(b[0] + b[2] - x - w) + abs(b[1] - y))

    def picture(self, path):
        box = self.window()
        whole = path.with_suffix(".screen.png")
        host.shot(whole)
        crop(whole, box).save(path)
        whole.unlink()
        return Image.open(path)

    def menu(self, title):
        """Opens the menu of the icon and chooses `title`."""
        entries = host.open_menu(self.pid)
        assert entries, "the menu of the icon does not open"
        titles = [t for t, _ in entries]
        assert title in titles, f"«{title}» is not in the menu: {titles}"
        x, y, w, h = entries[titles.index(title)][1]
        host.click(x + w / 2, y + h / 2)
        return titles

    def quit(self):
        self.menu(TEXTS["trayQuit"])
        until("the process ends", lambda: not self.alive(), 15)
        time.sleep(1)
        left = mine(self.data)
        assert not left, f"still open: {left}"

    def kill(self):
        for p in psutil.process_iter(["cmdline"]):
            if str(self.data) in " ".join(p.info["cmdline"] or []) and p.pid != os.getpid():
                try:
                    p.kill()
                except psutil.NoSuchProcess:
                    pass
        time.sleep(1)


def mine(data):
    """Processes that work with this data folder: Shard, its game or anything they opened."""
    out = []
    for p in psutil.process_iter(["pid", "name", "cmdline"]):
        if p.pid != os.getpid() and str(data) in " ".join(p.info["cmdline"] or []):
            out.append(f"{p.info['name']} ({p.pid})")
    return out


def crop(path, box):
    with Image.open(path) as im:
        x, y, w, h = (round(v * host.SCALE) for v in box)
        return im.convert("RGB").crop((max(x, 0), max(y, 0), min(x + w, im.width), min(y + h, im.height)))


def differ(a, b):
    """Share of pixels that change, and the largest change (0 to 255)."""
    if a.size != b.size:
        raise AssertionError(f"different sizes: {a.size} and {b.size}")
    bands = ImageChops.difference(a.convert("RGB"), b.convert("RGB")).split()
    worst = ImageChops.lighter(ImageChops.lighter(bands[0], bands[1]), bands[2])
    changed = 1 - worst.histogram()[0] / (a.width * a.height)
    return changed, worst.getextrema()[1]


# ---------------------------------------------------------------- the three runs

# Section, what is clicked and what has to be there afterwards.
TOUR = [
    ("home", None, TEXTS["homeRecent"]),
    ("library", "navInstances", TEXTS["instancesNew"]),
    ("explore", "navContent", TEXTS["kindResourcepacks"]),
    ("servers", "navServers", TEXTS["serversEmptyTitle"]),
    ("skins", "navSkins", TEXTS["skinsNoAccountTitle"]),
    ("settings", "navSettings", TEXTS["settingsLanguage"]),
    ("instance", "navInstances", TEXTS["tabWorlds"]),
]


def rail(app, text):
    """The entry of the left column, and not another place that says the same."""
    x = app.window()[0]
    return app.find(text, near=lambda b: abs(b[0] - x))


def tour(before, after, out, report):
    shots = {}
    for name, folder in (("before", before), ("after", after)):
        app = App(folder, seed(folder, out / f"data-{name}"), out / f"{name}.log")

        def visit(section, go, expected, name=name, app=app):
            if section == "home":
                app.ready()
            else:
                host.click(*rail(app, TEXTS[go]))
            if section == "instance":
                time.sleep(1)
                host.click(*app.find(LAST))
            app.find(expected)
            x, y, w, h = app.window()
            host.move(x + w / 2, y + 22)  # away from what changes under the pointer
            time.sleep(6 if section == "explore" else 2)
            shots[name, section] = im = app.picture(out / f"{section}-{name}.png")
            colors = len(im.convert("RGB").resize((320, 200)).getcolors(64000) or range(64000))
            assert colors > 50, f"almost empty: {colors} colors"
            if section != "home":  # and not a picture of whatever is behind the window
                changed, _ = differ(im, shots[name, "home"])
                assert changed > 0.02, f"the picture is the one of Home: {changed:.2%} changes"
            return f"{im.width} × {im.height}, «{expected}» in sight"

        for section, go, expected in TOUR:
            report.check(f"{name}: {section}", lambda: visit(section, go, expected))
        app.kill()

    for section, _, _ in TOUR:
        def same(section=section):
            a, b = shots.get(("before", section)), shots.get(("after", section))
            assert a and b, "a picture is missing"
            changed, worst = differ(a, b)
            detail = f"{changed:.3%} of the pixels change, by {worst} of 255 at most"
            if section == "explore":  # Modrinth answers with something new each time
                return detail + " (its list comes from the network: not compared)"
            assert changed < 0.01, detail
            return detail
        report.check(f"before and after look the same: {section}", same)


def icon_picture(app, out, name):
    """The icon as the system paints it, and eight times bigger."""
    host.move(20, 200)
    time.sleep(1.5)
    box = app.icon()
    whole = out / f"screen-{name}.png"
    host.shot(whole)
    im = crop(whole, box)
    im.save(out / f"icon-{name}.png")
    im.resize((im.width * 8, im.height * 8), Image.Resampling.NEAREST).save(out / f"icon-{name}-x8.png")
    return im, box


def tray(before, after, out, report):
    offline = {k: "http://127.0.0.1:9" for k in ("HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy")}
    icons = {}

    def icon(name, folder):
        app = App(folder, seed(folder, out / f"data-icon-{name}"), out / f"icon-{name}.log").ready()
        icons[name], box = icon_picture(app, out, name)
        # The same place without Shard: what is left is the icon.
        app.quit()
        time.sleep(1.5)
        host.shot(out / f"screen-{name}-without.png")
        changed, worst = differ(icons[name], crop(out / f"screen-{name}-without.png", box))
        assert changed > 0.1 and worst > 60, f"nothing is seen in its place: {changed:.0%}, {worst} of 255"
        return f"{box[2]:.0f} × {box[3]:.0f} at {box[0]:.0f}, {box[1]:.0f}; it paints {changed:.0%} of its place"

    report.check("before: the icon is in the tray", lambda: icon("before", before), ends=True)
    report.check("after: the icon is in the tray", lambda: icon("after", after), ends=True)

    def alike():
        a, b = icons["before"], icons["after"]
        side = Image.new("RGB", ((a.width + b.width) * 8 + 24, max(a.height, b.height) * 8), "white")
        side.paste(a.resize((a.width * 8, a.height * 8), Image.Resampling.NEAREST), (0, 0))
        side.paste(b.resize((b.width * 8, b.height * 8), Image.Resampling.NEAREST), (a.width * 8 + 24, 0))
        side.save(out / "icon-before-and-after-x8.png")
        changed, worst = differ(a, b)
        mean = statistics.mean(ImageStat.Stat(ImageChops.difference(a, b)).mean)
        detail = f"{changed:.0%} of the pixels change, {mean:.1f} of 255 on average and {worst} at most"
        assert mean < 12, detail
        return detail + ": look at icon-before-and-after-x8.png"
    report.check("the icon looks like the one before", alike)

    data = out / "data-tray"
    if not report.check("sample data, with a game ready to play", lambda: installed_game(after, seed(after, data))):
        return
    open_title = TEXTS["trayOpen"].replace("{app}", "Shard")
    play_title = TEXTS["trayPlay"].replace("{name}", LAST)
    app = App(after, data, out / "tray.log", **offline)
    button = [24, 22]

    def close():
        app.ready()
        x, y, w, _ = app.window()
        cx, cy = app.close_button()
        button[:] = [x + w - cx, cy - y]
        host.click(cx, cy)
        app.hidden()
        app.icon()
        return f"its button is {button[0]:.0f} from the right and {button[1]:.0f} from the top"

    def back(how):
        app.hidden()
        done = how()
        until("the window comes back", app.window, 10)
        time.sleep(1.5)
        path = out / f"back-{'menu' if 'menu' in done else 'icon'}.png"
        im = app.picture(path)
        assert len(im.convert("RGB").resize((320, 200)).getcolors(64000) or range(64000)) > 50, "it comes back empty"
        app.find(LAST)
        return f"with {done}"

    def by_menu():
        return f"«{open_title}» in the menu {app.menu(open_title)}"

    report.check("closing the window hides it in the tray", close)
    report.check("the menu of the icon opens Shard again", lambda: back(by_menu))

    def by_icon():
        done = host.open_from_tray(app.pid)
        if done is None:
            raise NotTried("a click on the icon opens its menu in this system")
        return done
    if sys.platform != "darwin":  # there a click on the icon always opens its menu
        report.check("closing it again", close)
        report.check("the icon opens Shard again", lambda: back(by_icon))

    def from_system():
        done = host.close_from_system(app.pid)
        app.hidden()
        app.icon()
        return done
    if sys.platform == "win32":
        report.check("closing it as the system does", from_system)
    else:
        report.check("closing it before playing", close)

    def play():
        played = data / "instances/survival-amigos/game/played.txt"
        titles = app.menu(play_title)
        pid = int(until("Java opens the game", lambda: played.exists() and played.read_text(), 60))
        name = psutil.Process(pid).name()
        host.shot(out / "playing.png")
        until("the game ends", lambda: not psutil.pid_exists(pid), 40)
        time.sleep(2)
        assert app.alive(), "Shard ended with the game"
        return f"{titles}; the game ran in {name} ({pid})"
    report.check("«Jugar» of the last instance, from the menu", play)

    def leave():
        app.icon()
        app.quit()
        return "no process of Shard or of the game is left"
    if not report.check("«Salir» ends everything", leave):
        app.kill()

    def background():
        app = App(after, data, out / "background.log", "--background", direct=True, **offline)

        def ready_unseen():
            assert not app.window(), "the window was seen"
            return app.stamp("SHARD_READY")
        until("Shard starts", ready_unseen, 60, 0.02)
        end = time.monotonic() + 4
        while time.monotonic() < end:
            ready_unseen()
            time.sleep(0.02)
        app.icon()
        titles = app.menu(open_title)
        assert play_title in titles, f"without «{play_title}»: {titles}"
        until("the window opens", app.window, 10)
        time.sleep(1.5)
        app.picture(out / "background-open.png")
        app.quit()
        return f"no window until it was asked for; menu: {titles}"
    report.check("starting hidden (--background)", background, ends=True)

    def at_once():
        """Closes it as soon as there is a window. It only counts if the window is already gone
        150 ms after showing it, which is when the icon is added if nobody closes it before."""
        gone, proven = [], 0
        while proven < 2 and len(gone) < 20:
            app = App(after, data, out / f"at-once-{len(gone)}.log", direct=True, **offline)
            until("there is a window", lambda: host.windows(app.pid), 60, 0.001)
            host.close_at_once(app.pid, button)
            until("the window is hidden", lambda: not host.windows(app.pid), 10, 0.001)
            when = now()
            until("Shard starts", lambda: app.stamp("SHARD_READY"), 60)
            gone.append((when - app.stamp("SHARD_T fase=show ")) / 1000)
            app.hidden()
            time.sleep(0.6)  # the wait for the icon is over: it must not add a second one
            app.icon()
            titles = app.menu(open_title)
            assert play_title in titles, f"without «{play_title}»: {titles}"
            until("the window opens again", app.window, 10)
            app.quit()
            proven += gone[-1] < 150
        text = "gone " + ", ".join(f"{w:.0f}" for w in gone) + " ms after showing the window"
        if not proven:
            raise NotTried(text + ": this machine is too slow to be in time")
        return text
    report.check("closing it in the first 150 ms", at_once, ends=True)


def measure(before, after, out, report, rounds):
    """Both turn by turn, the first round thrown away: it fills the cache of the disk."""
    folders = {"before": before, "after": after}
    data = {n: seed(f, out / f"data-{n}") for n, f in folders.items()}
    runs = {n: [] for n in folders}

    def one(name, i):
        app = App(folders[name], data[name], out / "measure.log", direct=True)
        until("the window", lambda: host.windows(app.pid), 60, 0.001)
        window = now()
        ready = until("Home with its instances", lambda: app.stamp("SHARD_READY"), 60, 0.01)
        row = {"window on the screen": (window - app.started) / 1000,
               "Home with its instances": (max(window, ready) - app.started) / 1000}
        time.sleep(8)
        row |= host.memory(app.proc)
        app.kill()
        if i:
            runs[name].append(row)

    def all_rounds():
        for i in range(rounds + 1):
            for name in (folders if i % 2 else reversed(folders)):
                one(name, i)
        return f"{rounds} rounds, turn by turn"

    done = report.check("startup and memory", all_rounds, ends=True)
    (out / "runs.json").write_text(json.dumps(runs, indent=1), encoding="utf-8")
    size = {n: (f / host.EXE).stat().st_size / 2**20 for n, f in folders.items()}
    report.check("the program is not bigger", lambda: verdict(size["before"], size["after"], "MB"))
    if not done:
        return
    table = ["| | Before | After | |", "|---|---|---|---|",
             f"| size of shard-ui | {size['before']:.1f} MB | {size['after']:.1f} MB | {change(size['before'], size['after'])} |"]
    for metric in runs["before"][0]:
        a, b = ([r[metric] for r in runs[n]] for n in folders)
        unit = "MB" if metric.startswith("memory") else "ms"
        cells = [f"{statistics.median(v):.1f} {unit} ±{spread(v):.1f}" for v in (a, b)]
        table.append(f"| {metric} | {cells[0]} | {cells[1]} | {change(statistics.median(a), statistics.median(b))} |")
    report.text += table + ["", "Median ± median deviation, with a warm disk. The times go from launching the program to "
                            "when the system lists its window and, for Home, to the stamp that Shard writes if it is "
                            "later (`SHARD_TIMING=1`). `tools/medir/weigh.py` needs Wayland, so the time to the first "
                            "frame that is seen is not here."]
    own = next(m for m in runs["before"][0] if m.startswith("memory"))
    for metric in ("Home with its instances", own):
        a, b = ([r[metric] for r in runs[n]] for n in folders)
        # Shared machines are not steady: what they vary by themselves is not of Shard.
        slack = max(statistics.median(a) * 0.1, 2 * (spread(a) + spread(b)))
        report.check(f"not worse than before: {metric}", lambda a=a, b=b, slack=slack: verdict(
            statistics.median(a), statistics.median(b), "MB" if metric == own else "ms", slack))


def spread(v):
    middle = statistics.median(v)
    return statistics.median(abs(i - middle) for i in v)


def change(a, b):
    return f"{100 * (b / a - 1):+.0f} %"


def verdict(a, b, unit, slack=0.0):
    text = f"{a:.1f} → {b:.1f} {unit} ({change(a, b)})"
    assert b <= a + slack, text
    return text


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("run", choices=("tour", "tray", "measure"))
    p.add_argument("--before", required=True, type=Path)
    p.add_argument("--after", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--rounds", type=int, default=12)
    a = p.parse_args()
    out = a.out.resolve()
    out.mkdir(parents=True)
    report = Report(out)
    before, after = a.before.resolve(), a.after.resolve()

    def desktop():
        found = host.setup()
        host.shot(out / "desktop.png")
        (out / "desktop.txt").write_text("\n".join(host.describe()), encoding="utf-8")
        return ", ".join(f"{k}: {v}" for k, v in found.items())
    if report.check("the machine has a desktop that can be driven", desktop):
        try:
            if a.run == "tour":
                tour(before, after, out, report)
            elif a.run == "tray":
                tray(before, after, out, report)
            else:
                measure(before, after, out, report, a.rounds)
        except Exception as e:  # what was already tried is told all the same
            traceback.print_exc()
            report.evidence("the run stopped")
            report.rows.append(("FAIL", "the run stopped halfway", f"{type(e).__name__}: {e}"))
    sys.exit(report.finish(f"{a.run} · {sys.platform}"))


if __name__ == "__main__":
    main()
