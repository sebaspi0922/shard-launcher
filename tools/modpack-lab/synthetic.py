"""Made-up modpacks for `lab.py synthetic`, each with the verdict it must get."""
import hashlib
import json

from mirror import CDN, World, sha1, zip_bytes

# Failures of Shard that are already known. They do not make `synthetic` fail; take them out of
# here with the change that fixes them.
KNOWN_FAILURES = {
    "forge-1.7.10-short-version", "forge-1.8.9-short-version", "neoforge-1.20.1-long-version", "second-url",
    "forge-1.12.2", "forge-1.16.5-window-only", "forge-1.20.1-window-only", "wrong-size",
}


def mod_jar(loader: str, mod_id: str, depends=()) -> bytes:
    if loader in ("fabric", "quilt"):
        meta = {"schemaVersion": 1, "id": mod_id, "version": "1.0.0", "depends": {d: "*" for d in depends}}
        return zip_bytes({"fabric.mod.json": json.dumps(meta)})
    toml = f'modLoader="javafml"\nloaderVersion="[1,)"\nlicense="MIT"\n[[mods]]\nmodId="{mod_id}"\nversion="1.0.0"\n'
    toml += "".join(f'[[dependencies.{mod_id}]]\nmodId="{d}"\nmandatory=true\ntype="required"\nversionRange="*"\n' for d in depends)
    name = "META-INF/neoforge.mods.toml" if loader == "neoforge" else "META-INF/mods.toml"
    return zip_bytes({name: toml})


class Pack:
    def __init__(self, world: World, slug: str, minecraft: str, loader: str = "", version: str = "", expected: str = "ok"):
        self.world, self.slug, self.expected = world, slug, expected
        self.loader = loader
        self.dependencies = {"minecraft": minecraft}
        if loader:
            self.dependencies[{"fabric": "fabric-loader", "quilt": "quilt-loader"}.get(loader, loader)] = version
        self.files, self.zip = [], {}

    def url(self, name: str) -> str:
        return f"https://{CDN}/data/{self.slug}/versions/1/{name}"

    def file(self, path: str, body: bytes, urls=None, client: str = "required", serve: bool = True,
             size: int = None, **answer):
        url = self.url(path.rsplit("/", 1)[-1])
        if serve:
            self.world.put(url, body, **answer)
        self.files.append({"path": path, "hashes": {"sha1": sha1(body), "sha512": hashlib.sha512(body).hexdigest()},
                           "env": {"client": client, "server": "optional"}, "downloads": urls or [url], "fileSize": len(body) if size is None else size})
        return self

    def mod(self, mod_id: str, depends=(), **options):
        return self.file(f"mods/{mod_id}.jar", mod_jar(self.loader, mod_id, depends), **options)

    def override(self, name: str, body: bytes):
        self.zip[name] = body
        return self

    def done(self) -> dict:
        index = {"formatVersion": 1, "game": "minecraft", "versionId": "1", "name": self.slug,
                 "files": self.files, "dependencies": self.dependencies}
        body = zip_bytes({"modrinth.index.json": json.dumps(index), **self.zip})
        return {"slug": self.slug, "title": self.slug, "downloads": 0, "version_number": "1", "expected": self.expected,
                "url": self.world.put(self.url("pack.mrpack"), body), "sha1": sha1(body)}


