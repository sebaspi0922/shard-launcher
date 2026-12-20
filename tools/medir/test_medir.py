#!/usr/bin/env python3
"""Pruebas de las herramientas de medición: `python3 -m unittest discover -s tools/medir`."""
import contextlib
import gzip
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import fixtures  # noqa: E402

AQUI = Path(__file__).resolve().parent


def fixtures_main(*args: str) -> None:
    """`fixtures.py <args>` sin que ensucie la salida de las pruebas."""
    with mock.patch.object(sys, "argv", ["fixtures.py", *args]), contextlib.redirect_stdout(io.StringIO()):
        fixtures.main()


def huellas(carpeta: Path) -> dict:
    """Ruta relativa -> sha256 de cada archivo."""
    return {p.relative_to(carpeta).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(carpeta.rglob("*")) if p.is_file()}


class UrlYCache(unittest.TestCase):
    def test_url_igual_a_la_que_pide_el_nucleo(self):
        # Copied from the error of `shard --offline content search sodium --limit 20`.
        self.assertEqual(
            fixtures.url_busqueda("sodium", 0),
            "https://api.modrinth.com/v2/search?query=sodium&facets=%5B%5B%22project_type%3Amod%22%5D%5D"
            "&index=relevance&offset=0&limit=20")

    def test_codificacion_como_form_urlencoded(self):
        self.assertEqual(fixtures.codificar("a b*c~d/é"), "a+b*c%7Ed%2F%C3%A9")

    def test_fnv64_de_referencia(self):
        # The same value as `media::tests::mismo_hash_que_el_bridge`.
        self.assertEqual(fixtures.fnv64("a"), 0xAF63DC4C8601EC8C)

    def test_consultas_vienen_del_driver(self):
        q = fixtures.consultas_del_driver()
        self.assertEqual(len(q), 20)
        self.assertEqual(len(set(q)), 20)

    def test_precarga_deja_cada_busqueda_en_su_archivo(self):
        with tempfile.TemporaryDirectory() as d:
            fixtures_main("precarga", d, "--paginas", "2")
            url = fixtures.url_busqueda("", 20)
            ruta = Path(d) / "cache" / "http" / (hashlib.sha256(url.encode()).hexdigest()[:32] + ".json")
            entrada = json.loads(ruta.read_text())
            self.assertEqual(entrada["url"], url)
            cuerpo = json.loads(entrada["body"])
            self.assertEqual(len(cuerpo["hits"]), 20)
            icono = Path(d) / "cache" / "icons" / f"{fixtures.fnv64(cuerpo['hits'][0]['icon_url']):016x}"
            self.assertTrue(icono.read_bytes().startswith(b"\x89PNG"))

    def test_url_de_proyectos_como_la_del_nucleo(self):
        # `json!(ids).to_string()` is compact and `build_url` encodes it as a form.
        self.assertEqual(fixtures.url_proyectos(["A1", "B2"]), "https://api.modrinth.com/v2/projects?ids=%5B%22A1%22%2C%22B2%22%5D")

    def test_precarga_deja_lo_que_pide_la_pestana_contenido(self):
        # Without this, opening the Contenido tab goes to the network (icons per project and by
        # SHA-1).
        with tempfile.TemporaryDirectory() as d:
            destino = Path(d) / "p"
            fixtures_main("pesada", str(destino), "--ligera")
            fixtures_main("precarga", str(destino), "--paginas", "1")
            indice = json.loads((destino / "instances" / "pesada" / "content.json").read_text())
            ids = sorted(f["project_id"] for f in indice["files"])
            url = fixtures.url_proyectos(ids)
            ruta = destino / "cache" / "http" / (hashlib.sha256(url.encode()).hexdigest()[:32] + ".json")
            proyectos = json.loads(json.loads(ruta.read_text())["body"])
            self.assertEqual([p["id"] for p in proyectos], ids)
            icono = destino / "cache" / "icons" / f"{fixtures.fnv64(proyectos[0]['icon_url']):016x}"
            self.assertTrue(icono.read_bytes().startswith(b"\x89PNG"))
            # The untracked jars (15 - 10) stay as "Modrinth does not know them", with lowercase
            # SHA-1.
            rastreados = {f["file"] for f in indice["files"]}
            sueltos = {hashlib.sha1(j.read_bytes()).hexdigest() for j in (destino / "instances" / "pesada" / "game" / "mods").glob("*.jar")
                       if j.name not in rastreados}
            self.assertEqual(len(sueltos), 5)
            guardados = json.loads((destino / "cache" / "content-icons.json").read_text())["hashes"]
            self.assertEqual(set(guardados), sueltos)
            self.assertTrue(all(c["icon"] is None for c in guardados.values()))


