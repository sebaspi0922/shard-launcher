#!/usr/bin/env python3
"""Lab only: imports from other launchers with the real app, with real clicks and keys.

    importer.py --app DIR --out DIR [--only NAME,…] [--real]

With `--real` (Linux) the launchers of the home folder are the ones that are there, made with the real
programs; without it they are made up. The checks and the app are those of wizard.py."""

import argparse
import contextlib
import hashlib
import json
import shutil
import subprocess
import sys
import time
import traceback
from pathlib import Path

import wizard as z
from wizard import MAC, App, NotTried, check, host, put, until

WIN, LINUX = sys.platform == "win32", sys.platform == "linux"
REAL = False
HAND = Path.home() / "Juegos/ATLauncher"  # not where Shard looks
SKIP = {"instance.json", "instance.cfg", "mmc-pack.json"}


def root(name):
    return z.data_home() / name


def pack(d, name, mc, loader=None, cfg=""):
    uid = {"fabric": "net.fabricmc.fabric-loader", "neoforge": "net.neoforged"}
    parts = [{"uid": "net.minecraft", "version": mc}]
    if loader:
        parts.append({"uid": uid[loader[0]], "version": loader[1]})
    put(d / "instance.cfg", f"InstanceType=OneSix\nname={name}\n{cfg}")
    put(d / "mmc-pack.json", json.dumps({"components": parts, "formatVersion": 1}))
    game = d / "minecraft"
    put(game / "options.txt", "fov:70")
    put(game / "saves/Valle/level.dat", "level of " + name)
    put(game / "mods/a.jar", "jar of " + name)
    return game


def launchers(files=30, other=True):
    """Prism with a broken one, PolyMC, and ATLauncher somewhere else."""
    if REAL:
        return
    z.clean_sources()
    for d in (root("PrismLauncher"), root("PolyMC"), HAND):
        shutil.rmtree(d, ignore_errors=True)
    p = root("PrismLauncher")
    put(p / "prismlauncher.cfg", "[General]\nLanguage=es\n")
    game = pack(p / "instances/Bosque", "Bosque", "1.21.1", ("fabric", "0.16.9"), "OverrideMemory=true\nMaxMemAlloc=3072\n")
    for n in range(files):
        put(game / f"config/lab/{n // 200}/{n}.json", b"x" * 2048)
    pack(p / "instances/Desierto", "Desierto", "1.21.8", ("neoforge", "21.8.57"))
    put(p / "instances/Rota/instance.cfg", "name=Rota\n")
    if other:
        put(root("PolyMC") / "polymc.cfg", "Language=es\n")
        pack(root("PolyMC") / "instances/Nieve", "Nieve", "1.20.1")
    put(HAND / "instances/Mar/instance.json", json.dumps({"id": "1.20.1", "launcher": {
        "name": "Mar", "loaderVersion": {"type": "Forge", "version": "47.2.0"}, "maximumMemory": 4096}}))
    put(HAND / "instances/Mar/saves/Costa/level.dat", "costa")


def tree(d, skip=()):
    """Every file under `d` with its hash and date."""
    out = {}
    for f in sorted(d.rglob("*")):
        rel = f.relative_to(d).as_posix()
        if f.is_file() and not f.is_symlink() and rel not in skip:
            out[rel] = (hashlib.sha256(f.read_bytes()).hexdigest(), f.stat().st_mtime_ns)
    return out


def originals():
    found = [root(n) for n in ("PrismLauncher", "PolyMC", "multimc")] + [HAND]
    return {str(d): tree(d / "instances") for d in found if d.is_dir()}


def game_of(d):
    return next((d / n for n in ("minecraft", ".minecraft") if (d / n).is_dir()), d)


