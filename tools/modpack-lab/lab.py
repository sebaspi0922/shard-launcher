#!/usr/bin/env python3
"""Installs a fixed list of modpacks with Shard and says which ones fail and whose fault it is.

  lab.py select    [--count 100] [--packs FILE]     choose the packs from Modrinth and pin them
  lab.py run       [--packs FILE] [--out DIR] ...   install them and write report.json / report.md
  lab.py synthetic [--out DIR]                      the same with made-up packs, without a network
  lab.py shortlist [--out DIR] [--count 15]         the packs most worth starting for real

It never starts the game, uses no account and accepts no EULA. See README.md. Python 3.9 or
later, standard library only.
"""
import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
API = "https://api.modrinth.com/v2"
USER_AGENT = "modpack-lab/1.0"
GIB = 1 << 30
# What a game version, its assets, a loader and a Java take besides the pack.
GAME_BYTES = 2 * GIB
ATTEMPTS = 3

# The servers the .mrpack format allows (docs of the format, `MRPACK_HOSTS` in the core).
ALLOWED_HOSTS = {"cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com"}
LOADERS = {"fabric-loader": "fabric", "quilt-loader": "quilt", "forge": "forge", "neoforge": "neoforge"}

# --------------------------------------------------------------------------- network


def get(url: str, timeout: int = 60):
    """The open response. Waits when Modrinth says that the limit is spent."""
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    for attempt in range(4):
        try:
            return urllib.request.urlopen(request, timeout=timeout)
        except urllib.error.HTTPError as e:
            if e.code != 429 and e.code < 500 or attempt == 3:
                raise
            wait = e.headers.get("Retry-After") or e.headers.get("X-Ratelimit-Reset") or ""
            time.sleep(min(int(wait), 120) if wait.isdigit() else 2 ** attempt)
    raise AssertionError("unreachable")


def get_json(url: str):
    with get(url) as r:
        left, reset = r.headers.get("X-Ratelimit-Remaining"), r.headers.get("X-Ratelimit-Reset")
        body = json.load(r)
    if left and reset and left.isdigit() and reset.isdigit() and int(left) < 5:
        time.sleep(min(int(reset) + 1, 120))
    return body


def fetch(url: str, dest: Path) -> dict:
    """Downloads `url` and returns its size and hashes."""
    sha1, sha512, size = hashlib.sha1(), hashlib.sha512(), 0
    with get(url) as r, open(dest, "wb") as out:
        while chunk := r.read(1 << 20):
            size += len(chunk)
            sha1.update(chunk)
            sha512.update(chunk)
            out.write(chunk)
    return {"size": size, "sha1": sha1.hexdigest(), "sha512": sha512.hexdigest()}


# --------------------------------------------------------------------------- select

# Loader, Minecraft versions and how many of each hundred packs. The first groups are the old
# ones: they have few packs and must choose before the popular ones take them.
QUOTAS = [
    ("forge", ["1.7.10"], 4), ("forge", ["1.8.9"], 2), ("forge", ["1.12.2"], 6),
    ("forge", ["1.16.5"], 5), ("forge", ["1.18.2", "1.19.2", "1.19.4"], 6), ("forge", ["1.20.1"], 9),
    ("quilt", ["1.18.2", "1.19.2", "1.19.4"], 3), ("quilt", ["1.20.1", "1.20.4"], 3), ("quilt", ["1.21.1", "1.21.4"], 2),
    ("neoforge", ["1.20.1", "1.20.4", "1.20.6"], 3), ("neoforge", ["1.21.1"], 11),
    ("neoforge", ["1.21.4", "1.21.8", "1.21.10", "1.21.11"], 4), ("neoforge", ["26.1", "26.1.2", "26.2", "26.3"], 4),
    ("fabric", ["1.16.5"], 3), ("fabric", ["1.18.2", "1.19.2", "1.19.4"], 6), ("fabric", ["1.20.1"], 9),
    ("fabric", ["1.21", "1.21.1"], 6), ("fabric", ["1.21.4", "1.21.8", "1.21.10", "1.21.11"], 8),
    ("fabric", ["26.1", "26.1.2", "26.2", "26.3"], 6),
]


