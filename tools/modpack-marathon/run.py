#!/usr/bin/env python3
"""Plays one pack of the marathon: installs it, opens it untouched and then breaks it three times.

    python3 -I tools/modpack-marathon/run.py --shard target/debug/shard --data /tmp/marathon --out out <slug>

What is counted as opening, as a right cause and as a false accusation was written before the first
result, in README.md. It needs `psutil` and `pillow`; on Linux also a display and `wmctrl`. It uses
its own data folder and a made-up offline account, and only opens the client: no server, no EULA."""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
import traceback
from collections import Counter
from pathlib import Path

import psutil

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "modpack-lab"), str(HERE.parent / "doctor-corpus")]
import anonimizar  # noqa: E402
import damage  # noqa: E402
import lab  # noqa: E402

WINDOWS = os.name == "nt"
PLAYER = "LabPlayer"
MAX_ROUNDS = 3
CONTROL_LIMIT = 900
# The sound starts when the resources are loaded, right before the menu. Until Minecraft 1.12 it
# starts before the mods do, and then Forge says when they have finished.
SOUND = re.compile(r"sound engine started|openal initialized|starting up soundsystem|created: .*(?:atlas/gui|gui\.png-atlas)", re.I)
LEGACY = re.compile(r"has successfully loaded \d+ mods?", re.I)
# Error screens of the loaders: the process stays open, but nobody can play.
LOAD_ERROR = re.compile(
    r"loadingerrorscreen|failed to complete lifecycle event|mod loading (?:has failed|failures have occurred)"
    r"|loading errors encountered|cowardly refusing to send event|MissingModsException|DuplicateModsFoundException"
    r"|WrongMinecraftVersionException|LoaderExceptionModCrash|FormattedException|incompatible mods? (?:set|found)", re.I)


def clean(x):
    if isinstance(x, str):
        return anonimizar.texto(x).replace(PLAYER, "Player")
    if isinstance(x, dict):
        return {clean(k): clean(v) for k, v in x.items()}
    return [clean(v) for v in x] if isinstance(x, (list, tuple)) else x


def sync(src, dst):
    """Leaves `dst` like `src`, copying only what changed. The dates are kept: the Doctor reads them."""
    dst.mkdir(parents=True, exist_ok=True)
    want = {p.name: p for p in src.iterdir()}
    for p in list(dst.iterdir()):
        s = want.get(p.name)
        if s is None or s.is_dir() != p.is_dir():
            shutil.rmtree(p, ignore_errors=True) if p.is_dir() and not p.is_symlink() else p.unlink()
    for name, s in want.items():
        d = dst / name
        if s.is_dir():
            sync(s, d)
        else:
            a = s.stat()
            if not d.exists() or (d.stat().st_size, d.stat().st_mtime_ns) != (a.st_size, a.st_mtime_ns):
                shutil.copy2(s, d)


ROOT = (0x30, 0x50, 0xA0)  # The color that the workflow gives to the empty screen of Linux.


def window_of(game):
    """On Windows, where the biggest window of the game is. On Linux there is nothing else on the screen."""
    if not WINDOWS:
        return None
    import ctypes
    from ctypes import wintypes
    user32, boxes, pids = ctypes.windll.user32, [], {p.pid for p in game}

    def look(handle, _):
        pid, r = wintypes.DWORD(), wintypes.RECT()
        user32.GetWindowThreadProcessId(handle, ctypes.byref(pid))
        if pid.value in pids and user32.IsWindowVisible(handle) and user32.GetWindowRect(handle, ctypes.byref(r)):
            boxes.append((r.left, r.top, r.right, r.bottom))
        return True
    user32.EnumWindows(ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)(look), 0)
    boxes = [b for b in boxes if b[2] - b[0] > 200 and b[3] - b[1] > 100 and b[0] > -9000]
    return max(boxes, key=lambda b: (b[2] - b[0]) * (b[3] - b[1]), default=None)