def compare(app):
    """Each imported instance against its original: files, and what its settings say."""
    said = []
    for inst in sorted((app.data / "instances").glob("*/instance.json")):
        meta = json.loads(inst.read_text(encoding="utf-8"))
        came = meta.get("imported_from") or {}
        path = next((Path(v) for v in came.values() if isinstance(v, str) and Path(v).is_absolute()), None)
        assert path, f"{inst.parent.name} does not say where it is from: {came}"
        want = {k: v[0] for k, v in tree(game_of(path), SKIP).items()}
        got = {k: v[0] for k, v in tree(next(inst.parent / n for n in ("game", "minecraft", ".minecraft")
                                             if (inst.parent / n).is_dir())).items()}
        lost, new = sorted(set(want) - set(got)), sorted(set(got) - set(want))
        diff = [k for k in want if k in got and want[k] != got[k]]
        saves = sorted({k.split("/")[1] for k in got if k.startswith("saves/")})
        g, j = meta.get("game", {}), meta.get("java", {})
        said.append(f"{inst.parent.name}: {len(want)} files, lost {lost[:4]} ({len(lost)}), new {new[:4]} ({len(new)}), "
                    f"different {diff[:4]}; {g}; {j}; worlds {saves}")
        print("   ", said[-1], flush=True)
        assert not diff and not lost, said[-1]
    return f"{len(said)} instances, all their files the same"


def to_import(app):
    app.language()
    app.press(app.t("firstRunStart"), last=True)
    app.step("firstRunImportTitle")
    app.box("Prism Launcher")
    time.sleep(0.5)


def tick(app, *names):
    for n in names:
        app.press(n)
        time.sleep(1.2)


def finished(app, seconds=120):
    """The import ended: what it brought is written, or what failed."""
    word = {"es": ("importada", "importadas"), "en": ("imported",)}[app.lang]
    until("the import ends", lambda: any(n.split()[0].isdigit() and n.rstrip(".").endswith(word) for _, n, _ in host.nodes(app.pid)
                                        if n.strip()) or app.seen(app.t("retry")), seconds, 0.4)
    time.sleep(0.8)


