# Genera las semillas de fuzz_json_red: python3 semillas_json_red.py corpus_semilla/fuzz_json_red
# El primer byte elige el lector (ver `lcore::fuzz_hooks::json_red`); el resto es
# el cuerpo. Parte de los JSON reales de core/tests/fixtures (versiones de
# Mojang, perfiles de Fabric, Launch API de Horizon, firma de la actualización)
# y de formas mínimas del resto a mano.
import json, os, sys, glob
out = sys.argv[1]
os.makedirs(out, exist_ok=True)
fx = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "tests", "fixtures")

def put(tag, name, body):
    if isinstance(body, (dict, list)):
        body = json.dumps(body).encode()
    elif isinstance(body, str):
        body = body.encode()
    open(os.path.join(out, f"{tag:02d}_{name}"), "wb").write(bytes([tag]) + body)

def leer(*partes):
    return open(os.path.join(fx, *partes), "rb").read()

for f in sorted(glob.glob(os.path.join(fx, "mojang", "*.json")) + glob.glob(os.path.join(fx, "fabric", "*.json"))):
    put(0, os.path.basename(f), open(f, "rb").read())
put(0, "version_minima", {"id": "x", "libraries": [{"name": "a.b:c:1", "natives": {"linux": "natives-linux"}, "extract": {"exclude": ["META-INF/"]}}],
    "arguments": {"game": ["--x", {"rules": [{"action": "allow", "features": {"is_demo_user": True}}], "value": ["--demo"]}],
                  "jvm": [{"rules": [{"action": "allow", "os": {"name": "osx", "version": "^10\\."}}], "value": "-XstartOnFirstThread"}]},
    "assetIndex": {"id": "..", "url": "u"}, "inheritsFrom": "1.20.1"})
put(1, "indice", {"objects": {"icons/icon_16x16.png": {"hash": "bdf48ef6b5d0d23bbb02e17d04865216179f510a", "size": 3665},
    "../escape": {"hash": "ab", "size": 1}}, "virtual": True, "map_to_resources": True})
put(2, "manifiesto", {"latest": {"release": "1.21.1", "snapshot": "24w36a"}, "versions": [
    {"id": "1.21.1", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/x/1.21.1.json", "sha1": "abc", "releaseTime": "2024-08-08T12:24:45+00:00"},
    {"id": "../x", "type": "snapshot", "url": "u"}]})
put(3, "fabric", [{"loader": {"version": "0.16.5", "stable": True}}, {"loader": {"version": "0.17.0-beta.1"}}, {"loader": {"version": "0.15.0", "stable": None}}])
put(4, "promos", {"homepage": "x", "promos": {"1.20.1-latest": "47.4.26", "1.20.1-recommended": "47.4.10", "1.7.10-latest": "10.13.4.1614", "1.12.2-recommended": "14.23.5.2860"}})
put(5, "maven", "<metadata><versioning><versions><version>1.20.1-47.4.10</version><version>1.20.1-47.3.0</version><version>1.7.10-10.13.4.1614-1.7.10</version><version>1.7.10-10.13.4.1614</version>"
    "<version>21.1.77</version><version>21.1.77-beta</version><version>26.2.0.5</version><version>26.2.1.7+snapshot-1</version></versions></versioning></metadata>")
put(6, "busqueda", {"hits": [{"project_id": "AANobbMI", "slug": "sodium", "project_type": "mod", "title": "Sodium", "description": "d", "author": "jellysquid3",
    "icon_url": "", "downloads": 100, "follows": 5, "categories": ["fabric"], "date_modified": "2024-01-01T00:00:00Z"}], "offset": 0, "limit": 20, "total_hits": 1})
put(6, "version", {"id": "v1", "project_id": "p", "name": "n", "version_number": "1.0", "game_versions": ["1.21.1"], "loaders": ["fabric"], "version_type": "beta",
    "date_published": "2024-01-01", "files": [{"hashes": {"sha1": "ABCDEF"}, "url": "https://cdn.modrinth.com/data/p/versions/v1/a.jar", "filename": "a.jar", "primary": True, "size": 1}],
    "dependencies": [{"project_id": "q", "dependency_type": "required"}]})
put(6, "por_hash", {"ABCDEF": {"id": "v1", "project_id": "p", "files": [], "dependencies": []}})
put(7, "mods", {"data": [{"id": 238222, "slug": "jei", "name": "JEI", "summary": "s", "authors": [{"name": "mezz"}], "logo": {"url": ""}, "downloadCount": 1.5e9,
    "thumbsUpCount": 3, "classId": 6, "categories": [{"name": "x"}], "dateModified": "2024"}], "pagination": {"index": 0, "pageSize": 50, "totalCount": 1}})
put(7, "archivo", {"data": {"id": 5000123, "modId": 238222, "displayName": "jei-1.0", "fileName": "../jei.jar", "releaseType": 2, "fileDate": "2024", "fileLength": 10,
    "downloadUrl": None, "gameVersions": ["1.20.1", "Forge"], "hashes": [{"value": "ABC", "algo": 1}], "dependencies": [{"modId": 1, "relationType": 3}]}})
put(8, "mrpack", {"formatVersion": 1, "game": "minecraft", "name": "Pack", "files": [
    {"path": "mods/a.jar", "hashes": {"sha1": "ab"}, "env": {"client": "required"}, "downloads": ["https://cdn.modrinth.com/data/p/versions/v/a.jar"], "fileSize": 3},
    {"path": "saves/w/datapacks/d.zip.disabled", "hashes": {"sha1": "cd"}, "downloads": []},
    {"path": "mods/", "hashes": {}}, {"path": "../x", "hashes": {}}],
    "dependencies": {"minecraft": "1.20.1", "fabric-loader": "0.15.0"}})
put(9, "curseforge", {"minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.2.0", "primary": True}, {"id": "fabric-0.1"}]},
    "name": "P", "files": [{"projectID": 1, "fileID": 2, "required": False}], "overrides": "overrides"})
