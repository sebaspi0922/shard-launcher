"""A made-up internet for the modpack lab, served on this computer.

`World` holds what each host answers and `serve` puts it behind a local HTTPS proxy with its
own certificate authority. Shard runs unmodified: it only gets `HTTPS_PROXY` and
`SSL_CERT_FILE`, so its real URLs, host lists, hashes and redirects are exercised.

The Mojang and Fabric JSON come from `core/tests/fixtures/`, with every library replaced by a
few bytes of ours. The Forge and NeoForge ones only copy the layout of the real ones. Nothing
here is a game: no jar of this mirror can be played.
"""
import contextlib
import gzip
import hashlib
import io
import json
import os
import shutil
import ssl
import subprocess
import tarfile
import tempfile
import threading
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote, urlsplit

REPO = Path(__file__).resolve().parents[2]
FIXTURES = REPO / "core" / "tests" / "fixtures"

FORGE = "maven.minecraftforge.net"
NEOFORGE = "maven.neoforged.net"
CDN = "cdn.modrinth.com"

# Minecraft version -> (fixture it copies, Java it asks for)
MINECRAFT = {
    "1.7.10": ("1.8.9", 8),
    "1.8.9": ("1.8.9", 8),
    "1.12.2": ("1.12.2", 8),
    "1.16.5": ("1.16.5", 8),
    "1.18.2": ("1.20.1", 17),
    "1.20.1": ("1.20.1", 17),
    "1.21.1": ("1.20.1", 21),
    "26.2": ("26.2", 25),
}


def sha1(data: bytes) -> str:
    return hashlib.sha1(data).hexdigest()


def zip_bytes(files: dict) -> bytes:
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in files.items():
            z.writestr(zipfile.ZipInfo(name, (2026, 1, 1, 0, 0, 0)), data)
    return out.getvalue()


class World:
    """What each `https://host/path` answers."""

    def __init__(self):
        self.answers = {}
        self.requests = {}
        self.lock = threading.Lock()

    def put(self, url: str, body: bytes = b"", status: int = 200, fail_first: int = 0, location: str = ""):
        """`fail_first`: that many 503 before the real answer."""
        parts = urlsplit(url)
        self.answers[(parts.netloc, unquote(parts.path))] = [status, body, fail_first, location]
        return url

    def maven(self, url: str, body: bytes):
        self.put(url, body)
        self.put(url + ".sha1", sha1(body).encode())

    def answer(self, host: str, path: str):
        key = (host, unquote(urlsplit(path).path))
        with self.lock:
            self.requests[key] = self.requests.get(key, 0) + 1
            entry = self.answers.get(key)
            if entry is None:
                return 404, b"not in the mirror", ""
            if entry[2] > 0:
                entry[2] -= 1
                return 503, b"try again", ""
            return entry[0], entry[1], entry[3]


# --------------------------------------------------------------------------- the game


def add_minecraft(world: World):
    entries = []
    for mc, (fixture, java) in MINECRAFT.items():
        info = json.loads((FIXTURES / "mojang" / f"{fixture}.json").read_text())
        info["id"] = mc
        info["javaVersion"]["majorVersion"] = java
        for lib in info["libraries"]:
            files = lib.get("downloads", {})
            for f in [files.get("artifact"), *files.get("classifiers", {}).values()]:
                if f:
                    fill(world, f, zip_bytes({"lib.txt": f["path"]}))
        for name, f in info["downloads"].items():
            f["url"] = f"https://piston-data.mojang.com/lab/{mc}/{name}.jar"
            fill(world, f, zip_bytes({"client.txt": f"{mc} {name}"}))
        for logging in info.get("logging", {}).values():
            fill(world, logging["file"], b"<Configuration/>")
        assets = {}
        for i in range(3):
            data = f"asset {mc} {i}".encode()
            digest = sha1(data)
            assets[f"minecraft/lab/{i}.txt"] = {"hash": digest, "size": len(data)}
            world.put(f"https://resources.download.minecraft.net/{digest[:2]}/{digest}", data)
        index = json.dumps({"objects": assets}).encode()
        info["assetIndex"].update(id=f"lab-{mc}", url=f"https://piston-meta.mojang.com/lab/{mc}/assets.json")
        info["assets"] = f"lab-{mc}"
        fill(world, info["assetIndex"], index)
        raw = json.dumps(info).encode()
        url = world.put(f"https://piston-meta.mojang.com/lab/{mc}/{mc}.json", raw)
        entries.append({"id": mc, "type": "release", "url": url, "sha1": sha1(raw),
                        "time": info["time"], "releaseTime": info["releaseTime"], "complianceLevel": 1})
    manifest = {"latest": {"release": "26.2", "snapshot": "26.2"}, "versions": entries[::-1]}
    world.put("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json", json.dumps(manifest).encode())