class Pesada(unittest.TestCase):
    def test_ligera_tiene_lo_prometido(self):
        with tempfile.TemporaryDirectory() as d:
            destino = Path(d) / "p"
            fixtures_main("pesada", str(destino), "--ligera")
            juego = destino / "instances" / "pesada" / "game"
            self.assertEqual(len(list((juego / "mods").glob("*.jar"))), 15)
            self.assertEqual(len(list((juego / "saves").glob("*/level.dat"))), 3)
            self.assertEqual(len(list((juego / "screenshots").glob("*.png"))), 10)
            indice = json.loads((destino / "instances" / "pesada" / "content.json").read_text())
            self.assertEqual(len(indice["files"]), 10)
            for f in indice["files"]:
                sha1 = hashlib.sha1((juego / "mods" / f["file"]).read_bytes()).hexdigest()
                self.assertEqual(f["sha1"], sha1)

    def test_ligera_da_los_mismos_bytes_a_otra_hora(self):
        # The jars and zips carried the current time: two runs gave different bytes.
        with tempfile.TemporaryDirectory() as d:
            for nombre, reloj in (("a", 1_700_000_000.0), ("b", 1_700_100_000.0)):
                with mock.patch("time.time", return_value=reloj):
                    fixtures_main("pesada", str(Path(d) / nombre), "--ligera")
            a, b = huellas(Path(d) / "a"), huellas(Path(d) / "b")
            self.assertGreater(len(a), 200)
            self.assertEqual(a, b)

    def test_zips_iguales_en_windows(self):
        # `ZipInfo` sets `create_system` according to the OS (0 on Windows): it is fixed to 3.
        with tempfile.TemporaryDirectory() as d:
            for nombre, plataforma in (("a", sys.platform), ("b", "win32")):
                with mock.patch.object(sys, "platform", plataforma):
                    fixtures_main("pesada", str(Path(d) / nombre), "--ligera")
            a, b = huellas(Path(d) / "a"), huellas(Path(d) / "b")
            self.assertEqual(a, b)
            with zipfile.ZipFile(next((Path(d) / "b" / "backups" / "pesada").glob("*.zip"))) as z:
                self.assertEqual({i.create_system for i in z.infolist()}, {3})

    def test_level_dat_no_depende_de_la_zlib(self):
        # Uncompressed block and fixed header: `gzip.compress` varies with the Python and zlib
        # version.
        datos = fixtures.level_dat("Mundo", 1_700_000_000_000)
        self.assertEqual(datos[:10], b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\xff")
        raiz = gzip.decompress(datos)
        self.assertIn(b"LevelName", raiz)
        self.assertEqual(datos, fixtures.level_dat("Mundo", 1_700_000_000_000))

    def test_sin_retornos_de_carro(self):
        with tempfile.TemporaryDirectory() as d:
            fixtures_main("pesada", str(Path(d) / "p"), "--ligera")
            for ruta in (Path(d) / "p").rglob("*"):
                if ruta.suffix in (".json", ".log"):
                    self.assertNotIn(b"\r", ruta.read_bytes(), ruta)

    def test_instancias_llega_a_n(self):
        with tempfile.TemporaryDirectory() as d:
            origen = Path(d) / "o"
            fixtures.escribir_json(origen / "instances" / "uno" / "instance.json", fixtures.instancia("uno", "Uno"))
            fixtures_main("instancias", str(origen), str(Path(d) / "x"), "7")
            self.assertEqual(len(list((Path(d) / "x" / "instances").glob("*/instance.json"))), 7)
            ajustes = json.loads((Path(d) / "x" / "settings.json").read_text())
            self.assertFalse(ajustes["check_updates"])
            self.assertFalse(ajustes["discord_rpc"])


@unittest.skipUnless(hasattr(os, "posix_fadvise") and sys.platform.startswith("linux"), "solo Linux")
class Herramientas(unittest.TestCase):
    def test_frio_suelta_el_archivo_de_la_cache(self):
        if os.environ.get("CI"):
            self.skipTest("en CI el disco es virtual y la caché de páginas no es fiable")
        # Only on file systems that release the page at once: on
        # tmpfs there is nothing to release and overlayfs or btrfs do it in their own way.
        base = Path.home() / ".cache"
        base.mkdir(exist_ok=True)
        tipo = subprocess.run(["stat", "-f", "-c", "%T", str(base)], capture_output=True, text=True).stdout.strip()
        if tipo not in ("ext2/ext3", "ext4", "xfs"):
            self.skipTest(f"{base} está en {tipo or 'un sistema desconocido'}")
        with tempfile.TemporaryDirectory(dir=base) as d:
            f = Path(d) / "datos.bin"
            f.write_bytes(os.urandom(4 << 20))
            f.read_bytes()
            antes = subprocess.run([sys.executable, str(AQUI / "frio.py"), "--residente", str(f)], capture_output=True, text=True).stdout
            subprocess.run([sys.executable, str(AQUI / "frio.py"), str(f)], check=True, capture_output=True)
            despues = subprocess.run([sys.executable, str(AQUI / "frio.py"), "--residente", str(f)], capture_output=True, text=True).stdout
            pct = lambda s: float(s.split("(")[1].split(" %")[0])  # noqa: E731
            if pct(antes) <= 90.0:
                self.skipTest(f"la caché de páginas soltó el archivo por su cuenta (máquina con poca memoria): {antes.strip()}")
            self.assertLess(pct(despues), 10.0, despues)

    def test_muestreo_lanza_y_termina_con_el_proceso(self):
        # Without requiring a number of samples (it depends on how long the machine takes to
        # start): one is enough.
        r = subprocess.run([sys.executable, str(AQUI / "muestreo.py"), "--lanzar", "--cada", "0.1", "--", "sleep", "1"],
                           capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        filas = r.stdout.strip().splitlines()
        self.assertEqual(filas[0], "unix_us,pss_kb,rss_kb,vmhwm_kb")
        self.assertGreaterEqual(len(filas), 2, r.stderr)
        self.assertIn(f"muestras={len(filas) - 1} ", r.stderr)
        unix_us, pss, rss, hwm = (int(x) for x in filas[1].split(","))
        self.assertGreater(pss, 0)
        self.assertGreaterEqual(hwm, rss)
        self.assertIn("pss_pico_kb=", r.stderr)


if __name__ == "__main__":
    unittest.main()