def choose(app, folder):
    """The folder picker of the system."""
    before = set(host.describe())
    if WIN:  # it would open in the folder of the run before, where typing it again goes nowhere
        subprocess.run(["reg", "delete", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32", "/f"], check=False)
    app.press(app.t("importPickFolder"))
    if LINUX:
        for _ in range(60):
            if [w for w in host.describe() if w not in before]:
                break
            time.sleep(0.5)
    time.sleep(4)
    host.shot(z.OUT / f"{app.name}-picker.png")
    if LINUX:
        opened = [w for w in host.describe() if w not in before]
        if not opened:
            raise NotTried("no picker opened")
        host.x("key", "ctrl+l")
        time.sleep(0.5)
        host.x("key", "ctrl+a")
        host.text(str(folder))
        time.sleep(1)
        # What GTK completes on its own goes away.
        host.x("key", "shift+End")
        host.x("key", "Delete")
        time.sleep(0.5)
        host.key("enter")
        time.sleep(1.5)
        if [w for w in host.describe() if w not in before]:
            host.key("enter")
    elif MAC:
        host.key("g", "cmd", "shift")
        time.sleep(2)
        host.text(str(folder))
        time.sleep(2)
        host.shot(z.OUT / f"{app.name}-picker-typed.png")
        host.key("enter")
        time.sleep(3)
        host.shot(z.OUT / f"{app.name}-picker-there.png")
        host.key("enter")
    else:
        # The first Enter goes into the folder, the second one chooses it.
        host.text(str(folder))
        time.sleep(1)
        host.key("enter")
        time.sleep(2)
        host.key("enter")
    time.sleep(2.5)
    host.front(app.pid)


def wizard(exe, lang, size=None, tag=""):
    launchers()
    app = App(exe, f"w-{lang}{tag}", lang, size)
    before = originals()

    def found():
        to_import(app)
        app.picture(f"{app.name}-1-found")

    def plan():
        tick(app, "Prism Launcher")
        app.picture(f"{app.name}-2-plan")
        for n in ("PolyMC", "MultiMC"):
            if app.seen(n):
                tick(app, n)
        app.picture(f"{app.name}-3-more")

    def by_hand():
        choose(app, HAND)
        app.box("ATLauncher", seconds=8)
        app.picture(f"{app.name}-4-by-hand")

    def imports():
        app.press(app.t("firstRunImportAction"), last=True)
        finished(app)
        app.picture(f"{app.name}-5-imported")
        assert originals() == before, "the originals changed"
        return compare(app)
    label = f"wizard {lang}{tag}"
    if check(f"{label}: they are found", found) and check(f"{label}: what each one brings", plan):
        check(f"{label}: a folder chosen by hand", by_hand)
        check(f"{label}: imported, the same as the originals", imports)
    app.kill()


def dialog(exe, lang, size=None, tag=""):
    """The same from Instances, for who already uses Shard."""
    launchers()
    app = App(exe, f"d-{lang}{tag}", lang, size)
    before = originals()

    def opens():
        app.language()
        app.press(app.t("firstRunSkip"))
        time.sleep(1)
        app.press(app.t("navInstances"))
        app.picture(f"{app.name}-1-instances")
        app.press(app.t("importTitle"))
        app.box("Prism Launcher")
        app.picture(f"{app.name}-2-dialog")

    def by_hand():
        choose(app, HAND)
        app.box("ATLauncher", seconds=8)
        app.picture(f"{app.name}-3-by-hand")

    def imports():
        for n in ("Prism Launcher", "PolyMC", "MultiMC"):
            if app.seen(n):
                tick(app, n)
        app.picture(f"{app.name}-4-plan")
        app.press(app.t("firstRunImportAction"), last=True)
        finished(app)
        app.picture(f"{app.name}-5-imported")
        assert originals() == before, "the originals changed"
        said = compare(app)
        host.key("esc")
        time.sleep(1)
        app.picture(f"{app.name}-6-instances")
        return said
    label = f"dialog {lang}{tag}"
    if check(f"{label}: opens from Instances", opens):
        check(f"{label}: a folder chosen by hand", by_hand)
        check(f"{label}: imported, the same as the originals", imports)
    app.kill()


def failing(exe, lang, size=None, tag=""):
    """Several sources, one with a file that cannot be read: its reason, and trying again."""
    launchers()
    target = next(f for f in sorted((root("PrismLauncher") / "instances").rglob("mods/*.jar")))
    app = App(exe, f"f-{lang}{tag}", lang, size)

    def fails():
        to_import(app)
        tick(app, "Prism Launcher", "PolyMC")
        app.press(app.t("firstRunImportAction"), last=True)
        app.box(app.t("retry"), seconds=120)
        time.sleep(1)
        app.picture(f"{app.name}-1-failed")
        assert app.instances(), "the others came in"
        return f"{target.name} cannot be read; in: {', '.join(app.instances())}"

    def again():
        n = len(app.instances())
        app.press(app.t("retry"), last=True)
        until("no error left", lambda: not app.seen(app.t("retry")), 120, 0.5)
        time.sleep(1)
        app.picture(f"{app.name}-2-again")
        assert len(app.instances()) == n + 1, app.instances()
        return compare(app)
    with z.unreadable(target):
        ok = check(f"one fails {lang}{tag}: it says why, and the rest comes in", fails)
    if ok:
        check(f"one fails {lang}{tag}: trying again brings it", again)
    app.kill()


def leaving(exe, lang):
    """Quits in the middle of a copy: it asks, and the wizard comes back."""
    big = root("PrismLauncher") / "instances" / ("Prism Fabric" if REAL else "Bosque") / "minecraft/config/lab-many"
    launchers()
    for n in range(20000 if WIN else 40000):
        put(big / f"{n // 200}/{n}.json", b"x" * 2048)
    app = App(exe, f"q-{lang}", lang)

    def asks():
        to_import(app)
        tick(app, "Prism Launcher")
        time.sleep(2)
        app.press(app.t("firstRunImportAction"), last=True)
        if MAC:
            b, _ = host.frame_buttons(app.pid)["AXCloseButton"]
            host.click(b[0] + b[2] / 2, b[1] + b[3] / 2)
        else:
            app.press(app.t("windowClose"))
        app.box(app.t("closeDialogImport"), seconds=5)
        host.shot(z.OUT / f"{app.name}-1-asks.png")
        app.press(app.t("closeDialogQuit"))
        until("Shard ends", lambda: not app.alive(), 20)
        return f"left with {app.instances()}; done = {app.prefs().get('first_run_done')}"

    def back():
        nonlocal app
        app = App(exe, f"q-{lang}", lang, keep=True)
        app.step("firstRunWelcomeTitle")
        app.press(app.t("firstRunStart"), last=True)
        app.box("Prism Launcher")
        tick(app, "Prism Launcher")
        app.picture(f"{app.name}-2-back")
        app.press(app.t("firstRunImportAction"), last=True)
        finished(app, 240)
        app.picture(f"{app.name}-3-finished")
        # The hidden folder of the cut one is Shard's to clean after a day.
        left = [p.name for p in (app.data / "instances").iterdir()
                if not (p / "instance.json").exists() and not p.name.startswith(".importando-")]
        assert not left, f"half copied: {left}"
        return compare(app)
    if check(f"quitting while it copies {lang}: it asks", asks):
        check(f"quitting while it copies {lang}: it comes back and ends", back)
    app.kill()
    shutil.rmtree(big, ignore_errors=True)


def keyboard(exe, lang, size=None):
    """Only keys on the step of the import: Tab to each thing, Space ticks, Enter imports."""
    launchers()
    app = App(exe, f"k-{lang}", lang, size)

    def it():
        to_import(app)
        x, y, w, _ = app.window()
        host.move(x + w * 0.6, y + 40)
        for n in range(12):
            host.key("tab")
            time.sleep(0.25)
            app.picture(f"{app.name}-tab{n + 1:02}")
        return "see the pictures"
    check(f"keyboard {lang}: Tab reaches everything", it)
    app.kill()
    if MAC:  # its window buttons are the system's: the count of stops is another
        return
    app = App(exe, f"ki-{lang}", lang, size)

    def whole():
        to_import(app)
        for _ in range(4):  # the three buttons of the window, and the first launcher
            host.key("tab")
            time.sleep(0.3)
        host.key("space")
        time.sleep(1.5)
        for _ in range(6 if REAL else 5):  # the other launchers, the folder, Back, Not now, Import
            host.key("tab")
            time.sleep(0.3)
        app.picture(f"{app.name}-1-ready")
        host.key("enter")
        finished(app)
        app.picture(f"{app.name}-2-imported")
        assert len(app.instances()) == 2, app.instances()
        return compare(app)
    check(f"keyboard {lang}: a whole import", whole)
    app.kill()


def before(exe, lang):
    """How it was without this change: the same launchers, the page and Instances."""
    launchers()
    app = App(exe, f"b-{lang}", lang)

    def look():
        app.language()
        app.press(app.t("firstRunStart"), last=True)
        app.step("firstRunImportNoneTitle")
        time.sleep(1.5)
        app.picture(f"{app.name}-1-wizard")
        app.press(app.t("firstRunSkip"))
        time.sleep(1)
        app.press(app.t("navInstances"))
        app.picture(f"{app.name}-2-instances")
    check(f"before {lang}", look)
    app.kill()


def main():
    global REAL
    p = argparse.ArgumentParser()
    p.add_argument("--app", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--only", default="")
    p.add_argument("--real", action="store_true")
    a = p.parse_args()
    REAL = a.real
    z.OUT = a.out.resolve()
    z.OUT.mkdir(parents=True, exist_ok=True)
    exe = a.app.resolve()
    if not check("the desktop can be driven", lambda: str(host.setup())):
        return z.finish()
    small = z.SMALL()
    runs = {"es": lambda: wizard(exe, "es"), "en": lambda: wizard(exe, "en"),
            "small-es": lambda: wizard(exe, "es", small, "-small"), "small-en": lambda: wizard(exe, "en", small, "-small"),
            "dialog-es": lambda: dialog(exe, "es"), "dialog-en": lambda: dialog(exe, "en"),
            "dialog-small-es": lambda: dialog(exe, "es", small, "-small"),
            "dialog-small-en": lambda: dialog(exe, "en", small, "-small"),
            "fail-es": lambda: failing(exe, "es"), "fail-en": lambda: failing(exe, "en"),
            "fail-small-es": lambda: failing(exe, "es", small, "-small"),
            "fail-small-en": lambda: failing(exe, "en", small, "-small"),
            "quit": lambda: leaving(exe, "es"), "keys": lambda: keyboard(exe, "es"),
            "before": lambda: before(exe, "en")}
    for name, run in runs.items():
        if not a.only or name in a.only.split(","):
            try:
                run()
            except Exception as e:
                traceback.print_exc()
                z.rows.append(("FAIL", f"the run {name} stopped", f"{type(e).__name__}: {e}"))
                with contextlib.suppress(Exception):
                    host.shot(z.OUT / f"fail-run-{name}.png")
    return z.finish()


if __name__ == "__main__":
    sys.exit(main())