def search(facets, limit=100):
    query = urllib.parse.urlencode({"facets": json.dumps(facets), "index": "downloads", "limit": limit})
    return get_json(f"{API}/search?{query}")["hits"]


def pin(hit: dict, loader: str, versions):
    """The newest release of a project for that loader and those Minecraft versions."""
    query = urllib.parse.urlencode({"loaders": json.dumps([loader]), "game_versions": json.dumps(versions),
                                    "include_changelog": "false"})
    found = get_json(f"{API}/project/{hit['project_id']}/version?{query}")
    found.sort(key=lambda v: (v["version_type"] == "release", v["date_published"]), reverse=True)
    for v in found:
        files = [f for f in v["files"] if f["filename"].endswith(".mrpack")]
        if files:
            f = next((f for f in files if f["primary"]), files[0])
            return {"slug": hit["slug"], "title": hit["title"], "downloads": hit["downloads"],
                    "version_id": v["id"], "version_number": v["version_number"],
                    "minecraft": [m for m in v["game_versions"] if m in versions][-1], "loader": loader,
                    "url": f["url"], "sha1": f["hashes"]["sha1"], "sha512": f["hashes"]["sha512"], "size": f["size"]}
    return None


def cmd_select(args) -> int:
    chosen, seen = [], set()
    for loader, versions, share in QUOTAS:
        want = max(1, round(share * args.count / 100))
        facets = [["project_type:modpack"], [f"categories:{loader}"], [f"versions:{v}" for v in versions]]
        got = 0
        for hit in search(facets):
            if got == want or len(chosen) == args.count:
                break
            if hit["project_id"] in seen:
                continue
            pack = pin(hit, loader, versions)
            if pack:
                seen.add(hit["project_id"])
                chosen.append(pack)
                got += 1
        print(f"{loader} {'/'.join(versions)}: {got} of {want}")
    if len(chosen) < args.count:
        print(f"only {len(chosen)} of {args.count}: some groups have fewer packs than their share")
    chosen.sort(key=lambda p: -p["downloads"])
    args.packs.write_text(json.dumps({"schema": 1, "packs": chosen}, indent=2) + "\n")
    print(f"{len(chosen)} packs in {args.packs}")
    return 0


# --------------------------------------------------------------------------- what the pack says


def read_index(mrpack: Path) -> dict:
    with zipfile.ZipFile(mrpack) as z:
        return json.loads(z.read("modrinth.index.json"))


def index_problems(index: dict) -> list:
    """What the index says that the .mrpack format does not allow."""
    out = []
    if index.get("formatVersion") != 1 or index.get("game") != "minecraft":
        out.append("formatVersion or game are not the ones of the format")
    dependencies = index.get("dependencies", {})
    if not dependencies.get("minecraft"):
        out.append("no Minecraft version")
    if sum(k in dependencies for k in LOADERS) > 1:
        out.append("several loaders")
    for f in index.get("files", []):
        path = f.get("path", "")
        if not path or path.startswith("/") or ".." in path.split("/") or "\\" in path:
            out.append(f"unsafe path {path!r}")
        if not {"sha1", "sha512"} <= set(f.get("hashes", {})):
            out.append(f"{path}: sha1 or sha512 missing")
    return out


def declared_game(index: dict) -> tuple:
    """(Minecraft, loader or `vanilla`, loader version or None)."""
    dependencies = index["dependencies"]
    for key, loader in LOADERS.items():
        if key in dependencies:
            return dependencies["minecraft"], loader, dependencies[key]
    return dependencies["minecraft"], "vanilla", None


def for_client(f: dict) -> bool:
    return (f.get("env") or {}).get("client") != "unsupported"


def allowed(f: dict) -> list:
    return [u for u in f.get("downloads", [])
            if urllib.parse.urlsplit(u).scheme == "https" and urllib.parse.urlsplit(u).hostname in ALLOWED_HOSTS]


