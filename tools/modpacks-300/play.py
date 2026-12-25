#!/usr/bin/env python3
"""Plays one pack like a person who just installed it: installs it, opens it, creates a world, enters
and stays for a minute. Nothing is changed in the pack.

    python3 -I tools/modpacks-300/play.py --shard <bin> --probe <folder> --data <folder> --out out <slug>

What counts was written before the first result, in README.md. It opens only the client, with a made-up
offline name: no server, no EULA, no account. The installation, the logs and the hands of the lab are
the ones of `modpack-marathon`."""

import argparse
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import time
import traceback
import urllib.request
import zipfile
from pathlib import Path

import psutil

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "modpack-marathon")]
import run as marathon  # noqa: E402
from run import LEGACY, LOAD_ERROR, PLAYER, SOUND, WINDOWS, clean, screenshot, skip_update, still_loading  # noqa: E402

import damage  # noqa: E402

MENU_LIMIT, WORLD_LIMIT, STAY = 900, 720, 60
CREATE, SINGLE = "selectWorld.create", "menu.singleplayer"
# Buttons that get a player out of a notice. Nothing here accepts terms of anybody.
OUT = r"skip.*|no,? thanks.*|not now|(?:maybe |remind me )?later|close.*|dismiss.*|don'?t (?:show|remind).*|never.*"
ON = r"proceed.*|continue.*|got it.*|i understand.*|i know.*|ok|okay|yes|done|confirm|next|finish|back to (?:main )?menu|enter|let'?s .*"
LEAVE = re.compile(rf"(?:{OUT})[.!]*", re.I)
GO = re.compile(rf"(?:{ON})[.!]*", re.I)
LEAVE_KEYS = {"gui.done", "gui.ok", "gui.continue", "gui.proceed", "gui.close", "fml.button.continue.launch"}
GO_KEYS = {"gui.yes", "gui.proceed", "gui.continue", "gui.ok", "selectWorld.backupJoinSkipButton", "gui.done"}
PLAY = re.compile(r"(?:single ?player|solo|play|start(?: game)?|new (?:game|world)|play (?:solo|single ?player)|worlds?|jugar|un jugador|"
                  r"一人游戏|單人遊戲|单人游戏|シングルプレイ|싱글플레이|одиночная игра|einzelspieler|um jogador)[.!]*", re.I)
NEW_WORLD = re.compile(r"create new world|create world|crear (?:un )?(?:nuevo )?mundo(?: nuevo)?|创建新的世界|создать новый мир", re.I)
PAUSE = re.compile(r"\.(?:PauseScreen|class_433|IngameMenuScreen|GuiIngameMenu)$")
ARRIVING = re.compile(r"\.(?:ReceivingLevelScreen|LevelLoadingScreen|class_434|class_3928|DownloadTerrainScreen|"
                      r"WorldLoadProgressScreen|GuiDownloadTerrain)$")
BROKEN = re.compile(r"\.(?:LoadingErrorScreen|ErrorScreen|DatapackLoadFailureScreen|class_5346|DisconnectedScreen|class_419|"
                    r"FatalErrorScreen|GuiErrorScreen|OutOfMemoryScreen|class_4902)$|ErrorScreen$|GuiModsMissing|GuiDupes|GuiWrongMinecraft|"
                    r"notenoughcrashes\.gui\.")


SINGLE_OLD = ((".GuiMainMenu", 1),)
CREATE_OLD = ((".GuiSelectWorld", 3), (".GuiWorldSelection", 3), (".GuiCreateWorld", 0))


