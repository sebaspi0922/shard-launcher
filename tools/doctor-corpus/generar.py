#!/usr/bin/env python3
"""Generates real cases for the doctor corpus: builds deliberately broken instances
with the Shard CLI, launches them (in Xvfb if `DISPLAY` is set) and saves the log, the
crash report and the mod list, anonymized, in `core/tests/doctor_corpus/`.

Uso:
    SHARD=target/debug/shard DATA=~/.cache/shard-bench/data \
    DISPLAY=:77 python3 -I tools/doctor-corpus/generar.py [caso ...]

Without arguments it generates all the cases in `casos.json` that do not exist yet.
It needs network access (Modrinth, Mojang, loaders). `esperado.json` comes from the case;
the script does not look at what the doctor says.

Each mod is saved in `<caso>/mods/` as a skeleton jar (only what the doctor reads).
`--esqueletos [caso ...]` rebuilds them for the cases that already exist, without
launching the game, using the jars in the download cache.
"""

import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import anonimizar  # noqa: E402

REPO = HERE.parent.parent
CORPUS = REPO / "core" / "tests" / "doctor_corpus"
SHARD = os.environ.get("SHARD", str(REPO / "target" / "debug" / "shard"))
DATA = Path(os.path.expanduser(os.environ.get("DATA", "~/.cache/shard-bench/data")))
UA = "shard-doctor-bench/0.1 (github.com/sebaspi0922/shard-launcher)"
TIMEOUT = int(os.environ.get("TIMEOUT", "150"))


def shard(*args, timeout=None, check=True):
    env = dict(os.environ, SHARD_DATA_DIR=str(DATA), LC_ALL="C.UTF-8", LANG="C.UTF-8")
    return subprocess.run(
        [SHARD, *args], env=env, capture_output=True, text=True, timeout=timeout, check=check
    )


def api(path):
    req = urllib.request.Request("https://api.modrinth.com/v2" + path, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)


def resolve(mod, mc, loader):
    """`mod`: {"p": slug, "v": exact number?, "mc": version?, "loader": loader?}."""
    p = mod["p"]
    q = {
        "game_versions": json.dumps([mod.get("mc", mc)]),
        "loaders": json.dumps([mod.get("loader", loader)]),
    }
    if "v" in mod:
        q = {}
    versions = api(f"/project/{p}/version?" + urllib.parse.urlencode(q))
    if "v" in mod:
        versions = [v for v in versions if v["version_number"] == mod["v"]]
    if not versions:
        raise ValueError(f"no version of {p} for {mod} ({mc} {loader})")
    v = versions[0]
    f = next((f for f in v["files"] if f["primary"]), v["files"][0])
    return f["url"], f["filename"]


def download(url, dest):
    cache = DATA.parent / "jars" / Path(urllib.parse.urlparse(url).path).name
    if not cache.exists():
        cache.parent.mkdir(parents=True, exist_ok=True)
        req = urllib.request.Request(url, headers={"User-Agent": UA})
        with urllib.request.urlopen(req, timeout=120) as r:
            cache.write_bytes(r.read())
    shutil.copy(cache, dest)


def mod_id(jar):
    """Mod id according to its metadata (Fabric, Quilt, Forge, NeoForge)."""
    try:
        with zipfile.ZipFile(jar) as z:
            names = set(z.namelist())
            if "fabric.mod.json" in names:
                return json.loads(z.read("fabric.mod.json").decode("utf-8", "replace"), strict=False)["id"]
            if "quilt.mod.json" in names:
                return json.loads(z.read("quilt.mod.json"))["quilt_loader"]["id"]
            for toml in ("META-INF/neoforge.mods.toml", "META-INF/mods.toml"):
                if toml in names:
                    m = re.search(r'modId\s*=\s*"([^"]+)"', z.read(toml).decode("utf-8", "replace"))
                    if m:
                        return m.group(1)
    except (zipfile.BadZipFile, KeyError, ValueError, OSError):
        return None
    return None


def strip_fabric_deps(jar):
    """Removes `depends` from fabric.mod.json: simulates a mod "forced" to another version."""
    tmp = jar.with_suffix(".tmp")
    with zipfile.ZipFile(jar) as src, zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as dst:
        for item in src.infolist():
            data = src.read(item.filename)
            if item.filename == "fabric.mod.json":
                meta = json.loads(data.decode("utf-8"), strict=False)
                meta.pop("depends", None)
                meta.pop("breaks", None)
                data = json.dumps(meta).encode()
            dst.writestr(item, data)
    tmp.replace(jar)