def overrides_of(mrpack: Path) -> tuple:
    """(path -> sha1 of what the client must get, paths that are only for the server)."""
    client, server = {}, set()
    with zipfile.ZipFile(mrpack) as z:
        for folder in ("overrides", "client-overrides", "server-overrides"):
            for entry in z.infolist():
                name = entry.filename.replace("\\", "/")
                if entry.is_dir() or name.endswith("/") or not name.startswith(folder + "/"):
                    continue
                path = name[len(folder) + 1:]
                if folder == "server-overrides":
                    server.add(path)
                else:
                    client[path] = hashlib.sha1(z.read(entry)).hexdigest()
    return client, server - set(client)


# --------------------------------------------------------------------------- what Shard did


def sha1_of(path: Path) -> str:
    digest = hashlib.sha1()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 20):
            digest.update(chunk)
    return digest.hexdigest()


def disk_problems(game_dir: Path, index: dict, client: dict, server: set) -> list:
    """Compares the instance with the pack, without trusting what Shard says it did."""
    out = []
    expected = {}
    for f in index.get("files", []):
        if for_client(f) and allowed(f):
            expected[f["path"]] = f["hashes"]["sha1"]
        elif not for_client(f):
            server.add(f["path"])
    expected.update(client)
    for path, digest in expected.items():
        file = game_dir / path
        if not file.is_file():
            out.append(f"missing: {path}")
        elif sha1_of(file) != digest.lower():
            out.append(f"wrong content: {path}")
    out += [f"only for the server: {p}" for p in sorted(server - set(expected)) if (game_dir / p).exists()]
    return out


def same_version(declared: str, installed: str) -> bool:
    """`installed` is a version id: it has the declared version as a whole piece."""
    return re.search(rf"(?<![\d.]){re.escape(declared)}(?![\d.])", installed) is not None


def command_problems(probe: dict, data: Path, game: tuple) -> list:
    """Whether the launch command is well built for the game that the pack declares."""
    out = []
    mc, loader, loader_version = game
    command, args = probe["command"], probe["command"]["args"]
    version_id = probe["version_id"]
    if loader_version and not same_version(core_version(mc, loader_version), version_id):
        out.append(f"the pack asks for {loader} {loader_version} and {version_id} was installed")
    profile = json.loads((data / "versions" / version_id / f"{version_id}.json").read_text())
    if loader != "vanilla":
        if profile.get("inheritsFrom") != mc:
            out.append(f"{version_id} is for Minecraft {profile.get('inheritsFrom')}, not {mc}")
        if command["main_class"] == "net.minecraft.client.main.Main":
            out.append("the main class is the one of vanilla: the loader would not start")
    if not command["main_class"] or command["main_class"] not in args:
        out.append("no main class")
    out += [f"unresolved variable: {a}" for a in args if "${" in a]
    for jar in [*command["classpath"], command["client_jar"]]:
        if not Path(jar).is_file():
            out.append(f"not on disk: {jar}")
    if "-cp" not in args and "-classpath" not in args:
        out.append("no classpath")
    elif not all(c in args[args.index("-cp") + 1 if "-cp" in args else args.index("-classpath") + 1]
                 for c in command["classpath"]):
        out.append("libraries missing from the classpath")
    vanilla = json.loads((data / "versions" / mc / f"{mc}.json").read_text())
    wanted = vanilla.get("javaVersion", {}).get("majorVersion", 8)
    chosen = probe["java"]["chosen"]["major"]
    # Shard takes a newer Java from 17 on; older games only start with theirs.
    if chosen != wanted and not (wanted >= 17 and chosen > wanted):
        out.append(f"Minecraft {mc} asks for Java {wanted} and Java {chosen} was chosen")
    return out


# --------------------------------------------------------------------------- whose fault


def core_version(mc: str, version: str) -> str:
    """`1.20.1-47.1.106` -> `47.1.106`; `10.13.4.1614-1.7.10` -> `10.13.4.1614`."""
    if version.startswith(mc + "-"):
        version = version[len(mc) + 1:]
    return version[: -len(mc) - 1] if version.endswith("-" + mc) else version