put(10, "latest", {"schema": 1, "version": "0.1.9", "pub_date": "2025-01-01", "notes": "n", "notes_url": "https://x", "files": {
    "linux-x86_64-appimage": {"url": "https://x/a.AppImage", "size": 4096, "sha256": "0" * 64,
    "signature": leer("update", "payload-0.1.9.minisig").decode()}}})
put(11, "mmc_pack", {"formatVersion": 1, "components": [{"uid": "net.minecraft", "version": "1.21.4"}, {"uid": "net.neoforged", "version": "21.1.77"}]})
put(11, "instance_cfg", "[General]\nname=\"Mi instancia\"\nOverrideMemory=true\nMaxMemAlloc=4096\nOverrideJavaArgs=true\nJvmArgs=-Xmx2G -XX:+UseG1GC\n"
    "OverrideWindow=true\nMinecraftWinWidth=854\nMinecraftWinHeight=480\nlastLaunchTime=1700000000000\ntotalTimePlayed=3600\n")
put(12, "perfiles", {"profiles": {"abc": {"name": " Mi perfil ", "lastVersionId": "fabric-loader-0.15.0-1.20.1", "gameDir": "/x", "type": "custom", "lastUsed": "2024"},
    "def": {"lastVersionId": "1.20.1-forge-47.2.0"}, "ghi": {"lastVersionId": "neoforge-21.1.77"}}})
put(12, "version_hereda", {"id": "x", "inheritsFrom": "1.20.1"})
put(13, "instancia", {"id": "mundo-1700000000", "name": " Mundo ", "mcVersion": "1.21.4", "loaderType": "neoforge", "loaderVersion": "21.1.77",
    "createdAt": 1700000000, "lastPlayed": 5, "playtimeSeconds": 9, "memoryMb": 4096, "jvmArgs": "-Xmx1G -Dx=y", "devMode": True})
put(13, "backups", [{"id": "backup-1", "createdAt": 1, "sizeBytes": 2, "pinned": True, "label": "l", "automatic": False}])
put(13, "fuentes", {"mods/a.jar": {"download_url": "https://cdn.modrinth.com/x", "sha1": "ab", "project_id": "p"}, "shaderpacks/b.zip.disabled": {}})
put(14, "sums", ("0" * 64 + "  horizon-linux-x86_64.tar.gz\n" + "A" * 64 + " *horizon-windows-x86_64.zip\n"))
put(14, "launch_api", leer("horizon", "client-launch-api.json") + b"\0" + leer("horizon", "prepare-launch-api.json"))
put(14, "progreso", '{"message":"hola"}\n{"fraction":1.5}\n{"error":"x"}\n{"fraction":-3}\n')
put(15, "sesion", {"accessToken": "a", "clientToken": "c", "selectedProfile": {"id": "11111111-2222-3333-4444-555555555555", "name": "Steve"}})
put(15, "metadatos", {"meta": {"serverName": "x"}, "skinDomains": ["a.b"]})
put(15, "artefacto", {"version": "1.2", "download_url": "https://x", "checksums": {"sha1": "ab", "sha256": None}})
