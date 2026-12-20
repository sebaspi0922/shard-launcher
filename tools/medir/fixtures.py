#!/usr/bin/env python3
"""Datos de prueba para medir la UI de Shard (carpetas de datos de `--data-dir`).

  fixtures.py instancias ORIGEN DESTINO N     ORIGEN (de `shard-ui --seed`) copiado a DESTINO con N instancias
  fixtures.py pesada DESTINO [--base DIR] [--ligera]
                                              una instancia con muchos mods, mundos, capturas y copias
  fixtures.py precarga DATOS [--paginas P]    caché de Modrinth e iconos para buscar y abrir instancias sin red

`instancias` y `pesada` son deterministas: misma semilla y mismo reloj fijo
(`AHORA`, o `pesada --ahora`) dan los mismos bytes, jars y zips incluidos.
`precarga` no: `fetched_at` es la hora real, porque la caché solo vale
`TTL_BUSQUEDA` s. Solo usa la biblioteca estándar de Python 3.9 o posterior.
Los archivos se escriben en binario (UTF-8, `\\n`) y los zips fijan
`create_system`: los mismos bytes en Linux, macOS y Windows con la misma zlib.
Los PNG de las capturas (y de los iconos) los comprime zlib y su flujo cambia
entre versiones o con zlib-ng: con otra zlib los bytes de esos archivos pueden
variar (el `level.dat` y los zips van sin comprimir y no dependen de ella). Para
comparar corridas, compártase la plantilla ya generada.
"""
import argparse
import hashlib
import json
import random
import re
import shutil
import struct
import sys
import time
import zipfile
import zlib
from pathlib import Path
from urllib.parse import quote_plus

AQUI = Path(__file__).resolve().parent
BASE_MODRINTH = "https://api.modrinth.com/v2"
PAGINA = 20  # content::PAGE
TTL_BUSQUEDA = 300  # s, TTL_SEARCH de core/src/content/modrinth.rs
TTL_PROYECTOS = 30 * 60  # s, TTL_PROJECT de core/src/content/modrinth.rs
PROYECTOS_POR_PETICION = 50  # PROJECTS_CHUNK de core/src/content/icons.rs
AHORA = 1797120000  # s, reloj fijo de `pesada` (13 dic 2026): fechas de mundos, capturas y copias
FECHA_ZIP = (2026, 12, 13, 0, 0, 0)  # `ZipInfo.date_time` de los jars y zips (por defecto, la hora actual)


def escribir_json(ruta: Path, valor) -> None:
    ruta.parent.mkdir(parents=True, exist_ok=True)
    # In binary: `write_text` on Windows would change `\n` to `\r\n`.
    ruta.write_bytes((json.dumps(valor, ensure_ascii=False, indent=1) + "\n").encode("utf-8"))


def ajustes_sin_red(datos: Path) -> None:
    """check_updates y discord_rpc apagados: nada de red ni de procesos ajenos."""
    ruta = datos / "settings.json"
    ajustes = json.loads(ruta.read_text(encoding="utf-8")) if ruta.exists() else {"schema": 1, "language": "es"}
    ajustes.update(check_updates=False, discord_rpc=False)
    escribir_json(ruta, ajustes)
    ui = datos / "ui.json"
    if not ui.exists():
        ui.write_bytes(b'{"firstRunDone":true}')


# --- instancias ---------------------------------------------------------------

def instancia(ident: str, nombre: str, mc="1.21.4", cargador="vanilla", version_cargador=None, ahora=None) -> dict:
    return {
        "schema": 1, "id": ident, "name": nombre,
        "game": {"mc": mc, "loader": cargador, "loader_version": version_cargador},
        "created_at": 1779916877, "last_played": ahora, "playtime_seconds": 0,
        "java": {"path": None, "memory_mb": None, "jvm_args": None},
        "window": {"width": None, "height": None, "fullscreen": False},
        "backups": {"auto": False, "interval_hours": None, "max_count": None},
        "dev_console": False,
    }