# What `core/src/doctor/metadata.rs` reads from each format.
FABRIC_KEYS = ("schemaVersion", "id", "version", "name", "provides", "depends", "breaks",
               "conflicts", "jars")
QUILT_KEYS = ("group", "id", "version", "provides", "depends", "breaks", "jars")
MAX_NESTING = 3


def _slim_json(data, keep):
    try:
        meta = json.loads(data.decode("utf-8", "replace"), strict=False)
    except ValueError:
        return data
    if keep is QUILT_KEYS:
        q = meta.get("quilt_loader", {})
        slim = {k: q[k] for k in keep if k in q}
        if "name" in q.get("metadata", {}):
            slim["metadata"] = {"name": q["metadata"]["name"]}
        return json.dumps({"quilt_loader": slim}).encode()
    return json.dumps({k: meta[k] for k in keep if k in meta}).encode()


def _put(dst, name, data):
    """Entry with a fixed date: the same jar always gives the same skeleton."""
    info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
    info.compress_type = zipfile.ZIP_DEFLATED
    dst.writestr(info, data)


def skeleton(data, depth=0):
    """Minimal jar with what the doctor reads: metadata, nested jars (also as
    skeletons) and an empty class per package. A broken zip stays broken."""
    import io
    try:
        src = zipfile.ZipFile(io.BytesIO(data))
        names = src.namelist()
    except (zipfile.BadZipFile, OSError):
        return data[:64]
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as dst:
        nested = []
        for name in names:
            raw = src.read(name) if not name.endswith("/") else b""
            if name == "fabric.mod.json":
                _put(dst, name, _slim_json(raw, FABRIC_KEYS))
                try:
                    meta = json.loads(raw.decode("utf-8", "replace"), strict=False)
                    nested += [j["file"] for j in meta.get("jars", []) if "file" in j]
                except ValueError:
                    pass
            elif name == "quilt.mod.json":
                _put(dst, name, _slim_json(raw, QUILT_KEYS))
                try:
                    meta = json.loads(raw.decode("utf-8", "replace"), strict=False)
                    nested += [j for j in meta.get("quilt_loader", {}).get("jars", [])
                               if isinstance(j, str)]
                except ValueError:
                    pass
            elif name in ("META-INF/mods.toml", "META-INF/neoforge.mods.toml"):
                _put(dst, name, raw)
            elif name == "META-INF/jarjar/metadata.json":
                _put(dst, name, raw)
                try:
                    nested += [j["path"] for j in json.loads(raw).get("jars", []) if "path" in j]
                except ValueError:
                    pass
            elif name == "META-INF/MANIFEST.MF":
                keep = [l for l in raw.decode("utf-8", "replace").splitlines()
                        if l.startswith("Implementation-Version:")]
                _put(dst, name, "\n".join(keep) + "\n")
        packages = sorted({"/".join(n.split("/")[:3]) for n in names
                           if n.endswith(".class") and not n.startswith("META-INF/")
                           and n.count("/") >= 3})
        for p in packages:
            _put(dst, p + "/_.class", b"")
        if depth < MAX_NESTING:
            for n in sorted(set(nested)):
                if n in names:
                    _put(dst, n, skeleton(src.read(n), depth + 1))
    return out.getvalue()


def save_skeletons(mods_dir, dest):
    """Copies the jars in `mods_dir` as skeletons into `dest/mods/`."""
    out = dest / "mods"
    shutil.rmtree(out, ignore_errors=True)
    for p in sorted(mods_dir.iterdir()) if mods_dir.is_dir() else []:
        if p.name.endswith(".jar") or p.name.endswith(".jar.disabled"):
            out.mkdir(parents=True, exist_ok=True)
            (out / p.name).write_bytes(skeleton(p.read_bytes()))


def instance_dir(name):
    return DATA / "instances" / name


def kill_game(name):
    marker = str(instance_dir(name))
    out = subprocess.run(["pgrep", "-af", "java"], capture_output=True, text=True).stdout
    for line in out.splitlines():
        pid, _, cmd = line.partition(" ")
        if marker in cmd:
            try:
                os.kill(int(pid), signal.SIGKILL)
            except ProcessLookupError:
                pass