def fill(world: World, f: dict, body: bytes):
    f.update(sha1=sha1(body), size=len(body))
    world.put(f["url"], body)


def maven_path(name: str) -> str:
    group, artifact, version, *classifier = name.split(":")
    tail = "-".join([artifact, version, *classifier])
    return f"{group.replace('.', '/')}/{artifact}/{version}/{tail}.jar"


# --------------------------------------------------------------------------- the loaders


def add_fabric_like(world: World, flavor: str, loader: str, versions):
    """Fabric and Quilt: a metadata server gives the profile."""
    base = {"fabric": "https://meta.fabricmc.net/v2", "quilt": "https://meta.quiltmc.org/v3"}[flavor]
    for mc in versions:
        profile = json.loads((FIXTURES / "fabric" / "fabric-loader-0.19.3-1.20.1.json").read_text())
        profile.update(id=f"{flavor}-loader-{loader}-{mc}", inheritsFrom=mc)
        if flavor == "quilt":
            profile["mainClass"] = "org.quiltmc.loader.impl.launch.knot.KnotClient"
        for lib in profile["libraries"]:
            body = zip_bytes({"lib.txt": lib["name"]})
            for key in ("md5", "sha256", "sha512"):
                lib.pop(key, None)
            lib.update(sha1=sha1(body), size=len(body))
            world.maven(lib["url"] + maven_path(lib["name"]), body)
        world.put(f"{base}/versions/loader/{mc}", json.dumps([{"loader": {"version": loader, "stable": True}}]).encode())
        world.put(f"{base}/versions/loader/{mc}/{loader}/profile/json", json.dumps(profile).encode())


# Runs like the official installer does with `--installClient <folder>`: it asks for
# `launcher_profiles.json` and the vanilla jar, and writes the profile and one generated library.
# With `window-only.txt` inside it does not know the option. With `--from <file> --to <file>` it is
# the processor of those installers.
INSTALLER = """
import java.io.*; import java.nio.file.*;
public class Installer {
  static class UnrecognizedOptionException extends RuntimeException {
    UnrecognizedOptionException(String option) { super(option + " is not a recognized option"); }
  }
  static byte[] read(String name) throws IOException {
    try (InputStream in = Installer.class.getResourceAsStream(name)) {
      ByteArrayOutputStream out = new ByteArrayOutputStream(); byte[] b = new byte[8192]; int n;
      while ((n = in.read(b)) > 0) out.write(b, 0, n);
      return out.toByteArray();
    }
  }
  public static void main(String[] a) throws Exception {
    if (Installer.class.getResource("/window-only.txt") != null && a.length == 2) throw new UnrecognizedOptionException("installClient");
    if (a.length == 4) { Files.createDirectories(Paths.get(a[3]).getParent()); Files.copy(Paths.get(a[1]), Paths.get(a[3])); return; }
    if (a.length != 2 || !a[0].equals("--installClient")) { System.err.println("bad arguments"); System.exit(1); }
    Path root = Paths.get(a[1]);
    String[] plan = new String(read("/plan.txt"), "UTF-8").split("\\n");
    if (!Files.exists(root.resolve("launcher_profiles.json"))) { System.err.println("no launcher profile"); System.exit(1); }
    if (!Files.exists(root.resolve("versions/" + plan[0] + "/" + plan[0] + ".jar"))) { System.err.println("no vanilla jar"); System.exit(1); }
    Path json = root.resolve("versions/" + plan[1] + "/" + plan[1] + ".json");
    Files.createDirectories(json.getParent()); Files.write(json, read("/version.json"));
    Path lib = root.resolve("libraries/" + plan[2]);
    Files.createDirectories(lib.getParent()); Files.write(lib, read("/generated.jar"));
  }
}
"""


def compile_installer() -> dict[str, bytes]:
    with tempfile.TemporaryDirectory() as tmp:
        src = Path(tmp) / "Installer.java"
        src.write_text(INSTALLER)
        subprocess.run(["javac", "--release", "8", "-Xlint:-options", str(src)], check=True, capture_output=True, cwd=tmp)
        return {f.name: f.read_bytes() for f in Path(tmp).glob("*.class")}


