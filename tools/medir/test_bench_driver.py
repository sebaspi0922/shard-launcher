#!/usr/bin/env python3
"""El guion del banco solo puede invocar callbacks que la UI todavía declara.

`preparar.sh` copia `bench_driver.rs` dentro de `shard-ui` (`ui/src/bench1b.rs`);
si la UI renombra un callback, el banco deja de compilar y nadie se entera
hasta que alguien lo prepara a mano. Aquí se comprueba sin compilar nada.
"""
import re
import unittest
from pathlib import Path

RAIZ = Path(__file__).resolve().parents[2]
DRIVER = RAIZ / "tools" / "medir-renderers" / "bench_driver.rs"
SLINT = RAIZ / "ui" / "slint"

INVOCACION = re.compile(r"global::<(\w+)>\(\)\s*\.invoke_(\w+)\(")
GLOBAL = re.compile(r"\bglobal\s+(\w+)\s*\{")
CALLBACK = re.compile(r"\bcallback\s+([\w-]+)")


def sin_comentarios(texto: str) -> str:
    texto = re.sub(r"/\*.*?\*/", "", texto, flags=re.S)
    return re.sub(r"//[^\n]*", "", texto)


def cuerpo(texto: str, abre: int) -> str:
    """Texto entre la llave en `abre` y su pareja."""
    nivel = 0
    for i in range(abre, len(texto)):
        if texto[i] == "{":
            nivel += 1
        elif texto[i] == "}":
            nivel -= 1
            if nivel == 0:
                return texto[abre + 1 : i]
    return texto[abre + 1 :]


def callbacks_por_global() -> dict:
    """Nombre del global -> callbacks declarados, con la forma que ve Rust (guiones bajos)."""
    salida: dict = {}
    for ruta in sorted(SLINT.rglob("*.slint")):
        texto = sin_comentarios(ruta.read_text(encoding="utf-8"))
        for m in GLOBAL.finditer(texto):
            nombres = {n.replace("-", "_") for n in CALLBACK.findall(cuerpo(texto, m.end() - 1))}
            salida.setdefault(m.group(1), set()).update(nombres)
    return salida


class BancoCompilable(unittest.TestCase):
    def test_los_callbacks_que_invoca_el_banco_existen(self):
        invocaciones = INVOCACION.findall(sin_comentarios(DRIVER.read_text(encoding="utf-8")))
        self.assertTrue(invocaciones, "no se encontró ninguna invocación; ¿cambió el formato del guion?")
        declarados = callbacks_por_global()
        faltan = [
            f"{g}.{n}"
            for g, n in invocaciones
            if n not in declarados.get(g, set())
        ]
        self.assertEqual(
            faltan, [], f"bench_driver.rs invoca callbacks que ui/slint ya no declara: {faltan}"
        )


if __name__ == "__main__":
    unittest.main()
