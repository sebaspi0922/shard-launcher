import io, json, re, subprocess, sys, tempfile, urllib.request, urllib.error, zipfile, os
UA = {"User-Agent": "lab-check/1.0"}
def get(u, method="GET"):
    try:
        with urllib.request.urlopen(urllib.request.Request(u, headers=UA, method=method), timeout=60) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()[:200]
    except Exception as e:
        return repr(e), b""
def js(u):
    s, b = get(u)
    try: return json.loads(b)
    except Exception: return {"_status": s, "_body": b[:200].decode("utf8", "replace")}
def part(t): print("\n=== " + t, flush=True)
def run(f):
    try: f()
    except Exception as e: print("ERROR", repr(e), flush=True)

def spaces():
    part("Fabric/Quilt: version with spaces in the path")
    for base in ["https://meta.fabricmc.net/v2/versions/loader/", "https://meta.quiltmc.org/v3/versions/loader/"]:
        for v in ["1.14.2%20Pre-Release%204", "1.14.2+Pre-Release+4", "1.8.9"]:
            s, b = get(base + v); print(base + v, s, len(b), b[:60])
def datapacks():
    part("Modrinth: datapack projects")
    d = js("https://api.modrinth.com/v2/search?limit=5&facets=%5B%5B%22project_type:datapack%22%5D%5D")
    for h in d.get("hits", []): print("hit", h.get("slug"), h.get("project_type"), h.get("categories"), h.get("display_categories"))
    slugs = [h["slug"] for h in d.get("hits", [])] + ["terralith", "nullscape", "vanilla-refresh", "tectonic", "incendium"]
    for s in slugs:
        p = js("https://api.modrinth.com/v2/project/" + s); print("project", s, p.get("project_type"), p.get("loaders"))
        vs = js(f"https://api.modrinth.com/v2/project/{s}/version")
        if isinstance(vs, list):
            odd = [(v["version_number"], v["loaders"], [f["filename"] for f in v["files"] if f["primary"]]) for v in vs if "datapack" in v["loaders"] and any(f["primary"] and f["filename"].endswith(".jar") for f in v["files"])]
            print("   versions", len(vs), "datapack version whose main file is a .jar:", len(odd), odd[:2])
def natives():
    part("Mojang: main jar of natives-only libraries")
    for p in ["org/lwjgl/lwjgl/lwjgl-platform/2.9.0/lwjgl-platform-2.9.0.jar", "net/java/jinput/jinput-platform/2.0.5/jinput-platform-2.0.5.jar", "net/java/jinput/jinput-platform/2.0.5/jinput-platform-2.0.5-natives-linux.jar"]:
        print(p, get("https://libraries.minecraft.net/" + p, "HEAD")[0])
M = "https://maven.minecraftforge.net/net/minecraftforge/forge/"
def forge():
    part("Forge installers: profile")
    for v in ["1.5.2-7.8.1.738", "1.6.4-9.11.1.1345", "1.7.2-10.12.2.1161-mc172", "1.7.10-10.13.4.1614-1.7.10", "1.8.9-11.15.1.2318-1.8.9", "1.12.2-14.23.5.2859", "1.12.2-14.23.5.2847"]:
        s, b = get(f"{M}{v}/forge-{v}-installer.jar"); print(v, s, len(b))
        if s != 200: continue
        z = zipfile.ZipFile(io.BytesIO(b)); p = json.loads(z.read("install_profile.json")); i = p.get("versionInfo") or json.loads(z.read("version.json"))
        print("  inheritsFrom", i.get("inheritsFrom"), "| lib urls", sorted({str(l.get("url") or (l.get("downloads") or {}).get("artifact", {}).get("url", ""))[:45] for l in i["libraries"]}))
        print("  natives", [(l["name"], bool(l.get("url")), "downloads" in l) for l in i["libraries"] if l.get("natives")])
        print("  plain jar", get(f"{M}{v}/forge-{v}.jar", "HEAD")[0], "universal", get(f"{M}{v}/forge-{v}-universal.jar", "HEAD")[0])
def forge_old():
    part("Forge: builds without installer")
    s, b = get(M + "maven-metadata.xml"); vs = re.findall(r"<version>(.*?)</version>", b.decode())
    for mc in ["1.4.7", "1.5", "1.5.1", "1.5.2", "1.6.1", "1.6.4"]:
        l = sorted([v for v in vs if v.startswith(mc + "-")], key=lambda v: [int(x) for x in re.findall(r"\d+", v)])
        has = {}
        def ok(i):
            if i not in has: has[i] = get(f"{M}{l[i]}/forge-{l[i]}-installer.jar", "HEAD")[0] == 200
            return has[i]
        if not l: print(mc, "none"); continue
        step = max(1, len(l) // 12); idx = list(range(0, len(l), step)) + [len(l) - 1]
        print(mc, len(l), [(l[i], ok(i)) for i in idx])
def names():
    part("Minecraft: id and display name")
    m = js("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"); ids = {v["id"]: v["url"] for v in m["versions"]}
    print("latest", m["latest"], "first ids", list(ids)[:25]); print("ids with spaces", [i for i in ids if " " in i])
    want = [i for i in ["1.18-pre1", "1.20-rc1", "1.21.5-pre1", "1.21.5-rc1", "25w14craftmine", "1.21.11-pre2", "26.1-snapshot-3", "26.1-pre-1", "26.1-rc-1", "26.3-snapshot-2", "26.3-pre-1", "26.3-rc-1", "24w45a"] if i in ids]
    want += [i for i in list(ids)[:60] if ("pre" in i or "rc" in i or "snapshot" in i) and i not in want][:6]
    for i in want:
        d = js(ids[i]); s, b = get(d["downloads"]["client"]["url"]); v = json.loads(zipfile.ZipFile(io.BytesIO(b)).read("version.json"))
        print(repr(i), "-> id", repr(v.get("id")), "name", repr(v.get("name")))
def installs():
    part("Forge/NeoForge: what a real install leaves")
    java = os.environ.get("JAVA_HOME_21_X64", "") + "/bin/java"
    for name, u in [("neoforge 21.1.77", "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.77/neoforge-21.1.77-installer.jar"), ("forge 1.20.1-47.4.10", M + "1.20.1-47.4.10/forge-1.20.1-47.4.10-installer.jar"), ("forge 1.16.5-36.2.42", M + "1.16.5-36.2.42/forge-1.16.5-36.2.42-installer.jar")]:
        s, b = get(u); print(name, s)
        if s != 200: continue
        d = tempfile.mkdtemp(); open(d + "/i.jar", "wb").write(b); open(d + "/launcher_profiles.json", "w").write('{"profiles":{}}')
        r = subprocess.run([java, "-jar", "i.jar", "--installClient", d], cwd=d, capture_output=True, text=True, timeout=400); print("  exit", r.returncode, r.stdout[-200:].strip().replace("\n", " | "))
        p = json.loads(zipfile.ZipFile(io.BytesIO(b)).read("install_profile.json"))
        for k, v in p.get("data", {}).items():
            c = v["client"]
            if c.startswith("["):
                g, a, ver, *cl = c[1:-1].split("@")[0].split(":"); ext = c[1:-1].split("@")[1] if "@" in c else "jar"
                f = f"{d}/libraries/{g.replace('.', '/')}/{a}/{ver}/{a}-{ver}{'-' + cl[0] if cl else ''}.{ext}"
                print("   ", k, c, os.path.getsize(f) if os.path.exists(f) else "MISSING")
for f in [spaces, datapacks, natives, forge, forge_old, names, installs]: run(f)