def add_modern_installer(world: World, repo: str, artifact: str, full: str, version_id: str, mc: str, classes: dict[str, bytes],
                         window_only: bool = False):
    """Forge from 1.12.2-14.23.5.2851 on, and NeoForge.

    With `window_only`, an installer from before 2024: the client is only installed from its window,
    and the patched client is not in the version JSON, only in `install_profile.json`.
    """
    group, name = artifact.rsplit("/", 1)
    generated = f"{artifact}/{full}/{name}-{full}-client.jar"
    helper = f"net.lab:helper:{full}"
    body = zip_bytes({"lib.txt": helper})
    url = f"https://{urlsplit(repo).netloc}{urlsplit(repo).path}/{maven_path(helper)}"
    world.maven(url, body)
    profile = {
        "id": version_id, "inheritsFrom": mc, "type": "release",
        "time": "2026-01-01T00:00:00+00:00", "releaseTime": "2026-01-01T00:00:00+00:00",
        "mainClass": "net.lab.ModLauncher",
        "libraries": [
            {"name": helper, "downloads": {"artifact": {"path": maven_path(helper), "url": url, "sha1": sha1(body), "size": len(body)}}},
            {"name": f"{group.replace('/', '.')}:{name}:{full}:client",
             "downloads": {"artifact": {"path": generated, "url": "", "sha1": "", "size": 0}}},
        ],
    }
    if mc.startswith("1.12"):
        profile["minecraftArguments"] = "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} " \
            "--assetsDir ${assets_root} --assetIndex ${assets_index_name} --uuid ${auth_uuid} --accessToken ${auth_access_token} " \
            "--userType ${user_type} --tweakClass net.lab.Tweaker"
    else:
        profile["arguments"] = {
            "game": ["--launchTarget", "forgeclient"],
            "jvm": ["-DignoreList=client-extra,${version_name}.jar", "-DlibraryDirectory=${library_directory}",
                    "-p", "${library_directory}/" + maven_path(helper)],
        }
    program = {"META-INF/MANIFEST.MF": "Manifest-Version: 1.0\r\nMain-Class: Installer\r\n\r\n", **classes}
    install = {"spec": 1, "version": version_id, "json": "/version.json", "minecraft": mc}
    extra = {}
    if window_only:
        profile["libraries"].pop()
        client = zip_bytes({"client.txt": full})
        tool = {"name": "net.lab:step:1:fatjar",
                "downloads": {"artifact": {"path": "net/lab/step/1/step-1-fatjar.jar", "url": ""}}}
        install |= {
            "data": {"CLIENT": {"client": "/data/client.jar", "server": "/data/server.jar"},
                     "PATCHED": {"client": f"[{group.replace('/', '.')}:{name}:{full}:client]", "server": "''"},
                     "PATCHED_SHA": {"client": f"'{sha1(client)}'", "server": "''"}},
            "processors": [{"jar": tool["name"], "classpath": [], "args": ["--from", "{CLIENT}", "--to", "{PATCHED}"],
                            "outputs": {"{PATCHED}": "{PATCHED_SHA}"}}],
            "libraries": [tool],
        }
        extra = {"window-only.txt": "", "data/client.jar": client,
                 "maven/net/lab/step/1/step-1-fatjar.jar": zip_bytes(program)}
    raw = json.dumps(profile).encode()
    jar = zip_bytes({
        **program,
        **extra,
        "install_profile.json": json.dumps(install),
        "version.json": raw,
        "generated.jar": zip_bytes({"client.txt": full}),
        "plan.txt": f"{mc}\n{version_id}\n{generated}",
    })
    world.maven(f"{repo}/{artifact}/{full}/{name}-{full}-installer.jar", jar)