def cmd_instancias(a) -> None:
    origen, destino = Path(a.origen), Path(a.destino)
    if origen != destino:
        if destino.exists():
            sys.exit(f"{destino} ya existe")
        shutil.copytree(origen, destino, symlinks=True)
    carpeta = destino / "instances"
    existentes = sorted(p.name for p in carpeta.iterdir() if (p / "instance.json").exists())
    if len(existentes) > a.n:
        sys.exit(f"{origen} ya tiene {len(existentes)} instancias (más que {a.n})")
    modelo = json.loads((carpeta / existentes[0] / "instance.json").read_text(encoding="utf-8"))
    for n in range(1, a.n - len(existentes) + 1):
        ident = f"bench-{n:04}"
        if (carpeta / ident).exists():
            continue
        escribir_json(carpeta / ident / "instance.json", dict(modelo, id=ident, name=f"Instancia de prueba {n:04}", last_played=None))
    ajustes_sin_red(destino)
    print(f"{destino}: {sum(1 for _ in carpeta.glob('*/instance.json'))} instancias")


# --- instancia pesada ---------------------------------------------------------

def nbt_cadena(s: str) -> bytes:
    b = s.encode()
    return struct.pack(">H", len(b)) + b


def nbt_etiqueta(tipo: int, nombre: str, carga: bytes) -> bytes:
    return bytes([tipo]) + nbt_cadena(nombre) + carga


def level_dat(nombre: str, ms: int) -> bytes:
    """`level.dat` mínimo pero válido: gzip de un NBT con `Data`."""
    datos = b"".join([
        nbt_etiqueta(8, "LevelName", nbt_cadena(nombre)),
        nbt_etiqueta(3, "GameType", struct.pack(">i", 0)),
        nbt_etiqueta(1, "Difficulty", b"\x02"),
        nbt_etiqueta(1, "allowCommands", b"\x00"),
        nbt_etiqueta(4, "LastPlayed", struct.pack(">q", ms)),
        nbt_etiqueta(3, "DataVersion", struct.pack(">i", 4189)),
        nbt_etiqueta(10, "Version", nbt_etiqueta(8, "Name", nbt_cadena("1.21.4")) + b"\x00"),
        b"\x00",
    ])
    raiz = nbt_etiqueta(10, "", nbt_etiqueta(10, "Data", datos) + b"\x00")
    return gzip_almacenado(raiz)


def gzip_almacenado(datos: bytes) -> bytes:
    """gzip con un bloque deflate sin comprimir: los mismos bytes con cualquier zlib o versión de Python
    (`gzip.compress` cambia el byte de sistema y, con zlib-ng, el flujo)."""
    assert len(datos) <= 0xFFFF
    return (b"\x1f\x8b\x08\x00" + bytes(4) + b"\x00\xff"
            + b"\x01" + struct.pack("<HH", len(datos), len(datos) ^ 0xFFFF) + datos
            + struct.pack("<II", zlib.crc32(datos), len(datos)))


def png(ancho: int, alto: int, filas) -> bytes:
    """PNG RGB de 8 bits; `filas` da los bytes de cada fila sin el filtro."""
    def trozo(tipo: bytes, d: bytes) -> bytes:
        return struct.pack(">I", len(d)) + tipo + d + struct.pack(">I", zlib.crc32(tipo + d))
    crudo = b"".join(b"\x00" + f for f in filas)
    return (b"\x89PNG\r\n\x1a\n" + trozo(b"IHDR", struct.pack(">IIBBBBB", ancho, alto, 8, 2, 0, 0, 0))
            + trozo(b"IDAT", zlib.compress(crudo, 1)) + trozo(b"IEND", b""))


