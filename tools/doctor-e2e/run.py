#!/usr/bin/env python3
"""End-to-end bench of the doctor: does the game open again after the fix?

For each case in `cases/<name>.json` it plays the part of the player with the Shard CLI and
a real game without a screen (Xvfb):

1. builds the instance with real mods from Modrinth and breaks it as the case says;
2. opens the game and checks that it does close (or, in a control, that it does not);
3. runs `shard doctor` and keeps what it says;
4. applies the fixes with `shard doctor --auto` and opens the game again, up to three rounds;
5. writes `<out>/<name>/`: `result.json`, the log and the reports of the first crash
   (anonymized) and the skeleton jars, ready for `core/tests/doctor_e2e/`.

    python3 -I tools/doctor-e2e/run.py --shard target/debug/shard --data ~/.cache/shard-e2e \
        --out target/doctor-e2e [case ...]

It needs a network (Modrinth, Mojang, loaders), a display and `wmctrl` with a window manager.
The format of a case is in `tools/doctor-e2e/README.md`.
"""

import argparse
import glob
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time
import traceback
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "doctor-corpus"))
import anonimizar  # noqa: E402
import generar  # noqa: E402

CASES = HERE / "cases"
MENU = re.compile(
    r"sound engine started|openal initialized|created: .*(?:atlas/gui|gui\.png-atlas)|starting up soundsystem", re.I)
# Forge and NeoForge show their error screen after the sound engine has started.
LOAD_ERROR = re.compile(
    r"loadingerrorscreen|failed to complete lifecycle event|mod loading (?:has failed|failures have occurred)"
    r"|loading errors encountered|missing or unsupported mandatory|cowardly refusing to send event", re.I)
IN_WORLD = re.compile(r"joined the game|logged in with entity id", re.I)
MAX_ROUNDS = 3