def add_legacy_installer(world: World, mc: str, full: str):
    """Forge up to 1.12.2-14.23.5.2847: the profile and the universal jar are inside."""
    launchwrapper = "net.minecraft:launchwrapper:1.12"
    scala = "org.scala-lang:scala-library:2.11.1"
    world.maven(f"https://libraries.minecraft.net/{maven_path(launchwrapper)}", zip_bytes({"lib.txt": launchwrapper}))
    # The profiles of the time point to http://files.minecraftforge.net/maven/.
    path = maven_path(scala)
    body = zip_bytes({"lib.txt": scala})
    world.maven(f"https://{FORGE}/{path}", body)
    for suffix in ("", ".sha1"):
        for scheme in ("http", "https"):
            world.put(f"{scheme}://files.minecraftforge.net/maven/{path}{suffix}", status=301,
                      location=f"https://{FORGE}/{path}{suffix}")
    profile = {
        "install": {"profileName": "Forge", "target": f"{mc}-forge{full}", "path": f"net.minecraftforge:forge:{full}",
                    "version": f"Forge {full}", "filePath": f"forge-{full}-universal.jar", "minecraft": mc},
        "versionInfo": {
            "id": f"{mc}-forge{full}", "type": "release",
            "time": "2015-01-01T00:00:00+00:00", "releaseTime": "2015-01-01T00:00:00+00:00",
            "minecraftArguments": "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} "
                                  "--assetsDir ${assets_root} --assetIndex ${assets_index_name} --uuid ${auth_uuid} "
                                  "--accessToken ${auth_access_token} --tweakClass net.lab.Tweaker",
            "mainClass": "net.minecraft.launchwrapper.Launch", "inheritsFrom": mc,
            "libraries": [
                {"name": f"net.minecraftforge:forge:{full}", "url": "http://files.minecraftforge.net/maven/"},
                {"name": launchwrapper, "serverreq": True},
                {"name": scala, "url": "http://files.minecraftforge.net/maven/", "checksums": [sha1(body)],
                 "serverreq": True, "clientreq": True},
            ],
        },
    }
    jar = zip_bytes({"install_profile.json": json.dumps(profile),
                     f"forge-{full}-universal.jar": zip_bytes({"forge.txt": full})})
    world.maven(f"https://{FORGE}/net/minecraftforge/forge/{full}/forge-{full}-installer.jar", jar)


def metadata_xml(versions) -> bytes:
    body = "".join(f"<version>{v}</version>" for v in versions)
    return f"<metadata><versioning><versions>{body}</versions></versioning></metadata>".encode()


def add_forge_like(world: World):
    classes = compile_installer()
    # As they are named in the real Maven: until 1.10 the version can end in the branch.
    legacy = {"1.7.10": "1.7.10-10.13.4.1614-1.7.10", "1.8.9": "1.8.9-11.15.1.2318-1.8.9", "1.12.2": "1.12.2-14.23.5.2847"}
    window_only = {"1.12.2": "1.12.2-14.23.5.2860", "1.16.5": "1.16.5-36.2.39", "1.20.1": "1.20.1-47.2.0"}
    modern = {"1.16.5": "1.16.5-36.2.42", "1.18.2": "1.18.2-40.3.0", "1.20.1": "1.20.1-47.4.10"}
    for mc, full in legacy.items():
        add_legacy_installer(world, mc, full)
    for builds in (window_only, modern):
        for mc, full in builds.items():
            add_modern_installer(world, f"https://{FORGE}", "net/minecraftforge/forge", full, full.replace("-", "-forge-", 1),
                                 mc, classes, window_only=builds is window_only)
    world.put(f"https://{FORGE}/net/minecraftforge/forge/maven-metadata.xml", metadata_xml([*modern.values(), *window_only.values(), *legacy.values()]))
    world.put("https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json", b'{"promos":{}}')
    neo = f"https://{NEOFORGE}/releases"
    for mc, full in {"1.21.1": "21.1.77", "26.2": "26.2.0.90"}.items():
        add_modern_installer(world, neo, "net/neoforged/neoforge", full, f"neoforge-{full}", mc, classes)
    add_modern_installer(world, neo, "net/neoforged/forge", "1.20.1-47.1.106", "1.20.1-forge-47.1.106", "1.20.1", classes)
    world.put(f"{neo}/net/neoforged/neoforge/maven-metadata.xml", metadata_xml(["21.1.77", "26.2.0.90"]))
    world.put(f"{neo}/net/neoforged/forge/maven-metadata.xml", metadata_xml(["1.20.1-47.1.106"]))