def newest(dir_, pred):
    if not dir_.is_dir():
        return None
    files = [p for p in dir_.iterdir() if p.is_file() and pred(p.name)]
    return max(files, key=lambda p: p.stat().st_mtime) if files else None


def trim_log(text, head=12, tail=220):
    lines = text.splitlines()
    if len(lines) <= head + tail:
        return text
    return "\n".join(lines[:head] + ["[... recortado ...]"] + lines[-tail:]) + "\n"


def build(case):
    name = "bench-" + hashlib.sha1(case["name"].encode()).hexdigest()[:10]
    mc, loader = case["mc"], case["loader"]
    shutil.rmtree(instance_dir(name), ignore_errors=True)
    args = ["--json", "instance", "create", name, "--mc", mc, "--loader", loader]
    if case.get("loader_version"):
        args += ["--loader-version", case["loader_version"]]
    assert json.loads(shard(*args, timeout=900).stdout)["id"] == name
    game = instance_dir(name) / "game"
    mods = game / "mods"
    mods.mkdir(parents=True, exist_ok=True)
    for m in case.get("mods", []):
        url, fname = resolve(m, mc, loader)
        dest = mods / (m.get("as") or fname)
        download(url, dest)
        if m.get("strip_deps"):
            strip_fabric_deps(dest)
        if m.get("truncate"):
            data = dest.read_bytes()
            dest.write_bytes(data[: len(data) // 3])
    for f in case.get("files", []):
        path = game / f["path"]
        path.parent.mkdir(parents=True, exist_ok=True)
        if "hex" in f:
            path.write_bytes(bytes.fromhex(f["hex"]))
        else:
            path.write_text(f["text"])
    for key, value in case.get("set", {}).items():
        if key == "java-path" and not value.startswith("/"):
            # «java-path: 17» → la Java 17 gestionada por Shard.
            shard("java", "install", value, timeout=900, check=False)
            found = shard("java", "find", value, "--json", check=False).stdout
            value = json.loads(found)["path"] if found.strip().startswith("{") else value
        shard("instance", "set", name, key, "--", value)
    # Installs everything before timing.
    shard("launch", name, "--print", timeout=1800, check=False)
    return name


def run(case):
    name = build(case)
    env = dict(os.environ, SHARD_DATA_DIR=str(DATA), LC_ALL="C.UTF-8", LANG="C.UTF-8")
    started = time.time()
    proc = subprocess.Popen([SHARD, "launch", name], env=env, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL)
    # If it reaches the main menu (GUI atlas created) there was no crash at startup:
    # wait a bit longer in case it falls right after and cut.
    log = instance_dir(name) / "logs" / "latest.log"
    deadline = started + case.get("timeout", TIMEOUT)
    # If the log stops growing without reaching the menu, the loader is showing
    # its error window (Fabric, Forge): that is also a crash.
    crashed, ready_at = False, None
    last_size, last_change = -1, time.time()
    while time.time() < deadline:
        if proc.poll() is not None:
            crashed = True
            break
        text = log.read_text(errors="replace") if log.exists() else ""
        if len(text) != last_size:
            last_size, last_change = len(text), time.time()
        if ready_at is None and "gui.png-atlas" in text:
            ready_at = time.time()
        if ready_at and time.time() - ready_at > 15:
            break
        if ready_at is None and text and time.time() - last_change > 30:
            crashed = True
            break
        time.sleep(1)
    if proc.poll() is None:
        proc.kill()
    proc.wait()
    out = ""
    kill_game(name)
    elapsed = time.time() - started
    return name, crashed, elapsed, out


def collect(case, name, crashed, out):
    inst = instance_dir(name)
    game = inst / "game"
    dest = CORPUS / case["name"]
    shutil.rmtree(dest, ignore_errors=True)
    dest.mkdir(parents=True)
    log = None
    for cand in (inst / "logs" / "latest.log", game / "logs" / "latest.log"):
        if cand.exists():
            log = cand.read_text(errors="replace")
            break
    if log:
        (dest / "latest.log").write_text(anonimizar.texto(trim_log(log)))
    crash = newest(game / "crash-reports", lambda n: n.endswith(".txt"))
    if crash:
        (dest / "crash-report.txt").write_text(anonimizar.texto(crash.read_text(errors="replace")))
    hs = newest(game, lambda n: n.startswith("hs_err_pid") and n.endswith(".log"))
    if hs:
        (dest / "hs_err.log").write_text(anonimizar.texto(trim_log(hs.read_text(errors="replace"), 60, 40)))

    meta = json.loads((inst / "instance.json").read_text())
    mods = []
    for p in sorted((game / "mods").iterdir()) if (game / "mods").is_dir() else []:
        if p.name.endswith(".jar") or p.name.endswith(".jar.disabled"):
            mods.append({"file": p.name, "id": mod_id(p), "enabled": p.name.endswith(".jar")})
    java = meta.get("java", {}) or {}
    instancia = {
        "mc": case["mc"],
        "loader": case["loader"],
        "loader_version": (meta.get("game") or {}).get("loader_version"),
        "memory_mb": java.get("memory_mb") or 4096,
        "total_memory_mb": 16384,
        "jvm_args": java.get("jvm_args") or [],
        "required_java": case.get("required_java"),
        "mods": mods,
    }
    (dest / "instancia.json").write_text(json.dumps(instancia, indent=2, ensure_ascii=False) + "\n")
    save_skeletons(game / "mods", dest)
    esperado = dict(case["esperado"])
    esperado["fuente"] = "generado"
    esperado["origen"] = f"tools/doctor-corpus/casos.json#{case['name']}"
    esperado["reservado"] = False  # lo decide reservar.py
    esperado["cerro_solo"] = crashed
    (dest / "esperado.json").write_text(json.dumps(esperado, indent=2, ensure_ascii=False) + "\n")


def rebuild_skeletons(cases, wanted):
    """Rebuilds `mods/` of the existing cases from the download cache."""
    import tempfile
    jars = DATA.parent / "jars"
    cache = {urllib.parse.unquote(p.name): p for p in jars.iterdir()} if jars.is_dir() else {}
    for case in cases:
        dest = CORPUS / case["name"]
        if (wanted and case["name"] not in wanted) or not dest.is_dir():
            continue
        inst = json.loads((dest / "instancia.json").read_text())
        with tempfile.TemporaryDirectory() as tmp:
            mods = Path(tmp)
            missing = []
            for m in inst["mods"]:
                src = cache.get(m["file"].removesuffix(".disabled"))
                if src is None:
                    missing.append(m["file"])
                    continue
                shutil.copy(src, mods / m["file"])
            # What the case did to the jar when generating it (as in `build`).
            norm = lambda t: re.sub(r"[^a-z0-9]", "", t.lower())  # noqa: E731
            for m in case.get("mods", []):
                if not (m.get("strip_deps") or m.get("truncate")):
                    continue
                for p in mods.iterdir():
                    if norm(m["p"]) not in norm(p.name):
                        continue
                    if m.get("strip_deps"):
                        strip_fabric_deps(p)
                    if m.get("truncate"):
                        data = p.read_bytes()
                        p.write_bytes(data[: len(data) // 3])
            if missing:
                print(f"{case['name']}: no jar in the cache: {missing}", flush=True)
                continue
            save_skeletons(mods, dest)
        print(f"{case['name']}: skeletons ready", flush=True)


def main():
    cases = json.loads((HERE / "casos.json").read_text())
    if sys.argv[1:2] == ["--esqueletos"]:
        rebuild_skeletons(cases, set(sys.argv[2:]))
        return
    wanted = set(sys.argv[1:])
    for case in cases:
        if wanted and case["name"] not in wanted:
            continue
        if not wanted and (CORPUS / case["name"]).exists():
            continue
        try:
            name, crashed, elapsed, out = run(case)
        except Exception as e:  # noqa: BLE001 — se informa y se sigue con el resto
            print(f"{case['name']}: ERROR {e}", flush=True)
            continue
        collect(case, name, crashed, out)
        print(f"{case['name']}: {'closed' if crashed else 'stayed open'} in {elapsed:.0f}s", flush=True)
        shutil.rmtree(instance_dir(name), ignore_errors=True)
    print("Next: python3 -I tools/doctor-corpus/reservar.py")


if __name__ == "__main__":
    main()