def add_packs(world: World) -> list:
    packs = []

    def pack(*args, **options) -> Pack:
        packs.append(Pack(world, *args, **options))
        return packs[-1]

    # One of each loader and age of Minecraft.
    for slug, mc, loader, version in [
        ("vanilla-1.20.1", "1.20.1", "", ""),
        ("fabric-1.16.5", "1.16.5", "fabric", "0.19.3"),
        ("fabric-1.21.1", "1.21.1", "fabric", "0.19.3"),
        ("fabric-26.2", "26.2", "fabric", "0.19.3"),
        ("quilt-1.20.1", "1.20.1", "quilt", "0.29.2"),
        ("forge-1.12.2-old-installer", "1.12.2", "forge", "14.23.5.2847"),
        ("forge-1.12.2", "1.12.2", "forge", "14.23.5.2860"),
        ("forge-1.16.5", "1.16.5", "forge", "36.2.42"),
        ("forge-1.16.5-window-only", "1.16.5", "forge", "36.2.39"),
        ("forge-1.18.2", "1.18.2", "forge", "40.3.0"),
        ("forge-1.20.1", "1.20.1", "forge", "47.4.10"),
        ("forge-1.20.1-window-only", "1.20.1", "forge", "47.2.0"),
        ("neoforge-1.20.1", "1.20.1", "neoforge", "47.1.106"),
        ("neoforge-1.21.1", "1.21.1", "neoforge", "21.1.77"),
        ("neoforge-26.2", "26.2", "neoforge", "26.2.0.90"),
    ]:
        p = pack(slug, mc, loader, version).override("overrides/options.txt", b"lang:en_us\n")
        if loader and mc not in ("1.12.2",):
            p.mod("lab_one").mod("lab_two", depends=["lab_one"])

    # Packs write the version alone, or with the Minecraft one in front; the Maven has its own way.
    pack("forge-1.7.10-short-version", "1.7.10", "forge", "10.13.4.1614")
    pack("forge-1.8.9-short-version", "1.8.9", "forge", "11.15.1.2318")
    pack("neoforge-1.20.1-long-version", "1.20.1", "neoforge", "1.20.1-47.1.106")

    # Client and server.
    (pack("sides", "1.20.1", "fabric", "0.19.3")
        .mod("both").mod("client_only").mod("server_only", client="unsupported").mod("optional", client="optional")
        .override("overrides/config/lab.toml", b"both").override("client-overrides/config/lab.toml", b"client")
        .override("overrides/config/other.toml", b"both").override("server-overrides/server.properties", b"server"))
    # An override wins over a downloaded file with the same path.
    pack("override-over-file", "1.20.1", "fabric", "0.19.3").mod("lab_one").override(
        "overrides/mods/lab_one.jar", mod_jar("fabric", "lab_one", ["minecraft"]))
    names = pack("odd-names", "1.20.1", "fabric", "0.19.3")
    for i, name in enumerate(("[1.20.1] lab+one v1.0 (fix).jar", "ñandú-✓.jar", "100%25.jar", "a#b&c=d.jar")):
        body = mod_jar("fabric", f"m{i}")
        names.file(f"mods/{name}", body, serve=False, urls=[world.put(names.url(f"{i}.jar"), body)])
    names.override("overrides\\config\\windows.txt", b"zip made on Windows").override("overrides/config/año.txt", b"x")
    many = pack("many-files", "1.20.1", "fabric", "0.19.3")
    for i in range(400):
        many.mod(f"m{i}")

    # The hash is right and only the size is wrong: Better MC does it.
    p = pack("wrong-size", "1.20.1", "fabric", "0.19.3").mod("lab_one")
    p.mod("too_small", size=100).mod("too_large", size=17468)

    # Failures of the server that go away, and that do not.
    pack("server-hiccup", "1.20.1", "fabric", "0.19.3").mod("lab_one", fail_first=2)
    pack("server-down", "1.20.1", "fabric", "0.19.3", expected="internet").mod("lab_one", status=503)
    body = mod_jar("fabric", "mirrored")
    p = pack("second-url", "1.20.1", "fabric", "0.19.3")
    p.file("mods/mirrored.jar", body, serve=False, urls=[p.url("gone.jar"), p.url("mirror.jar")])
    world.put(p.url("mirror.jar"), body)

    # Failures of the pack.
    p = pack("wrong-hash", "1.20.1", "fabric", "0.19.3", expected="pack").mod("lab_one")
    world.put(p.url("lab_one.jar"), b"another file")
    pack("deleted-file", "1.20.1", "fabric", "0.19.3", expected="pack").mod("lab_one", serve=False)
    pack("loader-that-does-not-exist", "1.20.1", "fabric", "0.99.9", expected="pack").mod("lab_one")
    pack("forge-that-does-not-exist", "1.20.1", "forge", "47.99.99", expected="pack").mod("lab_one")
    pack("two-loaders", "1.20.1", "fabric", "0.19.3", expected="pack").dependencies["forge"] = "47.4.10"
    pack("host-not-allowed", "1.20.1", "fabric", "0.19.3", expected="pack").mod(
        "lab_one", urls=["https://example.com/lab_one.jar"])
    pack("missing-dependency", "1.20.1", "fabric", "0.19.3", expected="review").mod("lab_one", depends=["fabric-api"])
    return [p.done() for p in packs]
