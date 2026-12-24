"""The damages of the marathon. Each one is chosen by a written rule: the candidates are put in the
order of the SHA-256 of `<pack>/<family>/<candidate>` and taken from the first.

A damage that does not stop the game says nothing about the Doctor, so each family has a few tries;
all of them are recorded. The truth comes from what was done here, never from what Shard says."""

import hashlib
import json
import shutil
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

import jars

TRIES = 3
CONFIG_FILES = 16
CONFIG_TYPES = {".toml", ".json", ".json5", ".cfg", ".properties", ".conf", ".yml", ".yaml", ".txt"}
FABRIC_SIDE, FORGE_SIDE = ("fabric", "quilt"), ("forge", "neoforge")
# Pairs that their authors say cannot go together (slugs of Modrinth). VulkanMod and Canvas
# replace the renderer that Sodium replaces; Embeddium and Rubidium are the same mod, and so are
# Embeddium and Sodium on NeoForge; Phosphor and Starlight rewrite the same light engine; Canary
# and Radium are both Lithium for Forge.
CLASHES = {
    "fabric": [("sodium", "vulkanmod"), ("sodium", "canvas"), ("starlight", "phosphor"), ("sodium", "embeddium")],
    "forge": [("embeddium", "rubidium"), ("canary", "radium")],
    "neoforge": [("sodium", "embeddium"), ("lithium", "radium")],
}
CLASHES["quilt"] = CLASHES["fabric"]
JAVA = {8: [17, 21], 16: [8, 25], 17: [8, 25], 21: [17, 25], 25: [21, 17]}
USER_AGENT = "modpack-lab/1.0"


def order(*parts):
    return hashlib.sha256("/".join(map(str, parts)).encode()).hexdigest()


def line_of(mc):
    """1.20.1 and 1.20.4 are the same line; 26.1 and 26.3 are not."""
    return ".".join(mc.split(".")[:2])


def post(url, body):
    request = urllib.request.Request(url, json.dumps(body).encode(),
                                     {"User-Agent": USER_AGENT, "Content-Type": "application/json"})
    for attempt in range(5):
        try:
            with urllib.request.urlopen(request, timeout=60) as r:
                return json.load(r)
        except OSError as e:
            if attempt == 4 or isinstance(e, urllib.error.HTTPError) and e.code < 500 and e.code != 429:
                raise
            time.sleep(10 * 2 ** attempt)
    raise AssertionError("unreachable")


class Pack:
    """The mods of an installed pack, as they were before any damage."""

    def __init__(self, slug, mc, loader, mods_dir, java, lab):
        self.slug, self.mc, self.loader, self.lab, self.java = slug, mc, loader, lab, java
        self.files = {p.name: p for p in sorted(mods_dir.glob("*.jar"))}
        self.meta = {n: jars.read(p, loader) or {"own": [], "provides": set(), "needs": set()}
                     for n, p in self.files.items()}
        sha = {n: lab.sha1_of(p) for n, p in self.files.items()}
        known = post(f"{lab.API}/version_files", {"hashes": list(sha.values()), "algorithm": "sha1"}) if sha else {}
        self.version = {n: known[h] for n, h in sha.items() if h in known}

    def ids(self, name):
        """What a report can call this file: its ids and those of the mods that it brings."""
        return names(name, self.meta[name])

    def dependents(self, name):
        """The files that need this one, if nothing else gives what they need."""
        others = set().union(*(m["provides"] for n, m in self.meta.items() if n != name))
        only_here = self.meta[name]["provides"] - others
        out = [n for n, m in self.meta.items() if n != name and m["needs"] & only_here]
        if not out and self.mc.startswith("1.") and int(self.mc.split(".")[1]) <= 12 and name in self.version:
            # Before 1.13 many mods do not declare them: then, what their Modrinth page says.
            project = self.version[name]["project_id"]
            out = [n for n, v in self.version.items() if n != name and any(
                d["dependency_type"] == "required" and d["project_id"] == project for d in v["dependencies"])]
        return sorted(out)

    def needed(self):
        return [n for n in self.files if self.dependents(n)]

    def ordered(self, family, names):
        return sorted(names, key=lambda n: order(self.slug, family, n))

    def versions_of(self, project, loaders):
        query = urllib.parse.urlencode({"loaders": json.dumps(list(loaders)), "include_changelog": "false"})
        try:
            found = self.lab.get_json(f"{self.lab.API}/project/{project}/version?{query}")
        except urllib.error.HTTPError:
            return []
        return sorted(found, key=lambda v: (v["version_type"] == "release", v["date_published"]), reverse=True)

    def owners(self, config):
        """The mods that a configuration file seems to be of, by its folder and its name."""
        words = [jars.norm(w) for w in (config.split("/")[0], Path(config).stem)]
        return sorted(n for n, m in self.meta.items()
                      if any(len(jars.norm(i)) >= 3 and w.startswith(jars.norm(i)) for i in m["own"] for w in words))