def loader_published(game: tuple):
    """Whether the loader version that the pack declares exists. `None`: it could not be known."""
    mc, loader, version = game
    version = core_version(mc, version)
    quoted = [urllib.parse.quote(x, safe="") for x in (mc, version)]
    try:
        if loader in ("fabric", "quilt"):
            base = "https://meta.fabricmc.net/v2" if loader == "fabric" else "https://meta.quiltmc.org/v3"
            get(f"{base}/versions/loader/{quoted[0]}/{quoted[1]}/profile/json").close()
            return True
        if loader == "forge":
            url = "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml"
        else:
            url = f"https://maven.neoforged.net/releases/net/neoforged/{'forge' if mc == '1.20.1' else 'neoforge'}/maven-metadata.xml"
        with get(url) as r:
            published = re.findall(r"<version>\s*([^<\s]+)\s*</version>", r.read().decode())
        prefixed = f"{mc}-{version}"
        return any(v in (version, prefixed) or v.startswith(prefixed + "-") for v in published)
    except urllib.error.HTTPError as e:
        return False if e.code in (400, 404) else None
    except OSError:
        return None


def file_available(f: dict):
    """Whether any allowed URL of a file gives what the index says. `None`: network failure."""
    unknown = False
    with tempfile.TemporaryDirectory() as tmp:
        for url in allowed(f):
            try:
                if fetch(url, Path(tmp) / "f")["sha1"] == f["hashes"]["sha1"].lower():
                    return True
            except urllib.error.HTTPError as e:
                unknown |= e.code == 429 or e.code >= 500
            except OSError:
                unknown = True
    return None if unknown else False


NETWORK_CAUSES = {"timeout", "connect", "dns", "interrupted", "tls", "tls_cert_time", "tls_cert_untrusted",
                  "no_ca_certs", "server_error", "rate_limited"}


# How the core says that a file has another size: with another hash it names the hashes.
WRONG_SIZE = re.compile(r"expected (?:at most )?\d+ bytes, got \d+ bytes")


def file_of(message: str, index: dict):
    """(file of the pack that an error names, its URL) or None. One URL can be the start of another,
    and two files can have the same one: then it is the one with the hash or size of the error."""
    def fits(f):
        return f["hashes"]["sha1"] in message or f"expected {f.get('fileSize')} bytes" in message

    named = [(f, u) for f in index.get("files", []) if for_client(f) for u in f.get("downloads", []) if u and u in message]
    return max(named, key=lambda fu: (len(fu[1]), fits(fu[0])), default=None)


def blame(error: dict, stage: str, index: dict, game: tuple,
          published=loader_published, available=file_available) -> tuple:
    """(`shard` | `pack` | `internet` | `unclear`, why) for a stage that fails every time.

    It asks the servers again, apart from Shard: if what the pack declares is there, the failure
    is Shard's."""
    problems = index_problems(index)
    if problems:
        return "pack", "; ".join(problems[:3])
    if named := file_of(error["message"], index):
        f, url = named
        there = available(f)
        if there is None:
            return "internet", f"{f['path']}: its server does not answer"
        size = WRONG_SIZE.search(error["message"])
        if there and size and available({**f, "downloads": [url]}):
            return "shard", f"{f['path']}: rejected only for its size ({size[0]}), its hash matches"
        if there:
            return "shard", f"{f['path']} can be downloaded and matches its hash, but Shard fails"
        return "pack", f"{f['path']}: no URL gives the file that the index describes"
    if error["kind"] in ("network", "offline") or error.get("cause") in NETWORK_CAUSES:
        return "internet", error["message"]
    if game[1] != "vanilla" and stage in ("read", "files", "loader"):
        there = published(game)
        if there is False:
            return "pack", f"{game[1]} {game[2]} does not exist for Minecraft {game[0]}"
        if there is None:
            return "unclear", "the list of loader versions could not be read"
        return "shard", f"{game[1]} {game[2]} for Minecraft {game[0]} is published, but Shard fails"
    return "shard", "the pack is well formed and nothing else explains the error"


# --------------------------------------------------------------------------- one pack