def add_java(world: World):
    """Temurin packages whose `java` says it is that version and runs the one of this computer."""
    real = shutil.which("java")
    for major, version in {8: "1.8.0_492", 16: "16.0.2", 17: "17.0.19", 21: "21.0.11", 25: "25.0.3"}.items():
        script = (f"#!/bin/sh\ncase \"$1\" in -XshowSettings*)\n  echo '    java.version = {version}' >&2\n"
                  f"  echo '    java.vendor = Lab' >&2; exit 0;;\nesac\nexec '{real}' \"$@\"\n").encode()
        raw = io.BytesIO()
        with tarfile.open(fileobj=raw, mode="w") as tar:
            entry = tarfile.TarInfo(f"jdk-{version}-jre/bin/java")
            entry.size, entry.mode = len(script), 0o755
            tar.addfile(entry, io.BytesIO(script))
        body = gzip.compress(raw.getvalue(), mtime=0)
        name = f"OpenJDK{major}U-jre_lab.tar.gz"
        link = world.put(f"https://github.com/adoptium/temurin{major}-binaries/releases/download/lab/{name}", body)
        package = {"link": link, "name": name, "checksum": hashlib.sha256(body).hexdigest(), "size": len(body)}
        world.put(f"https://api.adoptium.net/v3/assets/latest/{major}/hotspot", json.dumps([{"binary": {"package": package}}]).encode())


def base_world() -> World:
    world = World()
    add_minecraft(world)
    add_fabric_like(world, "fabric", "0.19.3", ["1.16.5", "1.20.1", "1.21.1", "26.2"])
    add_fabric_like(world, "quilt", "0.29.2", ["1.20.1"])
    add_forge_like(world)
    add_java(world)
    return world


# --------------------------------------------------------------------------- the proxy


def certificates(folder: Path, hosts) -> tuple:
    """A certificate authority of one use and a certificate signed by it for `hosts`."""
    def openssl(*args):
        subprocess.run(["openssl", *args], check=True, capture_output=True, cwd=folder)

    key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"]
    openssl("req", "-x509", *key, "-keyout", "ca.key", "-out", "ca.pem", "-days", "2",
            "-subj", "/CN=modpack-lab CA", "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    openssl("req", *key, "-keyout", "leaf.key", "-out", "leaf.csr", "-subj", "/CN=modpack-lab")
    names = ",".join(f"DNS:{h}" for h in sorted(hosts))
    (folder / "leaf.ext").write_text(f"subjectAltName={names}\nkeyUsage=digitalSignature\nauthorityKeyIdentifier=keyid\n")
    openssl("x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial",
            "-out", "leaf.pem", "-days", "2", "-extfile", "leaf.ext")
    return folder / "ca.pem", folder / "leaf.pem", folder / "leaf.key"


def handler_for(world: World, context: ssl.SSLContext):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        host = None

        def do_CONNECT(self):
            self.host = self.path.rsplit(":", 1)[0]
            self.connection.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            try:
                self.connection = context.wrap_socket(self.connection, server_side=True)
            except OSError:
                self.close_connection = True
                return
            self.rfile = self.connection.makefile("rb")
            self.wfile = self.connection.makefile("wb", 0)
            self.close_connection = False

        def do_GET(self):
            # Without CONNECT it is a plain http request, with the whole URL.
            host, path = (self.host, self.path) if self.host else (urlsplit(self.path).netloc, urlsplit(self.path).path)
            status, body, location = world.answer(host, path)
            self.send_response(status)
            if location:
                self.send_header("Location", location)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)

        do_HEAD = do_GET

        def log_message(self, *_):
            pass

    return Handler


class QuietServer(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 128

    def handle_error(self, *_):
        """A client that hangs up halfway is normal here: Shard aborts the other downloads."""


@contextlib.contextmanager
def serve(world: World):
    """Serves `world` and gives the environment that makes a program use it."""
    with tempfile.TemporaryDirectory(prefix="modpack-lab-") as tmp:
        hosts = {host for host, _ in world.answers} | {CDN, "github.com", "gitlab.com"}
        ca, cert, key = certificates(Path(tmp), hosts)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        server = QuietServer(("127.0.0.1", 0), handler_for(world, context))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        proxy = f"http://127.0.0.1:{server.server_port}"
        env = {k: v for k, v in os.environ.items() if k.lower() not in ("no_proxy", "all_proxy", "ssl_cert_dir")}
        env.update(HTTPS_PROXY=proxy, HTTP_PROXY=proxy, https_proxy=proxy, http_proxy=proxy, SSL_CERT_FILE=str(ca))
        try:
            yield env
        finally:
            server.shutdown()
            server.server_close()