def names(file, meta):
    return sorted({file, *meta["own"], *meta["provides"]})


def told(path, loader):
    """The names of a jar that was not in the pack, as `result.json` keeps them."""
    meta = jars.read(path, loader) or {"own": [], "provides": set()}
    return {"own": meta["own"], "inner": sorted(meta["provides"] - set(meta["own"]))}


def fetch(lab, version, folder):
    f = next((f for f in version["files"] if f["primary"]), version["files"][0])
    dest = folder / f["filename"]
    if lab.fetch(f["url"], dest)["sha1"] != f["hashes"]["sha1"]:
        raise RuntimeError(f"{f['filename']} does not match its hash")
    return dest


# Each family yields tries: {"what", "apply"(instance dir), "truth"}. In the truth, `causes` are always
# right and `if_named` only when the answer names a culprit too; `culprits` are the names that a right
# answer gives; `guilty` and `involved` are the files that it is not unfair to accuse; `added` are the
# jars that were not in the pack.


def dependency_removed(pack, work):
    for name in pack.ordered("dependency_removed", pack.needed())[:TRIES]:
        users = pack.dependents(name)
        yield {"what": f"removed {name}, needed by {', '.join(users[:5])}",
               "apply": lambda inst, name=name: (inst / "game" / "mods" / name).unlink(),
               "truth": {"causes": ["missing_dependency"], "culprits": pack.ids(name),
                         "guilty": [name], "involved": users}}


def swap(pack, name, version, work):
    new = fetch(pack.lab, version, work)
    after = told(new, pack.loader)

    def apply(inst):
        (inst / "game" / "mods" / name).unlink()
        shutil.copy2(new, inst / "game" / "mods" / new.name)
    return new.name, sorted({new.name, *after["own"], *after["inner"], *pack.ids(name)}), {new.name: after}, apply


def wrong_version(pack, work):
    given = 0
    for name in pack.ordered("wrong_version", [n for n in pack.files if n in pack.version]):
        found = [v for v in pack.versions_of(pack.version[name]["project_id"], [pack.loader])
                 if line_of(pack.mc) not in {line_of(m) for m in v["game_versions"]}]
        if not found:
            continue
        new, culprits, added, apply = swap(pack, name, found[0], work)
        yield {"what": f"{name} changed for {new}, made for Minecraft {', '.join(found[0]['game_versions'][-3:])}",
               "apply": apply,
               "truth": {"causes": ["wrong_version"], "culprits": culprits, "guilty": [name, new],
                         "involved": pack.dependents(name), "added": added}}
        given += 1
        if given == TRIES:
            return


def other_loader(pack, work):
    given = 0
    others = FORGE_SIDE if pack.loader in FABRIC_SIDE else FABRIC_SIDE
    needed = set(pack.needed())
    names = [n for n in pack.files if n in pack.version]
    # First the ones that other mods need: without them the game is more likely to notice.
    for name in sorted(names, key=lambda n: (n not in needed, order(pack.slug, "other_loader", n))):
        found = [v for v in pack.versions_of(pack.version[name]["project_id"], others)
                 if pack.mc in v["game_versions"] and pack.loader not in v["loaders"]
                 and not (pack.loader == "quilt" and "fabric" in v["loaders"])]
        if not found:
            continue
        new, culprits, added, apply = swap(pack, name, found[0], work)
        users = pack.dependents(name)
        yield {"what": f"{name} changed for {new}, made for {'/'.join(found[0]['loaders'])}",
               "apply": apply,
               # The loader skips that file: for the mods that need it, it is missing.
               "truth": {"causes": ["other_loader"], "if_named": ["missing_dependency"] if users else [],
                         "culprits": culprits, "guilty": [name, new], "involved": users, "added": added}}
        given += 1
        if given == TRIES:
            return