class Lab:
    def __init__(self, args):
        self.shard_bin = str(Path(args.shard).resolve())
        self.data = Path(args.data).expanduser().resolve()
        self.out = Path(args.out).resolve()
        self.timeout = args.timeout
        self.grace = args.grace
        generar.SHARD = self.shard_bin
        generar.DATA = self.data

    # --- shard ---------------------------------------------------------------------------

    def env(self, extra=None):
        e = dict(os.environ, SHARD_DATA_DIR=str(self.data), LC_ALL="C.UTF-8", LANG="C.UTF-8",
                 ALSOFT_DRIVERS="null", LIBGL_ALWAYS_SOFTWARE="1")
        e.update(extra or {})
        return e

    def shard(self, *args, timeout=1800, extra=None):
        return subprocess.run([self.shard_bin, *args], env=self.env(extra), capture_output=True,
                              text=True, timeout=timeout)

    def shard_json(self, *args, **kw):
        r = self.shard("--json", *args, **kw)
        lines = [l for l in r.stdout.splitlines() if l.strip()]
        for text in (r.stdout, lines[-1] if lines else ""):
            try:
                return json.loads(text)
            except ValueError:
                continue
        return {"_error": (r.stderr or r.stdout)[-2000:], "_code": r.returncode}

    def ensure_account(self):
        if "LabPlayer" not in self.shard("account", "list").stdout:
            self.shard("account", "add-offline", "LabPlayer")

    # --- the instance --------------------------------------------------------------------

    def instance_dir(self, name):
        return self.data / "instances" / name

    def build(self, case):
        name = "e2e-" + hashlib.sha1(case["name"].encode()).hexdigest()[:10]
        shutil.rmtree(self.instance_dir(name), ignore_errors=True)
        args = ["instance", "create", name, "--mc", case["mc"], "--loader", case["loader"]]
        if case.get("loader_version"):
            args += ["--loader-version", case["loader_version"]]
        made = self.shard_json(*args, timeout=900)
        if made.get("id") != name:
            raise RuntimeError(f"instance create: {made}")
        game = self.instance_dir(name) / "game"
        mods = game / "mods"
        mods.mkdir(parents=True, exist_ok=True)
        (game / "options.txt").write_text(
            "onboardAccessibility:false\nskipMultiplayerWarning:true\ntutorialStep:none\n"
            "pauseOnLostFocus:false\nrenderDistance:2\nmaxFps:30\n")
        for m in case.get("mods", []):
            if "dir" in m or "jar" in m:
                self.local_jar(m, mods)
                continue
            url, fname = generar.resolve(m, case["mc"], case["loader"])
            dest = mods / (m.get("as") or fname)
            generar.download(url, dest)
            # What that mod needs and is not what the case is about.
            for dep in self.required_by(url) if m.get("with_required") else []:
                dep_url, dep_name = generar.resolve({"p": dep}, case["mc"], case["loader"])
                generar.download(dep_url, mods / dep_name)
            if m.get("strip_deps"):
                generar.strip_fabric_deps(dest)
            if m.get("truncate"):
                data = dest.read_bytes()
                dest.write_bytes(data[: len(data) // 3])
            if m.get("disabled"):
                dest.rename(dest.with_name(dest.name + ".disabled"))
        for key, value in case.get("set", {}).items():
            value = str(value)
            if key == "java-path" and not value.startswith("/"):
                value = self.java(int(value))
            r = self.shard("instance", "set", name, key, "--", value)
            if r.returncode:
                raise RuntimeError(f"instance set {key}: {r.stderr[-500:]}")
        # Installs the game, the loader and Java, without opening anything.
        r = self.shard("launch", name, "--print", "--account", "LabPlayer")
        if r.returncode:
            raise RuntimeError(f"install: {(r.stderr or r.stdout)[-1500:]}")
        if case.get("world"):
            self.make_world(case, game)
        if case.get("open_world") or case.get("game_args"):
            self.wrap_java(name, case, r.stdout)
        # A first game that works: configuration files as the mods write them.
        if case.get("warm_up"):
            res = self.play(name, case, "warm-up", {})
            if res["state"] != "menu":
                raise RuntimeError(f"the warm-up game did not reach the menu: {res}")
            for old in [*game.glob("crash-reports/*"), *game.glob("hs_err*")]:
                old.unlink()
        for f in case.get("files", []):
            self.damage(f, game)
        for f in case.get("shared_files", []):
            self.damage(f, self.data)
        return name

    @staticmethod
    def required_by(url):
        """The projects that a Modrinth version declares as required, from the URL of its file."""
        version = generar.api("/version/" + url.split("/versions/")[1].split("/")[0])
        return [d["project_id"] for d in version["dependencies"]
                if d["dependency_type"] == "required" and d["project_id"]]

    def replay(self, case):
        """A public report: its text goes where the game would have left it."""
        dest = self.out / case["name"]
        shutil.rmtree(dest, ignore_errors=True)
        dest.mkdir(parents=True)
        name = "e2e-" + hashlib.sha1(case["name"].encode()).hexdigest()[:10]
        shutil.rmtree(self.instance_dir(name), ignore_errors=True)
        args = ["instance", "create", name, "--mc", case["mc"], "--loader", case["loader"]]
        if case.get("loader_version"):
            args += ["--loader-version", case["loader_version"]]
        self.shard_json(*args, timeout=900)
        inst = self.instance_dir(name)
        started = int(time.time()) - 60
        (inst / ".last_launch.json").write_text(json.dumps(
            {"started_at": started, "pid": 999999, "running": False, "ended_at": started + 30}))
        places = {"latest.log": inst / "logs" / "latest.log",
                  "crash-report.txt": inst / "game" / "crash-reports" / "crash-client.txt",
                  "hs_err.log": inst / "game" / "hs_err_pid999999.log"}
        for file, text in case["files_text"].items():
            places[file].parent.mkdir(parents=True, exist_ok=True)
            places[file].write_text(text)
        self.collect(case, name, dest)
        result = {"case": case["name"], "family": case["family"], "control": False, "replay": True,
                  "first": {"state": "report"}, "as_designed": True, "mods_before": [], "rounds": [],
                  "opens_after_fix": None, "report": self.shard_json("doctor", name, timeout=300)}
        (dest / "result.json").write_text(json.dumps(result, indent=1, ensure_ascii=False))
        shutil.rmtree(inst, ignore_errors=True)
        return result

    def java(self, major):
        self.shard("java", "install", str(major))
        found = self.shard_json("java", "find", str(major))
        if "path" not in found:
            raise RuntimeError(f"no Java {major}: {found}")
        return found["path"]

    def local_jar(self, m, mods):
        """A made-up mod: `jar` is its file name and `entries` its text files."""
        import zipfile
        dest = mods / m["jar"]
        with zipfile.ZipFile(dest, "w") as z:
            for path, text in m.get("entries", {}).items():
                z.writestr(path, text if isinstance(text, str) else json.dumps(text))

    def damage(self, f, base):
        """`path` can be a glob. `text`, `hex`, `delete`, `truncate` (part that stays),
        `garbage` (that many zero bytes), `replace` ([from, to])."""
        paths = [Path(p) for p in glob.glob(str(base / f["path"]), recursive=True)]
        if not paths:
            if not any(k in f for k in ("text", "hex", "garbage")) or "*" in f["path"]:
                raise RuntimeError(f"nothing matches {f['path']}")
            paths = [base / f["path"]]
        for p in paths[: f.get("max", 1)]:
            p.parent.mkdir(parents=True, exist_ok=True)
            if "text" in f:
                p.write_text(f["text"])
            elif "hex" in f:
                p.write_bytes(bytes.fromhex(f["hex"]))
            elif "garbage" in f:
                p.write_bytes(b"\0" * f["garbage"])
            elif "truncate" in f:
                data = p.read_bytes()
                p.write_bytes(data[: int(len(data) * f["truncate"])])
            elif "replace" in f:
                p.write_text(p.read_text().replace(*f["replace"]))
            elif f.get("delete"):
                shutil.rmtree(p) if p.is_dir() else p.unlink()

    def make_world(self, case, game):
        """A world made by the game's own server, in `saves/world`."""
        cache = self.data.parent / "worlds" / case["mc"]
        if not (cache / "world" / "level.dat").exists():
            shutil.rmtree(cache, ignore_errors=True)
            cache.mkdir(parents=True)
            manifest = json.load(urllib.request.urlopen(
                "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json", timeout=60))
            url = next(v["url"] for v in manifest["versions"] if v["id"] == case["mc"])
            version = json.load(urllib.request.urlopen(url, timeout=60))
            urllib.request.urlretrieve(version["downloads"]["server"]["url"], cache / "server.jar")
            (cache / "eula.txt").write_text("eula=true\n")
            (cache / "server.properties").write_text(
                "online-mode=false\nserver-port=0\nlevel-type=flat\nspawn-protection=0\nmax-tick-time=-1\n")
            java = self.java(version.get("javaVersion", {}).get("majorVersion", 8))
            p = subprocess.Popen([java, "-Xmx1G", "-jar", "server.jar", "nogui"], cwd=cache,
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                 stderr=subprocess.STDOUT, text=True)
            for line in p.stdout:
                if "Done (" in line:
                    p.stdin.write("stop\n")
                    p.stdin.flush()
            p.wait(120)
        shutil.copytree(cache / "world", game / "saves" / "world", dirs_exist_ok=True)

    def wrap_java(self, name, case, printed):
        """Adds arguments of the game (Shard has no setting for them): a `java` that adds them."""
        m = re.search(r"(/\S+/bin/java)\b", printed)
        real = self.java(int(case["set"]["java-path"])) if case.get("set", {}).get("java-path") \
            else m and m.group(1)
        if not real:
            raise RuntimeError("the Java of the command was not found")
        extra = list(case.get("game_args", []))
        if case.get("open_world"):
            extra += ["--quickPlaySingleplayer", case["open_world"]]
        wrapper = self.data.parent / "wrappers" / name / "bin" / "java"
        wrapper.parent.mkdir(parents=True, exist_ok=True)
        quoted = " ".join(f"'{a}'" for a in extra)
        wrapper.write_text(
            f'#!/bin/bash\nfor a in "$@"; do\n  [ "$a" = "-version" ] && exec "{real}" "$@"\n'
            f'  [ "$a" = "-XshowSettings:properties" ] && exec "{real}" "$@"\ndone\n'
            f'exec "{real}" "$@" {quoted}\n')
        wrapper.chmod(0o755)
        self.shard("instance", "set", name, "java-path", "--", str(wrapper))

    # --- the game ------------------------------------------------------------------------

    def game_pids(self, name):
        marker = str(self.instance_dir(name))
        out = subprocess.run(["pgrep", "-af", "java"], capture_output=True, text=True).stdout
        pids = []
        for line in out.splitlines():
            pid, _, cmd = line.partition(" ")
            if marker in cmd and "java" in cmd.split(" ")[0]:
                pids.append(int(pid))
        return pids

    def close_windows(self):
        """What the player does with an error window: closes it."""
        out = subprocess.run(["wmctrl", "-l"], capture_output=True, text=True).stdout
        for line in out.splitlines():
            subprocess.run(["wmctrl", "-i", "-c", line.split()[0]], capture_output=True)

    def play(self, name, case, tag, extra_env):
        """Opens the game and says how it went: `menu` (it opened and stayed open), `closed`
        (it closed by itself), `error_screen` or `stuck`."""
        inst = self.instance_dir(name)
        log = inst / "logs" / "latest.log"
        if log.exists():
            log.unlink()
        started = time.time()
        want = IN_WORLD if case.get("open_world") else MENU
        env = dict(case.get("env", {}))
        env.update(extra_env)
        cli_log = open(self.out / case["name"] / f"{tag}-cli.txt", "wb")
        p = subprocess.Popen([self.shard_bin, "launch", name, "--account", "LabPlayer"],
                             env=self.env(env), stdout=cli_log, stderr=subprocess.STDOUT)
        state, ready_at, text = None, None, ""
        last_size, last_change = -1, time.time()
        kill = case.get("kill")
        limit = case.get("timeout", self.timeout)
        while time.time() - started < limit:
            if p.poll() is not None:
                state = "closed"
                break
            text = log.read_text(errors="replace") if log.exists() else ""
            if len(text) != last_size:
                last_size, last_change = len(text), time.time()
            if ready_at is None and want.search(text):
                ready_at = time.time()
            if kill and tag == "break" and re.search(kill["when"], text):
                time.sleep(kill.get("wait", 3))
                for pid in self.game_pids(name):
                    os.kill(pid, getattr(signal, kill["signal"]))
                kill = None
                continue
            if ready_at and time.time() - ready_at > case.get("grace", self.grace):
                state = "error_screen" if LOAD_ERROR.search(text) else "menu"
                break
            if ready_at is None and text and time.time() - last_change > case.get("quiet", 45):
                state = "error_screen" if LOAD_ERROR.search(text) or not MENU.search(text) else "stuck"
                break
            time.sleep(0.5)
        state = state or "stuck"
        seconds = round(time.time() - started)
        subprocess.run(["import", "-window", "root", str(self.out / case["name"] / f"{tag}.png")],
                       capture_output=True)
        closed_by = None
        if p.poll() is None:
            if state == "menu":
                self.shard("instance", "stop", name, timeout=150)
                closed_by = "stop"
            else:
                self.close_windows()
                closed_by = "window"
                try:
                    p.wait(20)
                except subprocess.TimeoutExpired:
                    closed_by = "SIGTERM"
                    for pid in self.game_pids(name):
                        os.kill(pid, signal.SIGTERM)
            try:
                p.wait(60)
            except subprocess.TimeoutExpired:
                closed_by = "SIGKILL"
                for pid in self.game_pids(name):
                    os.kill(pid, signal.SIGKILL)
                p.kill()
                p.wait()
        cli_log.close()
        try:
            record = json.loads((inst / ".last_launch.json").read_text())
        except (OSError, ValueError):
            record = None
        cli = (self.out / case["name"] / f"{tag}-cli.txt").read_text(errors="replace")
        return {"state": state, "seconds": seconds, "closed_by": closed_by, "cli_code": p.returncode,
                "never_started": not log.exists(), "record": record, "cli_tail": cli[-600:]}

    # --- the doctor ----------------------------------------------------------------------

    def mods_now(self, name):
        d = self.instance_dir(name) / "game" / "mods"
        return sorted(p.name for p in d.iterdir()) if d.is_dir() else []

    def run_case(self, case):
        if case.get("replay"):
            return self.replay(case)
        dest = self.out / case["name"]
        shutil.rmtree(dest, ignore_errors=True)
        dest.mkdir(parents=True)
        result = {"case": case["name"], "family": case["family"], "control": bool(case.get("control"))}
        name = self.build(case)
        result["mods_before"] = self.mods_now(name)
        first = self.play(name, case, "break", {})
        result["first"] = first
        broke = first["state"] != "menu"
        result["as_designed"] = broke != result["control"]
        self.collect(case, name, dest)
        # The doctor, as the player opens it after the notice.
        result["report"] = self.shard_json("doctor", name, timeout=300)
        rounds = []
        state = first["state"]
        while broke and state != "menu" and len(rounds) < MAX_ROUNDS:
            plan = self.shard_json("doctor", name, "--auto", timeout=900)
            applied = [r for r in plan.get("results", []) if r.get("ok")]
            step = {"plan": plan, "applied": len(applied), "mods_after": self.mods_now(name)}
            rounds.append(step)
            if not applied:
                break
            step["game"] = self.play(name, case, f"after-{len(rounds)}", {})
            state = step["game"]["state"]
        result["rounds"] = rounds
        result["opens_after_fix"] = state == "menu" if broke else None
        if result["control"]:
            result["plan"] = self.shard_json("doctor", name, "--auto", "--dry-run", timeout=900)
        (dest / "result.json").write_text(json.dumps(result, indent=1, ensure_ascii=False))
        # Shared files the case damaged: the next case must not see them.
        for f in case.get("shared_files", []):
            for p in glob.glob(str(self.data / f["path"]), recursive=True)[: f.get("max", 1)]:
                Path(p).unlink(missing_ok=True) if Path(p).is_file() else shutil.rmtree(p, ignore_errors=True)
        shutil.rmtree(self.instance_dir(name), ignore_errors=True)
        return result

    def collect(self, case, name, dest):
        """The first crash as the doctor sees it, in the format of `doctor_bench`."""
        inst = self.instance_dir(name)
        game = inst / "game"
        clean = lambda t: anonimizar.texto(t).replace("LabPlayer", "Player")  # noqa: E731
        for cand in (inst / "logs" / "latest.log", game / "logs" / "latest.log"):
            if cand.exists():
                (dest / "latest.log").write_text(
                    clean(generar.trim_log(cand.read_text(errors="replace"), 40, 400)))
                break
        crash = generar.newest(game / "crash-reports", lambda n: n.endswith(".txt"))
        if crash:
            (dest / "crash-report.txt").write_text(clean(crash.read_text(errors="replace")))
        hs = generar.newest(game, lambda n: n.startswith("hs_err_pid") and n.endswith(".log"))
        if hs:
            (dest / "hs_err.log").write_text(
                clean(generar.trim_log(hs.read_text(errors="replace"), 90, 60)))
        meta = json.loads((inst / "instance.json").read_text())
        java = meta.get("java") or {}
        mods = [{"file": f, "id": generar.mod_id(game / "mods" / f), "enabled": f.endswith(".jar")}
                for f in self.mods_now(name) if f.endswith((".jar", ".jar.disabled"))]
        (dest / "instancia.json").write_text(json.dumps({
            "mc": case["mc"], "loader": case["loader"],
            "loader_version": (meta.get("game") or {}).get("loader_version"),
            "memory_mb": java.get("memory_mb") or 4096, "total_memory_mb": 16384,
            "jvm_args": java.get("jvm_args") or [], "required_java": case.get("required_java"),
            "mods": mods}, indent=2, ensure_ascii=False) + "\n")
        generar.save_skeletons(game / "mods", dest)


def load_cases(wanted):
    cases = [json.loads(p.read_text()) for p in sorted(CASES.glob("*.json"))]
    unknown = set(wanted) - {c["name"] for c in cases}
    if unknown:
        sys.exit(f"unknown cases: {', '.join(sorted(unknown))}")
    return [c for c in cases if not wanted or c["name"] in wanted]


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--shard", default="target/debug/shard")
    ap.add_argument("--data", default="~/.cache/shard-e2e/data")
    ap.add_argument("--out", default="target/doctor-e2e")
    ap.add_argument("--timeout", type=int, default=240, help="seconds for a game to reach the menu")
    ap.add_argument("--grace", type=int, default=12, help="seconds it must stay open at the menu")
    ap.add_argument("--part", default="1/1", help="i/n: only that share of the cases")
    ap.add_argument("cases", nargs="*")
    args = ap.parse_args()
    lab = Lab(args)
    lab.out.mkdir(parents=True, exist_ok=True)
    lab.data.mkdir(parents=True, exist_ok=True)
    lab.ensure_account()
    i, n = map(int, args.part.split("/"))
    # The same Minecraft version together: its files are downloaded once.
    cases = sorted(load_cases(args.cases), key=lambda c: (c["mc"], c["loader"], c["name"]))
    size = -(-len(cases) // n)
    for case in cases[(i - 1) * size: i * size]:
        try:
            r = lab.run_case(case)
            print(f"{case['name']}: {r['first']['state']} as_designed={r['as_designed']}", flush=True)
        except Exception as e:  # noqa: BLE001: it is reported and the rest goes on
            d = lab.out / case["name"]
            d.mkdir(parents=True, exist_ok=True)
            (d / "error.txt").write_text(traceback.format_exc())
            print(f"{case['name']}: ERROR {e}", flush=True)


if __name__ == "__main__":
    main()
