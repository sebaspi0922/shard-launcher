#!/usr/bin/env python3
"""Pruebas de las herramientas de medición: `python3 -m unittest discover -s tools/medir`."""
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import fixtures  # noqa: E402

AQUI = Path(__file__).resolve().parent


class UrlYCache(unittest.TestCase):
    def test_url_igual_a_la_que_pide_el_nucleo(self):
        # Copiada del error de `shard --offline content search sodium --limit 20`.
        self.assertEqual(
            fixtures.url_busqueda("sodium", 0),
            "https://api.modrinth.com/v2/search?query=sodium&facets=%5B%5B%22project_type%3Amod%22%5D%5D"
            "&index=relevance&offset=0&limit=20")

    def test_codificacion_como_form_urlencoded(self):
        self.assertEqual(fixtures.codificar("a b*c~d/é"), "a+b*c%7Ed%2F%C3%A9")

    def test_fnv64_de_referencia(self):
        # El mismo valor que `media::tests::mismo_hash_que_el_bridge`.
        self.assertEqual(fixtures.fnv64("a"), 0xAF63DC4C8601EC8C)

    def test_consultas_vienen_del_driver(self):
        q = fixtures.consultas_del_driver()
        self.assertEqual(len(q), 20)
        self.assertEqual(len(set(q)), 20)

    def test_precarga_deja_cada_busqueda_en_su_archivo(self):
        with tempfile.TemporaryDirectory() as d:
            sys.argv = ["fixtures.py", "precarga", d, "--paginas", "2"]
            fixtures.main()
            url = fixtures.url_busqueda("", 20)
            ruta = Path(d) / "cache" / "http" / (hashlib.sha256(url.encode()).hexdigest()[:32] + ".json")
            entrada = json.loads(ruta.read_text())
            self.assertEqual(entrada["url"], url)
            cuerpo = json.loads(entrada["body"])
            self.assertEqual(len(cuerpo["hits"]), 20)
            icono = Path(d) / "cache" / "icons" / f"{fixtures.fnv64(cuerpo['hits'][0]['icon_url']):016x}"
            self.assertTrue(icono.read_bytes().startswith(b"\x89PNG"))


class Pesada(unittest.TestCase):
    def test_ligera_tiene_lo_prometido(self):
        with tempfile.TemporaryDirectory() as d:
            destino = Path(d) / "p"
            sys.argv = ["fixtures.py", "pesada", str(destino), "--ligera"]
            fixtures.main()
            juego = destino / "instances" / "pesada" / "game"
            self.assertEqual(len(list((juego / "mods").glob("*.jar"))), 15)
            self.assertEqual(len(list((juego / "saves").glob("*/level.dat"))), 3)
            self.assertEqual(len(list((juego / "screenshots").glob("*.png"))), 10)
            indice = json.loads((destino / "instances" / "pesada" / "content.json").read_text())
            self.assertEqual(len(indice["files"]), 10)
            for f in indice["files"]:
                sha1 = hashlib.sha1((juego / "mods" / f["file"]).read_bytes()).hexdigest()
                self.assertEqual(f["sha1"], sha1)

    def test_instancias_llega_a_n(self):
        with tempfile.TemporaryDirectory() as d:
            origen = Path(d) / "o"
            fixtures.escribir_json(origen / "instances" / "uno" / "instance.json", fixtures.instancia("uno", "Uno"))
            sys.argv = ["fixtures.py", "instancias", str(origen), str(Path(d) / "x"), "7"]
            fixtures.main()
            self.assertEqual(len(list((Path(d) / "x" / "instances").glob("*/instance.json"))), 7)
            ajustes = json.loads((Path(d) / "x" / "settings.json").read_text())
            self.assertFalse(ajustes["check_updates"])
            self.assertFalse(ajustes["discord_rpc"])


@unittest.skipUnless(hasattr(os, "posix_fadvise") and sys.platform.startswith("linux"), "solo Linux")
class Herramientas(unittest.TestCase):
    def test_frio_suelta_el_archivo_de_la_cache(self):
        # En tmpfs no hay nada que soltar: hace falta un disco de verdad.
        base = Path.home() / ".cache"
        base.mkdir(exist_ok=True)
        tipo = subprocess.run(["stat", "-f", "-c", "%T", str(base)], capture_output=True, text=True).stdout.strip()
        if tipo in ("tmpfs", "ramfs"):
            self.skipTest(f"{base} está en {tipo}")
        with tempfile.TemporaryDirectory(dir=base) as d:
            f = Path(d) / "datos.bin"
            f.write_bytes(os.urandom(4 << 20))
            f.read_bytes()
            antes = subprocess.run([sys.executable, str(AQUI / "frio.py"), "--residente", str(f)], capture_output=True, text=True).stdout
            subprocess.run([sys.executable, str(AQUI / "frio.py"), str(f)], check=True, capture_output=True)
            despues = subprocess.run([sys.executable, str(AQUI / "frio.py"), "--residente", str(f)], capture_output=True, text=True).stdout
            pct = lambda s: float(s.split("(")[1].split(" %")[0])  # noqa: E731
            self.assertGreater(pct(antes), 90.0, antes)
            self.assertLess(pct(despues), 10.0, despues)

    def test_muestreo_lanza_y_termina_con_el_proceso(self):
        r = subprocess.run([sys.executable, str(AQUI / "muestreo.py"), "--lanzar", "--cada", "0.1", "--", "sleep", "0.5"],
                           capture_output=True, text=True, timeout=30)
        filas = r.stdout.strip().splitlines()
        self.assertEqual(filas[0], "unix_us,pss_kb,rss_kb,vmhwm_kb")
        self.assertGreaterEqual(len(filas), 3)
        unix_us, pss, rss, hwm = (int(x) for x in filas[1].split(","))
        self.assertGreater(pss, 0)
        self.assertGreaterEqual(hwm, rss)
        self.assertIn("pss_pico_kb=", r.stderr)


if __name__ == "__main__":
    unittest.main()
