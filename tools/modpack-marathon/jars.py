"""What a mod is called, what it brings inside and what it needs, read from its own metadata.

It is written apart from the Doctor on purpose: the truth of a case cannot come from the program
that is being measured."""

import io
import json
import re
import tomllib
import zipfile

# They are not mods that a player can remove.
BUILT_IN = {"minecraft", "java", "forge", "neoforge", "fml", "fabricloader", "fabric-loader",
            "quilt_loader", "mcp", "javafml", "lowcodefml", "quilt_base"}
MAX_NESTING = 3


def _json(raw):
    return json.loads(raw.decode("utf-8-sig", "replace"), strict=False)


def _toml(raw):
    text = raw.decode("utf-8-sig", "replace")
    try:
        return tomllib.loads(text)
    except tomllib.TOMLDecodeError:
        # Lenient, as the loaders are: only the ids.
        return {"mods": [{"modId": m} for m in re.findall(r'(?m)^\s*modId\s*=\s*"([^"]+)"', text)[:1]]}


def _fabric(meta, out):
    out["own"].append(meta["id"])
    out["provides"] |= {meta["id"], *(p for p in meta.get("provides", []) if isinstance(p, str))}
    depends = meta.get("depends", {})
    out["needs"] |= set(depends if isinstance(depends, dict) else [])
    return [j.get("file") for j in meta.get("jars", []) if isinstance(j, dict)]


def _quilt(meta, out):
    q = meta["quilt_loader"]
    out["own"].append(q["id"])
    out["provides"].add(q["id"])
    for p in q.get("provides", []):
        out["provides"].add(p["id"] if isinstance(p, dict) else p)
    for d in q.get("depends", []):
        if isinstance(d, str):
            out["needs"].add(d.split(":")[-1])
        elif isinstance(d, dict) and "id" in d and not d.get("optional"):
            out["needs"].add(d["id"].split(":")[-1])
    return [j for j in q.get("jars", []) if isinstance(j, str)]


def _forge(meta, out):
    for m in meta.get("mods", []):
        if isinstance(m, dict) and m.get("modId"):
            out["own"].append(m["modId"])
            out["provides"].add(m["modId"])
    deps = meta.get("dependencies", {})
    for group in deps.values() if isinstance(deps, dict) else []:
        for d in group if isinstance(group, list) else []:
            if isinstance(d, dict) and d.get("modId") and d.get("side", "BOTH").upper() != "SERVER" \
                    and (d.get("mandatory") is True or str(d.get("type", "")).lower() == "required"):
                out["needs"].add(d["modId"])


def _legacy(z, names, out):
    if "mcmod.info" in names:
        try:
            info = _json(z.read("mcmod.info"))
            for m in info.get("modList", []) if isinstance(info, dict) else info:
                if m.get("modid"):
                    out["own"].append(m["modid"])
                    out["provides"].add(m["modid"])
        except (ValueError, AttributeError):
            pass
    # Forge before 1.13 declares them in an annotation, which is plain text in the class.
    for name in names:
        if name.endswith(".class"):
            for m in re.findall(rb"required(?:-before|-after)?(?:-client)?:([\w|.\-]+)", z.read(name)):
                out["needs"].add(m.decode())


def read(data, loader, depth=0):
    """`data`: path or bytes. None if it is not a jar that can be read."""
    out = {"own": [], "provides": set(), "needs": set()}
    try:
        z = zipfile.ZipFile(io.BytesIO(data) if isinstance(data, bytes) else data)
        names = set(z.namelist())
        nested = []
        quilt_first = loader == "quilt" and "quilt.mod.json" in names
        if loader in ("fabric", "quilt"):
            if quilt_first:
                nested = _quilt(_json(z.read("quilt.mod.json")), out)
            elif "fabric.mod.json" in names:
                nested = _fabric(_json(z.read("fabric.mod.json")), out)
        else:
            for toml in (["META-INF/neoforge.mods.toml"] if loader == "neoforge" else []) + ["META-INF/mods.toml"]:
                if toml in names:
                    _forge(_toml(z.read(toml)), out)
                    break
            else:
                _legacy(z, names, out)
            nested = [n for n in names if n.startswith("META-INF/jarjar/") and n.endswith(".jar")]
        if depth < MAX_NESTING:
            for n in nested:
                if n in names:
                    inner = read(z.read(n), loader, depth + 1)
                    if inner:
                        # What an inner mod needs is not what this file asks from the others.
                        out["provides"] |= inner["provides"]
    except (zipfile.BadZipFile, OSError, ValueError, KeyError, TypeError, AttributeError, RuntimeError,
            NotImplementedError):
        return None
    out["needs"] -= BUILT_IN | out["provides"]
    return out


def norm(s):
    return re.sub(r"[^a-z0-9]", "", str(s).lower())