def known_clash(pack, work):
    def project(slug):
        try:
            return pack.lab.get_json(f"{pack.lab.API}/project/{slug}")["id"]
        except urllib.error.HTTPError:
            return None
    here = {v["project_id"]: n for n, v in pack.version.items()}
    pairs = []
    for i, pair in enumerate(CLASHES[pack.loader]):
        ids = [project(s) for s in pair]
        if None not in ids:
            pairs.append((-sum(p in here for p in ids), i, pair, ids))
    given = 0
    # First the pairs of which the pack already has one.
    for _, _, pair, ids in sorted(pairs):
        added, projects = [], [p for p in ids if p not in here]
        if not projects:
            continue
        for p in projects:  # grows with what the added mods declare as required
            loaders = [pack.loader] + (["fabric"] if pack.loader == "quilt" else [])
            found = [v for v in pack.versions_of(p, loaders) if pack.mc in v["game_versions"]]
            if not found and p in ids:
                break
            if not found:
                continue
            added.append(fetch(pack.lab, found[0], work))
            projects += [d["project_id"] for d in found[0]["dependencies"] if d["dependency_type"] == "required"
                         and d["project_id"] and d["project_id"] not in here and d["project_id"] not in projects]
        else:
            both = [n for p, n in here.items() if p in ids]
            new = {jar.name: told(jar, pack.loader) for jar in added}
            culprits = {*pair, *(i for n in both for i in pack.ids(n))}
            culprits |= {i for n, m in new.items() for i in (n, *m["own"], *m["inner"])}

            def apply(inst, added=tuple(added)):
                for jar in added:
                    shutil.copy2(jar, inst / "game" / "mods" / jar.name)
            yield {"what": f"{' + '.join(pair)}: added {', '.join(j.name for j in added)}", "apply": apply,
                   # When one of them declares the clash, the loader tells it as a version that does not fit.
                   "truth": {"causes": ["mods_clash", "duplicate"], "if_named": ["wrong_version"],
                             "culprits": sorted(culprits), "guilty": [*both, *new], "involved": [], "added": new}}
            given += 1
            if given == TRIES:
                return


def cut_half(path):
    data = path.read_bytes()
    path.write_bytes(data[: len(data) // 2])


def config_candidates(pack, pristine):
    root = pristine / "game" / "config"
    found = [p.relative_to(root).as_posix() for p in root.rglob("*")
             if p.is_file() and p.suffix.lower() in CONFIG_TYPES and p.stat().st_size >= 100]
    return pack.ordered("cut_config", found)[:CONFIG_FILES]


def cut_config(pack, names):
    def apply(inst):
        for n in names:
            cut_half(inst / "game" / "config" / n)
    return {"what": f"cut in half: {', '.join('config/' + n for n in names)}", "apply": apply,
            "truth": {"causes": ["damaged_config"], "culprits": [x for n in names for x in (n, "config/" + n, Path(n).name)],
                      "guilty": [], "involved": sorted({o for n in names for o in pack.owners(n)})}}


def low_memory(pack, work):
    for mb in (1024, 512):
        yield {"what": f"memory of the instance: {mb} MB", "set": {"memory-mb": mb}, "apply": lambda inst: None,
               "truth": {"causes": ["memory"], "culprits": [], "guilty": [], "involved": []}}


def wrong_java(pack, work):
    options = JAVA.get(pack.java, [17, 8])
    for major in sorted(options, key=lambda j: order(pack.slug, "wrong_java", j)):
        yield {"what": f"Java {major} chosen by hand; Minecraft {pack.mc} asks for {pack.java}",
               "set": {"java-path": major}, "apply": lambda inst: None,
               "truth": {"causes": ["java"], "culprits": [], "guilty": [], "involved": []}}


def damaged_jar(pack, work):
    names = [n for n, p in pack.files.items() if p.stat().st_size >= 20_000]
    for name in pack.ordered("damaged_jar", names)[:TRIES]:
        def apply(inst, name=name):
            path = inst / "game" / "mods" / name
            data = path.read_bytes()
            path.write_bytes(data[: len(data) // 3])
        yield {"what": f"only the first third of {name}", "apply": apply,
               "truth": {"causes": ["damaged_mod_file"], "culprits": pack.ids(name),
                         "guilty": [name], "involved": pack.dependents(name)}}


FAMILIES = {"dependency_removed": dependency_removed, "wrong_version": wrong_version, "other_loader": other_loader,
            "known_clash": known_clash, "low_memory": low_memory, "wrong_java": wrong_java, "damaged_jar": damaged_jar}
ORDER = ["dependency_removed", "wrong_version", "other_loader", "known_clash", "cut_config", "low_memory",
         "wrong_java", "damaged_jar"]