def tree_size(folder: Path) -> int:
    total = 0
    for root, _, files in os.walk(folder):
        for name in files:
            try:
                total += os.lstat(os.path.join(root, name)).st_size
            except OSError:
                pass
    return total


def run_probe(args, data: Path, pack: dict) -> dict:
    command = [str(args.probe), str(data), pack["url"], *([pack["sha1"]] if pack.get("sha1") else [])]
    try:
        done = subprocess.run(command, capture_output=True, text=True, timeout=args.timeout)
        return json.loads(done.stdout.splitlines()[-1])
    except subprocess.TimeoutExpired:
        error = {"kind": "lab_timeout", "cause": "timeout", "message": f"not finished in {args.timeout} s"}
    except (IndexError, ValueError):
        error = {"kind": "lab_crash", "message": f"pack_probe ended with {done.returncode}: {done.stderr[-400:]}"}
    return {"complete": False, "stages": [{"name": "probe", "ok": False, "error": error}]}


def check(args, data: Path, pack: dict, work: Path) -> dict:
    """Installs a pack, checks the result and, if it fails, repeats it and says whose fault it is."""
    out = {k: pack.get(k) for k in ("slug", "title", "downloads", "version_number", "url")}
    started = time.monotonic()
    mrpack = work / "pack.mrpack"
    try:
        got = fetch(pack["url"], mrpack)
        if pack.get("sha1") and got["sha1"] != pack["sha1"]:
            return {**out, "verdict": "internet", "reason": "the .mrpack does not match its SHA-1"}
        index = read_index(mrpack)
        game = declared_game(index)
    except (OSError, urllib.error.HTTPError) as e:
        return {**out, "verdict": "internet", "reason": f"the .mrpack could not be downloaded: {e}"}
    except (KeyError, ValueError, zipfile.BadZipFile) as e:
        return {**out, "verdict": "pack", "reason": f"the .mrpack cannot be read: {e!r}"}
    files = [f for f in index.get("files", []) if for_client(f)]
    bytes_ = got["size"] + sum(f.get("fileSize") or 0 for f in files)
    out.update(minecraft=game[0], loader=game[1], loader_version=game[2], files=len(files),
               server_only=len(index.get("files", [])) - len(files), bytes=bytes_)

    # Its overrides are in the zip and on disk; the game and Java are shared between packs.
    need = 2 * bytes_ + GAME_BYTES
    share = args.max_disk_gb * GIB / args.jobs
    if need > share:
        return {**out, "verdict": "skipped", "reason": f"needs {need / GIB:.1f} GiB and each job has {share / GIB:.1f}"}
    if tree_size(data) + need > share:
        shutil.rmtree(data)
    if not args.budget.take(bytes_):
        return {**out, "verdict": "skipped", "reason": f"the {args.max_download_gb} GiB of downloads are spent"}

    error = None
    for attempt in range(1, ATTEMPTS + 1):
        data.mkdir(parents=True, exist_ok=True)
        (data / "settings.json").write_text(json.dumps({"max_concurrent_downloads": max(1, args.connections // args.jobs)}))
        probe = run_probe(args, data, pack)
        failed = next((s for s in probe["stages"] if not s["ok"]), None)
        if not failed:
            break
        error = {"stage": failed["name"], **failed["error"]}
        if attempt < ATTEMPTS:
            time.sleep(args.retry_wait * attempt)
    out.update(attempts=attempt, stages={s["name"]: s.get("seconds") for s in probe["stages"]})
    if error:
        out["error"] = error
    if failed:
        out["verdict"], out["reason"] = blame({"message": "", **failed["error"]}, failed["name"], index, game)
    else:
        install = probe["install"]
        problems = disk_problems(Path(install["game_dir"]), index, *overrides_of(mrpack))
        problems += command_problems(probe, data, game)
        unavailable = [f["path"] for f in files if not allowed(f)]
        findings = [{k: d[k] for k in ("kind", "severity", "title", "culprit")}
                    for d in probe.get("doctor", []) if d["severity"] != "info"]
        out.update(version_id=probe["version_id"], java=probe["java"]["chosen"]["major"], java_wanted=probe["java"]["wanted"],
                   warnings=[w for w in install["warnings"]["warnings"]], problems=problems, doctor=findings)
        if problems:
            out.update(verdict="shard", reason="; ".join(problems[:3]))
        elif unavailable:
            out.update(verdict="pack", reason=f"no allowed URL for {', '.join(unavailable[:3])}")
        elif findings:
            # The pack may be right and the Doctor wrong: a person has to look at it.
            out.update(verdict="review", reason="; ".join(d["title"] for d in findings[:3]))
        else:
            out.update(verdict="ok", reason=f"passed on attempt {attempt}" if error else "")
    out["seconds"] = round(time.monotonic() - started, 1)
    return out


class Budget:
    """Bytes that may still be downloaded, shared by all the jobs. 0 = no limit."""

    def __init__(self, gib: float):
        self.left, self.lock = gib * GIB if gib else float("inf"), threading.Lock()

    def take(self, n: int) -> bool:
        with self.lock:
            if n > self.left:
                return False
            self.left -= n
            return True


# --------------------------------------------------------------------------- run and report


def run(args, packs: list) -> list:
    """Every pack once, `args.jobs` at a time, each job with its own Shard data folder. The report
    is written after each pack: a run that is cut short goes on where it was."""
    args.out.mkdir(parents=True, exist_ok=True)
    args.budget = Budget(args.max_download_gb)
    report = args.out / "report.json"
    results = {}
    if report.exists() and not args.again:
        results = {r["url"]: r for r in json.loads(report.read_text())["results"] if r["verdict"] != "skipped"}
    pending = [p for p in packs if p["url"] not in results]
    root = Path(tempfile.mkdtemp(prefix="modpack-lab-", dir=args.work))
    lock, free = threading.Lock(), list(range(args.jobs))

    def one(pack):
        with lock:
            job = free.pop()
        data, work = root / f"data-{job}", root / f"pack-{job}"
        work.mkdir(parents=True, exist_ok=True)
        data.mkdir(parents=True, exist_ok=True)
        try:
            result = check(args, data, pack, work)
        except Exception as e:  # a failure of the lab must not stop the other packs
            result = {"slug": pack["slug"], "url": pack["url"], "verdict": "unclear", "reason": f"the lab failed: {e!r}"}
        finally:
            shutil.rmtree(work, ignore_errors=True)
            shutil.rmtree(data / "instances", ignore_errors=True)
            shutil.rmtree(data / "cache" / "modpacks", ignore_errors=True)
            with lock:
                free.append(job)
        with lock:
            results[pack["url"]] = result
            print(f"[{len(results)}/{len(packs)}] {result['verdict']:8} {pack['slug']}: {result.get('reason', '')}"[:200], flush=True)
            ordered = [results[p["url"]] for p in packs if p["url"] in results]
            report.write_text(json.dumps({"schema": 1, "results": ordered}, indent=2) + "\n")
            (args.out / "report.md").write_text(table(ordered))

    try:
        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            list(pool.map(one, pending))
    finally:
        shutil.rmtree(root, ignore_errors=True)
    return [results[p["url"]] for p in packs]


def table(results: list) -> str:
    count = {}
    for r in results:
        count[r["verdict"]] = count.get(r["verdict"], 0) + 1
    lines = [", ".join(f"{v}: {n}" for v, n in sorted(count.items())), "",
             "| Pack | Version | Minecraft | Loader | Java | Files | MiB | Tries | Result | Why |",
             "|---|---|---|---|---:|---:|---:|---:|---|---|"]
    for r in results:
        loader = f"{r.get('loader', '?')} {r.get('loader_version') or ''}".strip()
        why = re.sub(r"\s+", " ", (r.get("reason") or "").replace("|", "/"))[:160]
        java = r.get("java", "")
        if java != r.get("java_wanted", java):
            java = f"{java} (asks for {r['java_wanted']})"
        lines.append(f"| {r['slug']} | {r.get('version_number') or ''} | {r.get('minecraft', '?')} | {loader} | {java} "
                     f"| {r.get('files', '')} | {round(r.get('bytes', 0) / (1 << 20))} | {r.get('attempts', '')} | {r['verdict']} | {why} |")
    return "\n".join(lines) + "\n"


def cmd_run(args) -> int:
    packs = json.loads(args.packs.read_text())["packs"]
    if args.only:
        packs = [p for p in packs if p["slug"] in args.only]
    results = run(args, packs)
    print("\n" + table(results))
    return 0


def cmd_synthetic(args) -> int:
    """Made-up packs whose verdict is known: fails if any gets another one."""
    import mirror
    import synthetic

    world = mirror.base_world()
    packs = synthetic.add_packs(world)
    if args.only:
        packs = [p for p in packs if p["slug"] in args.only]
    args.again, args.retry_wait = True, 0
    with mirror.serve(world) as env:
        os.environ.clear()
        os.environ.update(env)
        results = run(args, packs)
    print("\n" + table(results))
    wrong = 0
    for p, r in zip(packs, results):
        if p["expected"] != r["verdict"]:
            known = r["verdict"] == "shard" and p["slug"] in synthetic.KNOWN_FAILURES
            wrong += not known
            print(f"{'known failure' if known else 'WRONG'}: {p['slug']} should be {p['expected']} and is {r['verdict']}")
    return 1 if wrong else 0


def cmd_shortlist(args) -> int:
    results = json.loads((args.out / "report.json").read_text())["results"]
    for r in shortlist(results, args.count):
        print(f"{r['slug']} {r.get('version_number') or ''} | {r['minecraft']} {r['loader']} {r.get('loader_version') or ''} "
              f"| {r['files']} files | {r['verdict']} | {r['url']}")
    return 0


def shortlist(results: list, count: int) -> list:
    """The packs that say the most when started: those that installed, first the ones the Doctor
    doubts about, then the most downloaded one of each loader and Minecraft version, then the rest."""
    left = sorted((r for r in results if r["verdict"] in ("ok", "review")), key=lambda r: -(r.get("downloads") or 0))
    out, seen = [], set()
    for wanted in (lambda r: r["verdict"] == "review", lambda r: True):
        for r in left:
            key = (r["loader"], r["minecraft"])
            if len(out) < count and r not in out and key not in seen and wanted(r):
                out.append(r)
                seen.add(key)
    out += [r for r in left if r not in out][: count - len(out)]
    return out


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    for name, function in [("select", cmd_select), ("run", cmd_run), ("synthetic", cmd_synthetic), ("shortlist", cmd_shortlist)]:
        p = sub.add_parser(name)
        p.set_defaults(function=function)
        p.add_argument("--packs", type=Path, default=HERE / "packs.json")
        p.add_argument("--out", type=Path, default=REPO / "target" / "modpack-lab" / ("synthetic" if name == "synthetic" else "real"))
        p.add_argument("--count", type=int, default=15 if name == "shortlist" else 100)
        if name in ("run", "synthetic"):
            p.add_argument("--probe", type=Path, default=REPO / "target" / "debug" / "examples" / "pack_probe")
            p.add_argument("--jobs", type=int, default=2, help="packs at once")
            p.add_argument("--connections", type=int, default=12, help="downloads at once, all the jobs together")
            p.add_argument("--max-disk-gb", type=float, default=24, help="for all the jobs together")
            p.add_argument("--max-download-gb", type=float, default=0, help="stop starting packs after this much; 0 = no limit")
            p.add_argument("--timeout", type=int, default=1800, help="seconds for each attempt")
            p.add_argument("--retry-wait", type=float, default=10)
            p.add_argument("--work", type=Path, default=None, help="folder for the temporary data")
            p.add_argument("--only", nargs="*", help="only these packs")
            p.add_argument("--again", action="store_true", help="forget the results that are already in --out")
    args = parser.parse_args()
    if hasattr(args, "probe") and not args.probe.is_file():
        parser.error(f"{args.probe} does not exist: cargo build -p lcore --example pack_probe --locked")
    return args.function(args)


if __name__ == "__main__":
    sys.exit(main())