def still_loading(game):
    """A loading screen is a flat color with a logo and a bar, the one of Mojang and those of the packs.
    The menu has a landscape or a picture behind."""
    try:
        from PIL import ImageGrab
        image = ImageGrab.grab(bbox=window_of(game)).convert("RGB").resize((160, 100), 0)
        colors = Counter(image.getpixel((x, y)) for x in range(160) for y in range(100))
        colors.pop(ROOT, None)
        return colors.most_common(1)[0][1] > 0.4 * sum(colors.values())
    except Exception:  # noqa: BLE001: without a picture, the log decides alone
        return False


def skip_update(game):
    """Essential, a mod of many packs, asks before the game whether to update, and waits. The player of
    the lab says «Skip Update»: the dark button at the left of the blue one."""
    try:
        from PIL import ImageGrab
        box = window_of(game)
        if WINDOWS and not box:
            return False
        image = ImageGrab.grab(bbox=box).convert("RGB")
        blue = [(x, y) for x in range(0, image.width, 2) for y in range(0, image.height, 2)
                if (lambda p: p[0] < 60 and 85 < p[1] < 130 and p[2] > 225)(image.getpixel((x, y)))]
        if not blue:
            return False
        x0, x1 = min(p[0] for p in blue), max(p[0] for p in blue)
        # The title has the same blue and is above: the button is the lowest thing.
        y1 = max(p[1] for p in blue)
        row = [p[0] for p in blue if p[1] >= y1 - 24]
        x0, width = min(row), max(row) - min(row)
        if not 60 < width < 400:
            return False
        x, y = x0 - width // 2 + (box[0] if box else 0), y1 - 18 + (box[1] if box else 0)
        if WINDOWS:
            import ctypes
            ctypes.windll.user32.SetCursorPos(x, y)
            for event in (2, 4):
                ctypes.windll.user32.mouse_event(event, 0, 0, 0, 0)
        else:
            subprocess.run(["xdotool", "mousemove", str(x), str(y), "sleep", "0.2", "click", "1"], capture_output=True)
        return True
    except Exception:  # noqa: BLE001
        return False

def screenshot(dest):
    try:
        from PIL import ImageGrab
        image = ImageGrab.grab().convert("RGB")
        image.thumbnail((640, 640))
        image.save(dest, quality=45)
    except Exception as e:  # noqa: BLE001
        dest.with_suffix(".txt").write_text(repr(e))


