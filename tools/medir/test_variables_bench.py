#!/usr/bin/env python3
"""Las variables `SHARD_BENCH_*` que lee el driver están documentadas.

`python3 -m unittest discover -s tools/medir`
"""
import re
import unittest
from pathlib import Path

AQUI = Path(__file__).resolve().parent
DRIVER = AQUI.parent / "medir-renderers" / "bench_driver.rs"
README = AQUI / "README.md"

# `std::env::var("X")` y `std::env::var_os("X")`.
LECTURA = re.compile(r'env::var(?:_os)?\(\s*"(SHARD_BENCH\w*)"')


def leidas() -> set:
    return set(LECTURA.findall(DRIVER.read_text(encoding="utf-8")))


def nombra(texto: str, variable: str) -> bool:
    """La variable entera: `SHARD_BENCH` no cuenta por aparecer dentro de `SHARD_BENCH_END`."""
    return re.search(rf"(?<![A-Z0-9_]){variable}(?![A-Z0-9_])", texto) is not None


class VariablesDocumentadas(unittest.TestCase):
    def test_se_encuentran_las_variables_conocidas(self):
        # If the driver changes how it reads them, this test must not pass vacuously.
        self.assertTrue({"SHARD_BENCH", "SHARD_BENCH_INSTANCIA", "SHARD_BENCH_ICONOS", "SHARD_BENCH_RED", "SHARD_BENCH_MAX"} <= leidas())

    def test_cada_variable_leida_esta_en_el_readme(self):
        readme = README.read_text(encoding="utf-8")
        sin_doc = sorted(v for v in leidas() if not nombra(readme, v))
        self.assertEqual(sin_doc, [], "variables que lee bench_driver.rs y tools/medir/README.md no nombra")

    def test_cada_variable_leida_esta_en_la_cabecera_del_driver(self):
        cabecera = "\n".join(l for l in DRIVER.read_text(encoding="utf-8").splitlines() if l.startswith("//!"))
        sin_doc = sorted(v for v in leidas() if not nombra(cabecera, v))
        self.assertEqual(sin_doc, [], "variables que lee bench_driver.rs y su cabecera no nombra")


if __name__ == "__main__":
    unittest.main()