class Hands:
    """The mouse and the keyboard."""
    done = []

    @staticmethod
    def box(game):
        """Where the inside of the biggest window of the game is: x, y, width, height."""
        if WINDOWS:
            import ctypes
            from ctypes import wintypes
            user32, found, pids = ctypes.windll.user32, [], {p.pid for p in game}

            def look(handle, _):
                pid, r, o = wintypes.DWORD(), wintypes.RECT(), wintypes.POINT(0, 0)
                user32.GetWindowThreadProcessId(handle, ctypes.byref(pid))
                if pid.value in pids and user32.IsWindowVisible(handle) and user32.GetClientRect(handle, ctypes.byref(r)):
                    user32.ClientToScreen(handle, ctypes.byref(o))
                    found.append((o.x, o.y, r.right, r.bottom, handle))
                return True
            user32.EnumWindows(ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)(look), 0)
        else:
            found = []
            for line in subprocess.run(["wmctrl", "-l"], capture_output=True, text=True, errors="replace").stdout.splitlines():
                # `xdotool getwindowgeometry` adds the frame twice.
                r = subprocess.run(["xwininfo", "-id", line.split()[0]], capture_output=True, text=True, errors="replace").stdout
                v = {k: re.search(rf"{k}:\s+(-?\d+)", r) for k in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height")}
                if all(v.values()):
                    found.append((*(int(m[1]) for m in v.values()), str(int(line.split()[0], 16))))
        return max(found, key=lambda b: b[2] * b[3], default=None)

    @staticmethod
    def focus(box):
        if WINDOWS:
            import ctypes
            ctypes.windll.user32.SetForegroundWindow(box[4])
        else:
            subprocess.run(["xdotool", "windowactivate", str(box[4])], capture_output=True, timeout=10)

    @staticmethod
    def click(game, state, w):
        box = Hands.box(game)
        sw, sh = state.get("size") or (0, 0)
        if not box or not sw or not sh:
            return False
        x, y = w["x"] + w["w"] / 2, w["y"] + w["h"] / 2
        if not (0 <= x <= sw and 0 <= y <= sh):
            return False
        px, py = round(box[0] + x * box[2] / sw), round(box[1] + y * box[3] / sh)
        Hands.focus(box)
        if WINDOWS:
            import ctypes
            user32 = ctypes.windll.user32
            user32.SetCursorPos(px, py)
            time.sleep(0.4)
            user32.mouse_event(2, 0, 0, 0, 0)
            time.sleep(0.15)
            user32.mouse_event(4, 0, 0, 0, 0)
        else:
            subprocess.run(["xdotool", "mousemove", str(px), str(py), "sleep", "0.4", "mousedown", "1", "sleep", "0.15",
                            "mouseup", "1"], capture_output=True, timeout=15)
        Hands.done.append({"button": w.get("key") or w.get("text"), "class": w["c"], "at": [w["x"], w["y"], w["w"], w["h"]], "size": [sw, sh],
                           "window": list(box[:4]), "mouse": [px, py]})
        return True

    @staticmethod
    def escape(game):
        box = Hands.box(game)
        if not box:
            return
        Hands.focus(box)
        if WINDOWS:
            import ctypes
            for up in (0, 2):
                ctypes.windll.user32.keybd_event(0x1B, 0x01, up, 0)
                time.sleep(0.1)
        else:
            subprocess.run(["xdotool", "key", "Escape"], capture_output=True, timeout=10)


def short(state):
    """What is kept of a screen: enough to know which one it was."""
    if not state:
        return None
    out = {k: state.get(k) for k in ("game", "screen", "overlay", "title", "title_key", "level", "player", "frozen_ms", "note", "error")
           if state.get(k) not in (None, "")}
    out["buttons"] = [w.get("key") or w.get("text") for w in state.get("widgets") or []][:30]
    return out


class Player(marathon.Marathon):
    def __init__(self, args, pack):
        args.cases = 0
        super().__init__(args, pack)
        self.probe = Path(args.probe).resolve()
        # `bin-doctor-<name>-<system>/shard`: other versions of the Doctor read the same game.
        self.doctors = {p.parent.name.split("-")[2]: str(p.resolve()) for p in sorted(Path(args.doctors or "none").glob("*/shard*"))}
        if not WINDOWS:
            # Minecraft 26 asks for a window in sRGB, which the virtual screen does not have and a real one does.
            self.env.setdefault("SDL_OPENGL_FORCE_SRGB_FRAMEBUFFER", "skip")
        self.eyes, self.own_world, self.goes_on = self.work / "eyes", False, None
        jdk = os.environ.get("LAB_JDK")
        self.jdk = Path(jdk) / "bin" if jdk else None

    def tool(self, name, *args, timeout=60):
        path = str(self.jdk / name) if self.jdk else name
        try:
            return subprocess.run([path, *map(str, args)], capture_output=True, text=True, errors="replace", timeout=timeout)
        except (subprocess.TimeoutExpired, OSError) as e:
            return subprocess.CompletedProcess(args, 1, "", repr(e))

    # --- the eyes --------------------------------------------------------------------

    def attach(self, game):
        """Which process has Minecraft inside: with a wrapper there can be two."""
        if self.attached and any(p.pid == self.attached and p.is_running() for p in game):
            return True
        if "-javaagent" in self.env.get("JAVA_TOOL_OPTIONS", ""):
            (self.eyes / "go").write_text("")
            time.sleep(3)
            if game and (self.eyes / "state.json").exists():
                self.attached = max(game, key=self.rss).pid
            return bool(self.attached)
        for p in sorted(game, key=lambda p: -self.rss(p)):
            r = self.tool("java", "-cp", self.probe / "attach", "Attach", p.pid, self.probe / "probe.jar", self.eyes)
            failed = Path(self.eyes) / "failed.txt"
            if r.returncode == 0 and failed.exists():
                self.attach_error = "inside: " + failed.read_text(errors="replace")[:3000]
                failed.unlink()
                continue
            if r.returncode == 0:
                self.attached = p.pid
                time.sleep(3)
                return True
            if not self.attach_error:
                seen = self.tool("jcmd", p.pid, "VM.system_properties").stdout
                seen = [x[:300] for x in seen.splitlines() if re.search("loader|security|agent|instrument", x.split("=")[0])]
                self.attach_error = r.stderr[-600:] + "\n".join(seen)
        return False

    @staticmethod
    def rss(p):
        try:
            return p.memory_info().rss
        except psutil.Error:
            return 0

    def see(self):
        for _ in range(3):
            try:
                state = json.loads((self.eyes / "state.json").read_text(encoding="utf-8"))
                return state if time.time() - state.get("at", 0) / 1000 < 30 else None
            except (OSError, ValueError):
                time.sleep(0.3)
        return None

    @staticmethod
    def button(state, keys=(), text=None, numbers=()):
        """The first one that is on the screen, the nearest to its root. `numbers`: (screen, number of the
        button), because until 1.12 a button has no key and its text can be in any language."""
        sw, sh = state.get("size") or (0, 0)
        for w in state.get("widgets") or []:
            if w["w"] <= 0 or not (0 <= w["x"] + w["w"] / 2 <= sw and 0 <= w["y"] + w["h"] / 2 <= sh):
                continue
            label = (w.get("text") or "").strip()
            if w.get("key") in keys or (text and label and text.fullmatch(label)) \
                    or any((state.get("screen") or [""])[0].endswith(c) and w.get("id") == n for c, n in numbers):
                return w
        return None

    def tap(self, game, state, w):
        """With the mouse. If the same button of the same screen did not answer twice, the click is given to the
        screen from inside, and `pressed_inside` says so: it is the mouse of the lab, not the pack."""
        what = (state["screen"][0], w.get("key") or w.get("text"))
        self.taps[what] = self.taps.get(what, 0) + 1
        if self.taps[what] <= 2 and Hands.click(game, state, w):
            return True
        (self.eyes / "press").write_text(f"{w['x'] + w['w'] / 2} {w['y'] + w['h'] / 2}")
        self.inside.append(what)
        return True

    def threads(self, game):
        """What the game was doing when it did not go on."""
        for p in game:
            text = self.tool("jstack", p.pid).stdout
            parts = [x for x in text.split("\n\n") if re.match(r'"(?:Render thread|main|Server thread|Client thread|modloading)', x)]
            if parts:
                (self.out / f"{self.tag}.threads.txt").write_text(clean("\n\n".join(x[:6000] for x in parts[:6])), encoding="utf-8")
                return

    # --- the game --------------------------------------------------------------------

    def play(self, tag, limit=MENU_LIMIT):
        self.tag, self.attached, self.attach_error = tag, None, None
        shutil.rmtree(self.eyes, ignore_errors=True)
        self.eyes.mkdir(parents=True)
        log = self.inst / "logs" / "latest.log"
        log.unlink(missing_ok=True)
        self.saves = {p.name for p in (self.inst / "game" / "saves").glob("*")}
        Hands.done, self.taps, self.inside = [], {}, []
        out = {"menu": None, "world": None}
        self.peak, self.cpu, self.idle_since = 0, {}, None
        started = time.time()
        with open(self.work / "cli.txt", "wb") as cli_log:
            p = subprocess.Popen([self.bin, "launch", self.id, "--account", PLAYER], env=self.env,
                                 stdout=cli_log, stderr=subprocess.STDOUT)
            self.proc = p
            try:
                out["menu"] = self.to_menu(p, log, started, limit, out)
                out["menu_seconds"] = round(time.time() - started)
                screenshot(self.out / f"{tag}-menu.jpg")
                if out["menu"] == "menu":
                    entering = time.time()
                    out["world"] = self.to_world(p, out)
                    out["world_seconds"] = round(time.time() - entering)
                    screenshot(self.out / f"{tag}-world.jpg")
                out["last_screen"] = short(self.see())
                out["clicks"], out["pressed_inside"] = Hands.done[:20], self.inside[:20]
                out["attach_error"] = None if self.attached else self.attach_error
                if (out["menu"] in ("stuck", "error_screen") or out["world"] not in (None, "world", "world_closed")) and p.poll() is None:
                    self.threads(self.game(p.pid))
            finally:
                out["closed_by"] = self.close(p, out)
        tail = (self.work / "cli.txt").read_text(errors="replace")[-1500:]
        # The same names as in `modpack-marathon`, for what it shares.
        out.update(state="menu" if out["world"] == "world" else out["world"] or out["menu"], exit=p.returncode, cli_tail=tail,
                   peak_mb=round(self.peak / 2**20), total_seconds=round(time.time() - started), seconds=out.get("menu_seconds"),
                   started=log.exists())
        return out

    def pulse(self):
        """Memory and whether it is working. (processes, idle seconds)"""
        now, game, busy = time.time(), self.game(self.proc.pid), 0.0
        for g in game:
            try:
                m = g.memory_info()
                self.peak = max(self.peak, getattr(m, "peak_wset", m.rss))
                used = sum(g.cpu_times()[:2])
                before, at = self.cpu.get(g.pid, (used, now))
                busy += (used - before) / max(now - at, 0.1)
                self.cpu[g.pid] = (used, now)
            except psutil.Error:
                pass
        if busy > 0.10 or not game:
            self.idle_since = None
        elif self.idle_since is None:
            self.idle_since = now
        return game, now - self.idle_since if self.idle_since else 0

    def go_on(self):
        """The button to go on after the warnings of the loader, in the languages that the loader has: it carries
        only its text."""
        if self.goes_on is None:
            texts = set()
            for jar in (self.data / "libraries").glob("net/*/*forge/*/*-universal.jar"):
                with zipfile.ZipFile(jar) as z:
                    for n in z.namelist():
                        if re.fullmatch(r"assets/\w+/lang/\w+\.json", n):
                            try:
                                texts.add(json.loads(z.read(n).decode("utf-8-sig")).get("fml.button.continue.launch"))
                            except ValueError:
                                pass
            known = [re.escape(re.sub("\u00a7.", "", t).strip()) for t in texts if t]
            self.goes_on = re.compile("|".join(["proceed to main menu.*", "continue.*", *known]), re.I)
        return self.goes_on

    def to_menu(self, p, log, started, limit, out):
        """`menu`, `closed`, `error_screen` (open, with nothing to play) or `stuck` (the time was over)."""
        legacy = self.mc.startswith("1.") and int(self.mc.split(".")[1]) <= 12
        marker, size, changed, text, skipped, looked, notices = None, -1, time.time(), "", 0, 0, 0
        while time.time() - started < limit:
            if p.poll() is not None:
                return "closed"
            game, idle = self.pulse()
            now = time.time()
            if log.exists() and log.stat().st_size != size:
                size, changed = log.stat().st_size, now
                text = log.read_text(errors="replace")
            quiet, broken = now - changed, bool(LOAD_ERROR.search(text))
            if marker is None and (LEGACY if legacy else SOUND).search(text):
                marker = now
            candidate = (marker and now - marker > 8 and (quiet > 8 or now - marker > 60)) or (broken and quiet > 20) \
                or (text and quiet > 60) or now - started > 300
            if candidate and now - looked > 5 and game:
                looked = now
                state = self.see() if self.attach(game) else None
                if state and state.get("game") and state.get("screen") and not state.get("overlay"):
                    if self.button(state, (SINGLE,), PLAY) or state["screen"][0].endswith((".TitleScreen", ".class_442", ".MainMenuScreen", ".GuiMainMenu")):
                        out["menu_marker_seconds"] = round((marker or now) - started)
                        return "menu"
                    if BROKEN.search(state["screen"][0]):
                        # Forge shows the same screen for warnings, with a button to go on.
                        go = self.button(state, LEAVE_KEYS, self.go_on())
                        out["loader_screen"] = short(state)
                        if not go or notices > 3:
                            return "error_screen"
                        notices += self.tap(game, state, go)
                    elif marker and now - marker > 20 and (quiet > 15 or now - marker > 120):
                        # Another first screen: the notices are answered in `to_world`.
                        if not still_loading(game) or now - marker > 120:
                            out["menu_marker_seconds"] = round(marker - started)
                            return "menu"
                elif not self.attached and marker and now - marker > 15 and (quiet > 15 or now - marker > 90) and not still_loading(game):
                    return "error_screen" if broken else "menu"
            waits = idle > 6 or (text and quiet > 15)
            if marker is None and waits and skipped < 3 and skip_update(game):
                skipped, changed, self.idle_since = skipped + 1, now, None
                out["skipped_update"] = skipped
            # A window with an error does nothing; a game that loads is busy.
            if text and quiet > 40 and idle > 30 and not (self.attached and (self.see() or {}).get("screen")):
                return "error_screen"
            time.sleep(2)
        return "stuck"

    def to_world(self, p, out):
        """`world`: inside for a whole minute. `world_closed`: the game closed. `kicked`: it was inside and went
        out. `world_error`: the game says that it cannot create it. `world_stuck`: it was asked for and never
        came. `lab_lost`: the lab did not find how to ask for it, which says nothing about the pack."""
        started, steps, path = time.time(), out.setdefault("path", []), []
        asked = entered = arrived = None
        clicks, last, last_change, helped, escapes = {}, None, time.time(), 0, 0
        while time.time() - started < WORLD_LIMIT:
            time.sleep(2)
            if p.poll() is not None:
                return "world_closed"
            game, idle = self.pulse()
            if not self.attach(game):
                if time.time() - started > 120:
                    return "lab_lost"
                continue
            s, now = self.see(), time.time()
            if not s or not s.get("game"):
                continue
            name = (s.get("screen") or [None])[0]
            if name != last:
                last, last_change = name, now
                if len(steps) < 60:
                    steps.append([round(now - started), name, s.get("title") or None])
            inside = s.get("level") and s.get("player")
            if inside:
                if entered is None:
                    entered, out["entered_seconds"] = now, round(now - started)
                if name and PAUSE.search(name):
                    Hands.escape(game)
                if arrived is None and not (name and ARRIVING.search(name)) and (s.get("frozen_ms") or 0) < 5000:
                    arrived, out["arrived_seconds"] = now, round(now - started)
                if arrived and now - arrived >= STAY and (s.get("frozen_ms") or 0) < 20000:
                    return "world"
                continue
            if entered:
                # A change of dimension on arrival leaves the level for a moment.
                gone = out.setdefault("outside_since", now)
                if now - gone > 20:
                    return "kicked"
                continue
            if s.get("overlay") or not name:
                continue
            still = now - last_change
            if s.get("title_key") == "createWorld.preparing" or any(w.get("key") == "createWorld.preparing" for w in s.get("widgets", [])):
                # It reads what every mod adds to the world. Leaving and asking again would only start it twice.
                if still > 300:
                    return "world_stuck"
                continue
            if name and BROKEN.search(name):
                go = self.button(s, GO_KEYS, GO)
                if not go or clicks.get(name, 0) > 2:
                    out["error_screen"] = short(s)
                    return "world_error" if asked else "menu_error"
            play = self.own_world and self.button(s, ("selectWorld.select",))
            if play and still > 2 and now - clicks.get("at", 0) > 5 and clicks.get("own", 0) < 6:
                # The first of the list, and then its button.
                first = {"x": s["size"][0] / 2 - 20, "y": 58, "w": 40, "h": 20, "c": "", "text": "the world of the pack"}
                turn = clicks["own"] = clicks.get("own", 0) + 1
                if self.tap(game, s, first if turn % 2 else play):
                    clicks["at"] = now
                    asked = None if turn % 2 else now
                continue
            create = self.button(s, (CREATE,), NEW_WORLD, CREATE_OLD)
            single = self.button(s, (SINGLE,), None, SINGLE_OLD) or self.button(s, (), PLAY)
            if create and clicks.get(name, 0) < 6:
                if still > 2 and now - clicks.get("at", 0) > 8 and self.tap(game, s, create):
                    clicks[name], clicks["at"] = clicks.get(name, 0) + 1, now
                    # The same words are in the list of worlds and in the page that creates it.
                    asked = now
            elif create:
                # Still in the page that creates it after six clicks: nobody has asked for anything yet.
                if still > 30:
                    return "lab_lost"
            elif single and not asked and clicks.get(name, 0) < 5:
                if still > 3 and now - clicks.get("at", 0) > 8 and self.tap(game, s, single):
                    clicks[name], clicks["at"] = clicks.get(name, 0) + 1, now
            elif still > 6 and now - clicks.get("at", 0) > 6:
                order = ((GO_KEYS, GO), (LEAVE_KEYS, LEAVE)) if asked else ((LEAVE_KEYS, LEAVE), (GO_KEYS, GO))
                b = next((b for k, t in order if (b := self.button(s, k, t))), None)
                if b and clicks.get(name, 0) < 5 and self.tap(game, s, b):
                    clicks[name], clicks["at"] = clicks.get(name, 0) + 1, now
                    steps.append([round(now - started), "click", b.get("key") or b.get("text")])
                elif not asked and still > 25 and escapes < 3:
                    escapes, clicks["at"], last_change = escapes + 1, now, now - 7
                    Hands.escape(game)
                    steps.append([round(now - started), "escape", None])
                elif not asked and still > 25 and helped < 2:
                    helped, clicks["at"], last_change = helped + 1, now, now - 7
                    (self.eyes / "open_worlds").write_text("")
                    out["worlds_opened_by_lab"] = True
                    steps.append([round(now - started), "open_worlds", None])
                elif not asked and still > 60:
                    return "lab_lost"
                elif asked and still > 120 and idle > 30:
                    return "world_error"
        return "world_stuck" if asked else "lab_lost"

    def sweep(self):
        """The windows that a mod leaves open after its game, like the one of an assistant for crashes."""
        left = []
        for p in psutil.process_iter(["name", "cmdline"]):
            try:
                if "java" in (p.info["name"] or "").lower() and str(self.data) in " ".join(p.info["cmdline"] or []):
                    p.kill()
                    left.append(p)
            except psutil.Error:
                pass
        psutil.wait_procs(left, timeout=20)

    def close(self, p, out):
        """With the button of Shard, which leaves no clue of its own for the Doctor."""
        by = None
        if p.poll() is None:
            by = "stop"
            if out["menu"] == "error_screen":
                by, game = "window", self.game(p.pid)
                self.close_windows(game)
                psutil.wait_procs(game, timeout=20)
            if p.poll() is None and self.game(p.pid):
                by = "stop"
                self.shard("instance", "stop", self.id, timeout=180)
            try:
                p.wait(40)
            except subprocess.TimeoutExpired:
                by = "killed"
                for g in self.game(p.pid):
                    try:
                        g.kill()
                    except psutil.Error:
                        pass
                try:
                    p.wait(30)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()
        left = self.game(p.pid)
        for g in left:
            try:
                g.kill()
            except psutil.Error:
                pass
        psutil.wait_procs(left, timeout=20)
        self.sweep()
        return by

    # --- the pack --------------------------------------------------------------------

    def collect(self, tag):
        """More of the log than in the marathon: here nobody knows beforehand what failed."""
        game, kept = self.inst / "game", []

        def keep(path, name, head, tail):
            lines = path.read_text(errors="replace").splitlines()
            if len(lines) > head + tail:
                # Of the middle, the first errors with some lines more: what comes later is often only their result.
                middle, wanted = lines[head:-tail], set()
                for i, x in enumerate(middle):
                    if re.search(r"[/ \[](?:ERROR|FATAL)\b", x[:200]) and len(wanted) < 400:
                        wanted.update(range(i, min(i + 12, len(middle))))
                lines = [*lines[:head], "[... cut by the lab ...]", *(middle[i] for i in sorted(wanted)),
                         "[... cut by the lab ...]", *lines[-tail:]]
            (self.out / f"{tag}.{name}").write_text(clean("\n".join(x[:3000] for x in lines)) + "\n", encoding="utf-8")
            kept.append(name)

        def newest(folder, pattern):
            found = list(folder.glob(pattern)) if folder.is_dir() else []
            return max(found, key=lambda p: p.stat().st_mtime) if found else None
        for cand in (self.inst / "logs" / "latest.log", game / "logs" / "latest.log"):
            if cand.exists():
                keep(cand, "latest.log", 500, 2000)
                break
        if crash := newest(game / "crash-reports", "*.txt"):
            keep(crash, "crash-report.txt", 500, 300)
        if hs := newest(game, "hs_err_pid*.log"):
            keep(hs, "hs_err.log", 200, 60)
        return kept

    def look(self, tag):
        """One opening and what the Doctor says after it."""
        self.forget_games()
        out = {"game": self.play(tag)}
        out["kept"] = self.collect(tag)
        _, out["report"] = self.shard("doctor", self.id)
        mine, out["others"] = self.bin, {}
        for name, path in self.doctors.items():
            self.bin = path
            _, out["others"][name] = self.shard("doctor", self.id)
        self.bin = mine
        return out

    def newer_glfw(self):
        """GLFW of LWJGL 3.3.2, from Maven Central and with the SHA-1 that it publishes."""
        url = "https://repo1.maven.org/maven2/org/lwjgl/lwjgl-glfw/3.3.2/lwjgl-glfw-3.3.2-natives-linux.jar"
        with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "modpack-lab/1.0"}), timeout=60) as r:
            data = r.read()
        if hashlib.sha1(data).hexdigest() != "0766bb0e8e829598b1c8052fd8173c62af741c52":
            raise ValueError("lwjgl-glfw 3.3.2 is not the expected one")
        out = self.data.parent / "libglfw-3.3.2.so"
        out.write_bytes(zipfile.ZipFile(io.BytesIO(data)).read("linux/x64/org/lwjgl/glfw/libglfw.so"))
        return out

    def wants_newer_opengl(self, t):
        log = self.out / "try1.latest.log"
        return t["game"]["world"] != "world" and log.exists() and re.search(
            r"GLFW error 65543|GLSL 4\.60 is not supported", log.read_text(errors="replace"))

    def run(self):
        result = {k: self.pack[k] for k in ("slug", "version_number", "sha1", "half", "downloads")}
        result.update(os="windows" if WINDOWS else "linux", schema=2, tries=[])

        def save():
            (self.out / "result.json").write_text(json.dumps(clean(result), indent=1, ensure_ascii=False), encoding="utf-8")
        try:
            shutil.rmtree(self.out, ignore_errors=True)
            self.out.mkdir(parents=True)
            result["install"] = self.install()
            save()
            if not result["install"]["ok"]:
                return
            result["ids"] = {p.name: damage.told(p, self.loader) for p in (self.inst / "game" / "mods").glob("*.jar")}
            result["mods"] = self.mods()
            options = self.inst / "game" / "options.txt"
            result["lang"] = re.findall(r"(?m)^lang:(.*)$", options.read_text(errors="replace")) if options.exists() else []
            sync = marathon.sync
            sync(self.inst, self.work / "clean")
            # Until two agree: a failure that is chance is not one of the pack.
            for n in (1, 2, 3):
                if n == 2 and not WINDOWS and self.wants_newer_opengl(result["tries"][0]):
                    # The Mesa of the machine says 4.5; any graphics card of today says 4.6. That try is not counted.
                    self.env.update(MESA_GL_VERSION_OVERRIDE="4.6", MESA_GLSL_VERSION_OVERRIDE="460")
                    result["opengl_46"] = result["tries"].pop()
                if n == 2 and "Failed to load agent library" in (result["tries"][0]["game"].get("attach_error") or ""):
                    # This game does not let the probe in once it is open: it comes in with it. Not counted either.
                    self.env["JAVA_TOOL_OPTIONS"] = f"-javaagent:{self.probe / 'probe.jar'}={self.eyes}"
                    result["probe_from_the_start"] = result["tries"].pop()
                if n > 1:
                    sync(self.work / "clean", self.inst)
                t = self.look(f"try{n}")
                result["tries"].append(t)
                g = t["game"]
                print(f"  try {n}: menu={g['menu']} {g.get('menu_seconds')}s world={g['world']} {g.get('world_seconds')}s {g['peak_mb']}MB", flush=True)
                if t["game"]["world"] == "world":
                    _, t["plan"] = self.shard("doctor", self.id, "--auto", "--dry-run")
                save()
                good = [x["game"]["world"] == "world" for x in result["tries"]]
                if good == [True] or sum(good) == 2 or good.count(False) == 2 and len(good) >= 2:
                    break
            result["opens"] = good.count(True) > good.count(False)
            if not result["opens"]:
                # A person opens it again: some mods finish their own installation and ask for it. And who
                # installs a map opens its world, instead of creating one.
                result["own_world"] = self.own_world = any((self.work / "clean").glob("**/saves/*/level.dat"))
                if self.own_world:
                    sync(self.work / "clean", self.inst)
                result["again"] = self.look("again")
                self.own_world = False
                result["opens"] = result["again"]["game"]["world"] == "world"
                save()
            lost = all(x["game"]["world"] == "lab_lost" for x in result["tries"] if x["game"]["world"] != "world")
            if result["opens"] or lost or time.time() > self.deadline:
                return
            # What the Doctor offers to whoever finds it broken, and then, from a clean copy, whether it was memory.
            result["rounds"], state = self.repair("doctor", MENU_LIMIT, "failed")
            result["opens_after_fix"] = state == "menu"
            save()
            if time.time() > self.deadline + 1800:
                return
            sync(self.work / "clean", self.inst)
            self.forget_games()
            self.shard("instance", "set", self.id, "memory-mb", "8192")
            result["with_8_gb"] = self.play("mem8")
            logs = [self.out / x for x in ("try1.hs_err.log", "try1.latest.log")]
            if not WINDOWS and any(x.exists() and re.search(r"C  \[libglfw\.so|stack smashing detected", x.read_text(errors="replace")) for x in logs):
                # Only to know the reason, like the one with 8 GB: the library of the window that fails with more than
                # 1024 open files is changed for the next version of the same library.
                sync(self.work / "clean", self.inst)
                self.forget_games()
                self.env["JDK_JAVA_OPTIONS"] = f"-Dorg.lwjgl.glfw.libname={self.newer_glfw()}"
                result["with_newer_glfw"] = self.play("glfw")
                del self.env["JDK_JAVA_OPTIONS"]
        except Exception:  # noqa: BLE001
            result["error"] = traceback.format_exc()[-3000:]
        finally:
            if not WINDOWS:
                r = subprocess.run("sudo -n dmesg 2>/dev/null | grep -i 'killed process' | tail -3", shell=True, capture_output=True, text=True)
                result["killed_by_system"] = [re.sub(r"\S*UID\S*", "", x) for x in r.stdout.splitlines()]
            save()
            for d in (self.data / "instances", self.data / "backups", self.work):
                shutil.rmtree(d, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--shard", required=True)
    ap.add_argument("--probe", required=True, help="the folder that probe/build.sh wrote")
    ap.add_argument("--doctors", help="a folder with other versions of Shard")
    ap.add_argument("--data", required=True, help="a folder of its own")
    ap.add_argument("--out", required=True)
    ap.add_argument("--minutes", type=int, default=60, help="after this, nothing more than the tries")
    ap.add_argument("slug")
    args = ap.parse_args()
    packs = {}
    for plan in (HERE.parent / "modpack-marathon" / "plan.json", HERE / "plan.json"):
        if plan.exists():
            packs.update({p["slug"]: p for p in json.loads(plan.read_text(encoding="utf-8"))["packs"]})
    Player(args, packs[args.slug]).run()


if __name__ == "__main__":
    main()