class Marathon:
    def __init__(self, args, pack):
        self.bin, self.pack = str(Path(args.shard).resolve()), pack
        self.data = Path(args.data).resolve() / "data"
        self.work = Path(args.data).resolve() / "work"
        self.out = Path(args.out).resolve() / pack["slug"]
        self.flat_menu = False
        self.deadline = time.time() + args.minutes * 60
        self.max_cases = args.cases
        for d in (self.data, self.work, self.out):
            d.mkdir(parents=True, exist_ok=True)
        self.env = dict(os.environ, SHARD_DATA_DIR=str(self.data), LC_ALL="C.UTF-8", LANG="C.UTF-8",
                        ALSOFT_DRIVERS="null", LIBGL_ALWAYS_SOFTWARE="1", GALLIUM_DRIVER="llvmpipe")

    # --- shard -----------------------------------------------------------------------

    def shard(self, *args, timeout=1800):
        """(code, JSON of the answer or the error)."""
        try:
            r = subprocess.run([self.bin, "--json", *map(str, args)], env=self.env, capture_output=True,
                               text=True, encoding="utf-8", errors="replace", timeout=timeout)
        except subprocess.TimeoutExpired:
            return -1, {"error": "lab_timeout", "message": f"not finished in {timeout} s"}
        for text in (r.stdout, *reversed(r.stdout.splitlines()), *reversed(r.stderr.splitlines())):
            try:
                value = json.loads(text)
                if isinstance(value, (dict, list)):
                    return r.returncode, value
            except ValueError:
                continue
        return r.returncode, {"error": "no_json", "message": (r.stderr or r.stdout)[-1500:]}

    @property
    def inst(self):
        return self.data / "instances" / self.id

    def java(self, major):
        self.shard("java", "install", major)
        code, found = self.shard("java", "find", major)
        if code or found.get("major") != major:
            raise RuntimeError(f"no Java {major}: {found}")
        return found["path"]

    # --- the game --------------------------------------------------------------------

    def game(self, root):
        """The processes of the game: the Java that Shard started."""
        found, marker = [], str(self.inst)
        for p in psutil.process_iter(["name", "cmdline", "ppid"]):
            try:
                if "java" in (p.info["name"] or "").lower() and any(marker in a for a in p.info["cmdline"] or []):
                    found.append(p)
            except psutil.Error:
                pass
        return found

    def close_windows(self, game):
        """What a player does with an error window: closes it."""
        if WINDOWS:
            for p in game:
                subprocess.run(["taskkill", "/PID", str(p.pid)], capture_output=True)
        else:
            out = subprocess.run(["wmctrl", "-l"], capture_output=True, text=True).stdout
            for line in out.splitlines():
                subprocess.run(["wmctrl", "-i", "-c", line.split()[0]], capture_output=True)

    def play(self, tag, limit):
        """Opens the game and says how it went: `menu` (it opened and stayed open), `closed` (it closed
        by itself), `error_screen` (open, with nothing to play) or `stuck` (the time was over)."""
        log = self.inst / "logs" / "latest.log"
        log.unlink(missing_ok=True)
        legacy = self.mc.startswith("1.") and int(self.mc.split(".")[1]) <= 12
        started, state, marker, peak = time.time(), None, None, 0
        size, changed, text = -1, time.time(), ""
        cpu, idle_since, skipped, flat = {}, None, 0, False
        with open(self.work / "cli.txt", "wb") as cli_log:
            p = subprocess.Popen([self.bin, "launch", self.id, "--account", PLAYER], env=self.env,
                                 stdout=cli_log, stderr=subprocess.STDOUT)
            while time.time() - started < limit:
                if p.poll() is not None:
                    state = "closed"
                    break
                now, game = time.time(), self.game(p.pid)
                busy = 0.0
                for g in game:
                    try:
                        m = g.memory_info()
                        peak = max(peak, getattr(m, "peak_wset", m.rss))
                        used = sum(g.cpu_times()[:2])
                        before, at = cpu.get(g.pid, (used, now))
                        busy += (used - before) / max(now - at, 0.1)
                        cpu[g.pid] = (used, now)
                    except psutil.Error:
                        pass
                if busy > 0.10 or not game:
                    idle_since = None
                elif idle_since is None:
                    idle_since = now
                if log.exists() and log.stat().st_size != size:
                    size, changed = log.stat().st_size, now
                    text = log.read_text(errors="replace")
                quiet, broken = now - changed, bool(LOAD_ERROR.search(text))
                if marker is None and (LEGACY if legacy else SOUND).search(text):
                    marker = now
                if broken and quiet > 20:
                    state = "error_screen"
                    break
                if marker and now - marker > 15 and (quiet > 15 or now - marker > 90):
                    # After two minutes of the same it is a menu with a flat color, and from then on it is
                    # known that this pack has one: the picture tells.
                    flat = still_loading(game)
                    if not flat or self.flat_menu or now - marker > 120:
                        self.flat_menu |= flat
                        state = "error_screen" if broken else "menu"
                        break
                # The loading screen of NeoForge moves behind that window: there the log is what stops.
                waits = (idle_since and now - idle_since > 6) or (text and quiet > 15)
                if marker is None and waits and skipped < 3 and skip_update(game):
                    skipped, idle_since, changed = skipped + 1, None, now
                # A window with an error does nothing; a game that loads is busy.
                if marker is None and text and quiet > 30 and idle_since and now - idle_since > 25:
                    state = "error_screen"
                    break
                time.sleep(2)
            state = state or "stuck"
            seconds = round((marker if state == "menu" else time.time()) - started)
            screenshot(self.out / f"{tag}.jpg")
            closed_by = None
            if p.poll() is None:
                game = self.game(p.pid)
                if state == "menu":
                    closed_by = "stop"
                    self.shard("instance", "stop", self.id, timeout=180)
                else:
                    closed_by = "window"
                    self.close_windows(game)
                    psutil.wait_procs(game, timeout=20)
                    if p.poll() is None and self.game(p.pid):
                        # With the button of Shard, which leaves no clue of its own for the Doctor.
                        closed_by = "stop"
                        self.shard("instance", "stop", self.id, timeout=180)
                try:
                    p.wait(30)
                except subprocess.TimeoutExpired:
                    closed_by = "killed"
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
        # Crash Assistant and the like stay open with files of the instance, and would be in the way later.
        left = self.game(p.pid)
        for g in left:
            try:
                g.kill()
            except psutil.Error:
                pass
        psutil.wait_procs(left, timeout=20)
        tail = (self.work / "cli.txt").read_text(errors="replace")[-1500:]
        return {"state": state, "seconds": seconds, "total_seconds": round(time.time() - started),
                "closed_by": closed_by, "skipped_update": skipped, "flat_menu": flat, "exit": p.returncode, "peak_mb": round(peak / 2**20),
                "started": log.exists(), "cli_tail": tail}

    # --- what is kept ----------------------------------------------------------------

    def collect(self, tag):
        """The log and the reports as the Doctor sees them, without names or personal paths."""
        game, kept = self.inst / "game", []

        def keep(path, name, head, tail):
            lines = path.read_text(errors="replace").splitlines()
            if len(lines) > head + tail:
                lines = [*lines[:head], "[... cut by the lab ...]", *lines[-tail:]]
            text = "\n".join(line[:3000] for line in lines)
            (self.out / f"{tag}.{name}").write_text(clean(text) + "\n", encoding="utf-8")
            kept.append(name)

        def newest(folder, pattern):
            found = list(folder.glob(pattern)) if folder.is_dir() else []
            return max(found, key=lambda p: p.stat().st_mtime) if found else None
        for cand in (self.inst / "logs" / "latest.log", game / "logs" / "latest.log"):
            if cand.exists():
                keep(cand, "latest.log", 60, 500)
                break
        if crash := newest(game / "crash-reports", "*.txt"):
            keep(crash, "crash-report.txt", 400, 200)
        if hs := newest(game, "hs_err_pid*.log"):
            keep(hs, "hs_err.log", 90, 60)
        return kept

    def forget_games(self):
        """No trace of earlier games: neither reports nor how the last one ended."""
        for old in [*self.inst.glob("game/crash-reports/*"), *self.inst.glob("game/hs_err*"),
                    *self.inst.glob("logs/*"), self.inst / ".last_launch.json"]:
            old.unlink(missing_ok=True) if not old.is_dir() else shutil.rmtree(old)

    def mods(self):
        folder = self.inst / "game" / "mods"
        return sorted(p.name for p in folder.iterdir() if p.is_file()) if folder.is_dir() else []

    def repair(self, tag, limit, state):
        """The part of the player: `shard doctor --auto` and open again, up to three times."""
        rounds = []
        while state != "menu" and len(rounds) < MAX_ROUNDS:
            code, plan = self.shard("doctor", self.id, "--auto")
            step = {"code": code, "plan": plan, "mods_after": self.mods()}
            step["applied"] = sum(bool(r.get("ok")) for r in plan.get("results", []))
            rounds.append(step)
            if not step["applied"]:
                break
            step["game"] = self.play(f"{tag}-after{len(rounds)}", limit)
            state = step["game"]["state"]
        return rounds, state

    # --- the pack --------------------------------------------------------------------

    def install(self):
        pack, out = self.pack, {}
        mrpack = self.work / "pack.mrpack"
        got = lab.fetch(pack["url"], mrpack)
        if got["sha1"] != pack["sha1"] or got["sha512"] != pack["sha512"]:
            raise RuntimeError("the pack is not the one of the sample: its hash changed")
        index = lab.read_index(mrpack)
        game = lab.declared_game(index)
        self.mc, self.loader = game[0], game[1]
        out.update(mc=game[0], loader=game[1], loader_version=game[2], files=len(index["files"]))
        self.shard("account", "add-offline", PLAYER)
        for attempt in (1, 2):
            started = time.time()
            shutil.rmtree(self.data / "instances", ignore_errors=True)
            code, r = self.shard("modpack", "install", pack["url"], "--name", pack["slug"], timeout=2400)
            stage = "files"
            if not code:
                self.id, out["warnings"] = r["instance"]["id"], r.get("warnings", [])
                code, r = self.shard("launch", self.id, "--print", "--account", PLAYER, timeout=2400)
                stage = "loader"
            out.update(attempts=attempt, seconds=round(time.time() - started), ok=not code)
            if not code:
                break
            out["error"] = {"stage": stage, **r}
            out["blame"] = lab.blame({"kind": r.get("error", ""), "cause": r.get("cause"), "message": str(
                r.get("message", "")) + str(r.get("detail", ""))}, stage, index, game)
        if out["ok"]:
            out["problems"] = lab.disk_problems(self.inst / "game", index, *lab.overrides_of(mrpack))[:20]
            profile = json.loads((self.data / "versions" / game[0] / f"{game[0]}.json").read_text())
            self.java_wanted = out["java"] = profile.get("javaVersion", {}).get("majorVersion", 8)
            out["mods"] = len([m for m in self.mods() if m.endswith(".jar")])
        return out

    def control(self):
        """The pack as it comes, with the memory that Shard gives by default."""
        first = self.play("control", CONTROL_LIMIT)
        out = {"first": first, "kept": self.collect("control"), "state": first["state"]}
        _, out["report"] = self.shard("doctor", self.id)
        out["mods"] = self.mods()
        if first["state"] == "menu":
            _, out["plan"] = self.shard("doctor", self.id, "--auto", "--dry-run")
            self.usual = first["seconds"]
            return out
        # It does not open as it comes. Again, in case it was only the first time; then the Doctor.
        out["again"] = self.play("control-again", CONTROL_LIMIT)
        if out["again"]["state"] == "menu":
            out["state"], out["report_first"] = "menu", out["report"]
            _, out["report"] = self.shard("doctor", self.id)
            _, out["plan"] = self.shard("doctor", self.id, "--auto", "--dry-run")
            self.usual = out["again"]["seconds"]
            return out
        sync(self.inst, self.work / "broken")
        out["rounds"], state = self.repair("control", CONTROL_LIMIT, out["again"]["state"])
        out["opens_after_fix"] = state == "menu"
        if state == "menu":
            self.base, self.usual = "repaired by the Doctor", out["rounds"][-1]["game"]["seconds"]
        else:
            # Is it only memory? This is not the Doctor: it tells apart what the pack needs.
            sync(self.work / "broken", self.inst)
            self.forget_games()
            self.shard("instance", "set", self.id, "memory-mb", "8192")
            out["with_8_gb"] = self.play("control-8gb", CONTROL_LIMIT)
            state = out["with_8_gb"]["state"]
            self.base, self.usual = "with 8 GB", out["with_8_gb"]["seconds"]
        out["usable"] = state == "menu"
        return out

    def damaged(self, number, planned):
        """One case: the first damage of its family that stops the game, and what the Doctor does."""
        case = {"family": planned, "planned": planned, "base": self.base, "tries": []}
        tag = f"case{number}"
        # Always more than what the pack needs without a damage.
        limit = max(240, min(3 * self.usual + 60, CONTROL_LIMIT), self.usual + 240)
        # The damages are chosen by looking at the folder, and the case before left it repaired.
        sync(self.work / "pristine", self.inst)

        def attempt(t, times=1):
            """Whether the damage stops the game, as many times in a row as it is asked."""
            sync(self.work / "pristine", self.inst)
            t["apply"](self.inst)
            for key, value in t.get("set", {}).items():
                value = self.java(value) if key == "java-path" else value
                code, r = self.shard("instance", "set", self.id, key, "--", value)
                if code:
                    raise RuntimeError(f"instance set {key}: {r}")
            case["mods_before"] = self.mods()
            for _ in range(times):
                self.forget_games()
                game = self.play(tag, limit)
                case["tries"].append({"what": t["what"], "game": game})
                if game["state"] == "menu":
                    return False
            return True

        names = damage.ORDER[damage.ORDER.index(planned):] + damage.ORDER[: damage.ORDER.index(planned)]
        hit = None
        for family in [planned] + [f for f in names if f not in self.pack["damages"] and f not in self.used]:
            case["family"] = family
            if family == "cut_config":
                files = damage.config_candidates(self.mods_of_pack, self.work / "pristine")
                if not files:
                    continue
                # All at once, and then by halves, to find one that stops the game by itself.
                t = damage.cut_config(self.mods_of_pack, files)
                hit = t if attempt(t) else None
                while hit and len(files) > 1:
                    half = files[: len(files) // 2]
                    if attempt(damage.cut_config(self.mods_of_pack, half)):
                        files = half
                    else:
                        files = files[len(files) // 2:]
                if hit:
                    # What is measured is that one alone.
                    hit = damage.cut_config(self.mods_of_pack, files)
                    hit = hit if attempt(hit, 2) else None
                break
            for t in damage.FAMILIES[family](self.mods_of_pack, self.work):
                # Twice: a game that fails once by chance is not a damage.
                if attempt(t, 2):
                    hit = t
                    break
            if case["tries"]:
                break
        self.used.add(case["family"])
        case["breaks"] = bool(hit)
        if not hit:
            return case
        first = case["tries"][-1]["game"]
        case.update(what=hit["what"], truth=hit["truth"], first=first, kept=self.collect(tag))
        _, case["report"] = self.shard("doctor", self.id)
        case["rounds"], state = self.repair(tag, limit, first["state"])
        case["opens_after_fix"] = state == "menu"
        shutil.rmtree(self.data / "backups", ignore_errors=True)
        return case

    def run(self):
        result = {k: self.pack[k] for k in ("slug", "version_number", "sha1", "half", "downloads")}
        result.update(os="windows" if WINDOWS else "linux", schema=1, cases=[])

        def save():
            (self.out / "result.json").write_text(json.dumps(clean(result), indent=1, ensure_ascii=False), encoding="utf-8")
        try:
            result["install"] = self.install()
            save()
            if not result["install"]["ok"]:
                return
            result["ids"] = {p.name: damage.told(p, self.loader) for p in (self.inst / "game" / "mods").glob("*.jar")}
            self.base = "as it comes"
            result["control"] = control = self.control()
            save()
            print(f"control: {control['first']['state']} in {control['first']['seconds']} s, "
                  f"{control['first']['peak_mb']} MB", flush=True)
            if control["state"] != "menu" and not control.get("usable"):
                result["cases_skipped"] = "the untouched pack does not open"
                return
            self.forget_games()
            shutil.rmtree(self.data / "backups", ignore_errors=True)
            shutil.rmtree(self.work / "broken", ignore_errors=True)
            sync(self.inst, self.work / "pristine")
            self.used = set()
            self.mods_of_pack = damage.Pack(self.pack["slug"], self.mc, self.loader,
                                            self.inst / "game" / "mods", self.java_wanted, lab)
            for i, family in enumerate(self.pack["damages"][: self.max_cases], 1):
                if time.time() > self.deadline:
                    result["cases_skipped"] = f"no time left from case {i}"
                    break
                # It stays like this if the machine is cut in the middle.
                result["cases"].append({"family": family, "planned": family, "error": "cut by the time limit"})
                save()
                try:
                    result["cases"][-1] = self.damaged(i, family)
                except Exception:  # noqa: BLE001: it is recorded and the rest goes on
                    result["cases"][-1]["error"] = traceback.format_exc()[-3000:]
                save()
        except Exception:  # noqa: BLE001
            result["error"] = traceback.format_exc()[-3000:]
        finally:
            save()


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--shard", default="target/debug/shard")
    ap.add_argument("--data", required=True, help="an empty folder of its own")
    ap.add_argument("--out", default="target/modpack-marathon")
    ap.add_argument("--minutes", type=int, default=290, help="no new case starts after this")
    ap.add_argument("--cases", type=int, default=3, help="how many of the damages of the plan")
    ap.add_argument("--trial", help="families with commas, to try the lab with a pack outside the sample")
    ap.add_argument("slug")
    args = ap.parse_args()
    packs = {p["slug"]: p for p in json.loads((HERE / "plan.json").read_text())["packs"]}
    if args.trial and args.slug not in packs:
        every = json.loads((HERE.parent / "modpack-lab" / "packs.json").read_text())["packs"]
        packs = {p["slug"]: {**p, "half": "trial", "damages": args.trial.split(",")} for p in every}
    Marathon(args, packs[args.slug]).run()


if __name__ == "__main__":
    main()