def captura(rng: random.Random, ancho=1920, alto=1080, bloque=16) -> bytes:
    """1920×1080 con ruido por bloques de 16 px (se comprime, pero hay que decodificarla entera)."""
    columnas = ancho // bloque
    filas = []
    for _ in range(-(-alto // bloque)):
        px = rng.randbytes(columnas * 3)
        fila = b"".join(px[i:i + 3] * bloque for i in range(0, len(px), 3))
        filas.extend([fila] * bloque)
    return png(ancho, alto, filas[:alto])


def escribir_zip(z: zipfile.ZipFile, nombre: str, datos) -> None:
    """`writestr` con fecha y sistema fijos: sin `ZipInfo` guarda la hora actual y cada corrida da otros bytes."""
    info = zipfile.ZipInfo(nombre, FECHA_ZIP)
    info.create_system = 3  # por defecto, 0 en Windows y 3 en el resto: otros bytes según el SO
    z.writestr(info, datos, zipfile.ZIP_STORED)


def jar(rng: random.Random, ruta: Path, n: int, bytes_: int) -> str:
    manifiesto = {"schemaVersion": 1, "id": f"bench_mod_{n:03}", "version": f"1.0.{n}", "name": f"Mod de prueba {n:03}",
                  "environment": "*", "entrypoints": {}}
    with zipfile.ZipFile(ruta, "w", zipfile.ZIP_STORED) as z:
        escribir_zip(z, "fabric.mod.json", json.dumps(manifiesto))
        escribir_zip(z, "relleno.bin", rng.randbytes(bytes_))
    return hashlib.sha1(ruta.read_bytes()).hexdigest()


def cmd_pesada(a) -> None:
    destino = Path(a.destino)
    if destino.exists():
        sys.exit(f"{destino} ya existe")
    if a.base:
        shutil.copytree(a.base, destino, symlinks=True)
    ajustes_sin_red(destino)
    rng = random.Random(20261213)
    mb = 1024 * 1024
    n_jars, n_rastreados, n_mundos, n_capturas, n_copias, n_archivos, n_lineas = (
        (15, 10, 3, 10, 3, 200, 500) if a.ligera else (150, 100, 10, 100, 20, 5000, 20000))
    ident = "pesada"
    dir_inst = destino / "instances" / ident
    juego = dir_inst / "game"
    ahora = a.ahora
    escribir_json(dir_inst / "instance.json", instancia(ident, "Instancia pesada", cargador="fabric", version_cargador="0.16.10", ahora=ahora - 60))

    # Mods: 1-5 MB each (in the light version, 100-300 KB); the first n_rastreados in
    # content.json.
    (juego / "mods").mkdir(parents=True)
    rastreados = []
    for n in range(n_jars):
        tam = rng.randint(100_000, 300_000) if a.ligera else rng.randint(1 * mb, 5 * mb)
        nombre = f"bench-mod-{n:03}.jar"
        sha1 = jar(rng, juego / "mods" / nombre, n, tam)
        if n < n_rastreados:
            rastreados.append({
                "type": "mod", "file": nombre, "enabled": True, "source": "modrinth",
                "project_id": f"BENCH{n:03}", "project_name": f"Mod de prueba {n:03}", "version_id": f"VBENCH{n:03}",
                "version_number": f"1.0.{n}", "sha1": sha1, "url": f"https://cdn.modrinth.com/data/BENCH{n:03}/versions/{n}/{nombre}",
                "category": None})
    escribir_json(dir_inst / "content.json", {"schema": 1, "files": rastreados})

    # Worlds: the 5th one with n_archivos region files.
    for n in range(n_mundos):
        mundo = juego / "saves" / f"Mundo {n + 1:02}"
        mundo.mkdir(parents=True)
        (mundo / "level.dat").write_bytes(level_dat(f"Mundo {n + 1:02}", (ahora - 86400 * n) * 1000))
        if n == min(4, n_mundos - 1):
            (mundo / "region").mkdir()
            for r in range(n_archivos):
                (mundo / "region" / f"r.{r}.0.mca").write_bytes(rng.randbytes(1024))
        else:
            (mundo / "region").mkdir()
            (mundo / "region" / "r.0.0.mca").write_bytes(rng.randbytes(8192))

    # Capturas.
    (juego / "screenshots").mkdir()
    for n in range(n_capturas):
        t = time.gmtime(ahora - 3600 * n)
        nombre = time.strftime("%Y-%m-%d_%H.%M.%S", t) + f"_{n}.png"
        (juego / "screenshots" / nombre).write_bytes(captura(rng))

    # Copies (zips on disk; the list takes them from there even if they are not in backups.json).
    copias = dir_inst.parent.parent / "backups" / ident
    copias.mkdir(parents=True)
    for n in range(n_copias):
        with zipfile.ZipFile(copias / f"backup-{ahora - 86400 * (n + 1)}.zip", "w", zipfile.ZIP_STORED) as z:
            escribir_zip(z, "instance.json", (dir_inst / "instance.json").read_bytes())
            escribir_zip(z, "game/relleno.bin", rng.randbytes(10_000 if a.ligera else mb))

    # Registro.
    (juego / "logs").mkdir()
    niveles = ["INFO", "INFO", "INFO", "WARN", "ERROR"]
    with open(juego / "logs" / "latest.log", "w", encoding="utf-8", newline="\n") as f:
        for n in range(n_lineas):
            f.write(f"[12:{n // 3600 % 60:02}:{n // 60 % 60:02}] [Render thread/{niveles[n % 5]}] [net.minecraft.client.Minecraft/]: Línea de prueba {n}\n")
    total = sum(p.stat().st_size for p in dir_inst.rglob("*") if p.is_file()) + sum(p.stat().st_size for p in copias.rglob("*") if p.is_file())
    print(f"{destino}: instancia «{ident}» con {n_jars} mods ({n_rastreados} rastreados), {n_mundos} mundos, "
          f"{n_capturas} capturas, {n_copias} copias, {n_lineas} líneas de registro; {total / mb:.0f} MB")


# --- Modrinth cache and icons ------------------------------------------------------

def codificar(s: str) -> str:
    """Como `url::form_urlencoded`: se quedan `*-._` y las alfanuméricas; el espacio es `+`."""
    return quote_plus(s, safe="*").replace("~", "%7E")


def url_busqueda(texto: str, offset: int, tipo="mod", orden="relevance") -> str:
    facets = json.dumps([[f"project_type:{tipo}"]], separators=(",", ":"))
    parametros = [("query", texto), ("facets", facets), ("index", orden), ("offset", str(offset)), ("limit", str(PAGINA))]
    return f"{BASE_MODRINTH}/search?" + "&".join(f"{k}={codificar(v)}" for k, v in parametros)


def fnv64(s: str) -> int:
    h = 0xCBF29CE484222325
    for b in s.encode():
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def consultas_del_driver() -> list:
    """Las palabras de `CONSULTAS` en bench_driver.rs (la única copia de la lista)."""
    fuente = (AQUI.parent / "medir-renderers" / "bench_driver.rs").read_text(encoding="utf-8")
    m = re.search(r"const CONSULTAS: \[&str; (\d+)\] = \[(.*?)\];", fuente, re.S)
    if not m:
        sys.exit("no encuentro CONSULTAS en bench_driver.rs")
    palabras = re.findall(r'"([^"]*)"', m.group(2))
    if len(palabras) != int(m.group(1)):
        sys.exit("CONSULTAS: la longitud declarada no coincide")
    return palabras


def icono(color: int) -> bytes:
    c = bytes([(color * 53) % 256, (color * 97) % 256, (color * 31) % 256])
    return png(64, 64, [c * 64] * 64)


def pagina(texto: str, offset: int) -> dict:
    hits = []
    for i in range(PAGINA):
        n = offset + i
        pid = hashlib.sha1(f"{texto}/{n}".encode()).hexdigest()[:8]
        hits.append({
            "project_id": pid, "slug": f"proyecto-{pid}", "project_type": "mod", "title": f"{texto or 'Mod'} {n:03}",
            "description": f"Descripción de prueba del resultado {n} de «{texto}».", "author": f"autor{n % 17}",
            "icon_url": f"https://cdn.modrinth.com/data/{pid}/icon.png", "downloads": 1_000_000 - 997 * n,
            "follows": 5_000 - 7 * n, "categories": ["utility", "optimization"], "date_modified": "2026-11-30T12:00:00Z"})
    return {"hits": hits, "offset": offset, "limit": PAGINA, "total_hits": 10_000}


def url_proyectos(ids: list) -> str:
    """`GET /projects?ids=[…]` (`Modrinth::projects`): el JSON va compacto."""
    return f"{BASE_MODRINTH}/projects?ids=" + codificar(json.dumps(ids, separators=(",", ":")))


def proyecto(pid: str) -> dict:
    return {"id": pid, "slug": pid.lower(), "project_type": "mod", "title": f"Mod {pid}", "description": f"Proyecto de prueba {pid}.",
            "icon_url": f"https://cdn.modrinth.com/data/{pid}/icon.png", "downloads": 1000, "followers": 10,
            "categories": ["utility"], "updated": "2026-11-30T12:00:00Z"}


def guardar_http(http: Path, url: str, cuerpo, ahora: int) -> None:
    entrada = {"url": url, "etag": None, "last_modified": None, "fetched_at": ahora, "body": json.dumps(cuerpo)}
    (http / (hashlib.sha256(url.encode()).hexdigest()[:32] + ".json")).write_bytes(json.dumps(entrada).encode("utf-8"))


def precargar_iconos_de_instancias(datos: Path, ahora: int) -> tuple:
    """Lo que `Content::icons` (pestaña Contenido) pediría a Modrinth al abrir las instancias de `datos`.

    Los archivos con `project_id` piden `GET /projects`; los demás, su SHA-1 a `POST /version_files`
    (sin caché HTTP: se evita dejándolos en `cache/content-icons.json` como «Modrinth no lo conoce»).
    Devuelve (proyectos, hashes, iconos nuevos).
    """
    http, iconos = datos / "cache" / "http", datos / "cache" / "icons"
    proyectos, hashes = set(), {}
    for indice in sorted((datos / "instances").glob("*/content.json")):
        archivos = json.loads(indice.read_text(encoding="utf-8")).get("files", [])
        rastreados = {f["file"] for f in archivos}
        for f in archivos:
            if f.get("source") == "modrinth" and f.get("project_id"):
                proyectos.add(f["project_id"])
        for jar_ in sorted((indice.parent / "game" / "mods").glob("*.jar")):
            if jar_.name not in rastreados:
                hashes[hashlib.sha1(jar_.read_bytes()).hexdigest()] = {"icon": None, "at": ahora}
    n_iconos = 0
    ids = sorted(proyectos)
    for i in range(0, len(ids), PROYECTOS_POR_PETICION):
        lote = ids[i:i + PROYECTOS_POR_PETICION]
        cuerpo = [proyecto(pid) for pid in lote]
        guardar_http(http, url_proyectos(lote), cuerpo, ahora)
        for p in cuerpo:
            destino = iconos / f"{fnv64(p['icon_url']):016x}"
            if not destino.exists():
                destino.write_bytes(icono(int(hashlib.sha1(p["id"].encode()).hexdigest()[:8], 16)))
                n_iconos += 1
    if hashes:
        ruta = datos / "cache" / "content-icons.json"
        previa = json.loads(ruta.read_text(encoding="utf-8")) if ruta.exists() else {}
        previa.setdefault("hashes", {}).update(hashes)
        escribir_json(ruta, previa)
    return len(ids), len(hashes), n_iconos


def cmd_precarga(a) -> None:
    datos = Path(a.datos)
    http, iconos = datos / "cache" / "http", datos / "cache" / "icons"
    http.mkdir(parents=True, exist_ok=True)
    iconos.mkdir(parents=True, exist_ok=True)
    ahora = int(time.time())
    peticiones = [(q, 0) for q in consultas_del_driver()] + [("", p * PAGINA) for p in range(a.paginas)]
    n_iconos = 0
    for texto, offset in peticiones:
        url = url_busqueda(texto, offset)
        cuerpo = pagina(texto, offset)
        guardar_http(http, url, cuerpo, ahora)
        for h in cuerpo["hits"]:
            destino = iconos / f"{fnv64(h['icon_url']):016x}"
            if not destino.exists():
                destino.write_bytes(icono(int(h["project_id"], 16)))
                n_iconos += 1
    proyectos, hashes, n_iconos_inst = precargar_iconos_de_instancias(datos, ahora)
    print(f"{datos}: {len(peticiones)} búsquedas en cache/http y {n_iconos} iconos nuevos en cache/icons; "
          f"las instancias: {proyectos} proyectos rastreados, {hashes} SHA-1 sin proyecto y {n_iconos_inst} iconos nuevos; "
          f"las búsquedas valen {TTL_BUSQUEDA} s y los proyectos {TTL_PROYECTOS} s desde ahora (repetir `precarga` antes de cada corrida)")


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("instancias")
    s.add_argument("origen")
    s.add_argument("destino")
    s.add_argument("n", type=int)
    s.set_defaults(f=cmd_instancias)
    s = sub.add_parser("pesada")
    s.add_argument("destino")
    s.add_argument("--base", help="carpeta de datos que se copia antes (p. ej. la de 17 instancias)")
    s.add_argument("--ahora", type=int, default=AHORA, help="segundos desde epoch que fechan mundos, capturas y copias (por defecto, fijo)")
    s.add_argument("--ligera", action="store_true", help="versión pequeña para probar el guion (segundos, no minutos)")
    s.set_defaults(f=cmd_pesada)
    s = sub.add_parser("precarga")
    s.add_argument("datos")
    s.add_argument("--paginas", type=int, default=10, help="páginas de la búsqueda vacía (los «cargar más» de memoria)")
    s.set_defaults(f=cmd_precarga)
    a = p.parse_args()
    a.f(a)


if __name__ == "__main__":
    main()
