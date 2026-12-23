#!/usr/bin/env python3
"""The bench script may only invoke callbacks that the UI still declares.

`preparar.sh` copies `bench_driver.rs` into `shard-ui` (`ui/src/bench1b.rs`);
if the UI renames a callback, the bench stops compiling and nobody notices
until someone prepares it by hand. This checks it without compiling anything.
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
    """Text between the brace at `abre` and its match."""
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
    """Global name -> declared callbacks, in the form Rust sees (underscores)."""
    salida: dict = {}
    for ruta in sorted(SLINT.rglob("*.slint")):
        texto = sin_comentarios(ruta.read_text(encoding="utf-8"))
        for m in GLOBAL.finditer(texto):
            nombres = {n.replace("-", "_") for n in CALLBACK.findall(cuerpo(texto, m.end() - 1))}
            salida.setdefault(m.group(1), set()).update(nombres)
    return salida


class BancoCompilable(unittest.TestCase):
    def test_los_callbacks_que_invoca_el_banco_existen(self):
        driver = sin_comentarios(DRIVER.read_text(encoding="utf-8"))
        invocaciones = INVOCACION.findall(driver)
        self.assertTrue(invocaciones, "no invocation found; did the script format change?")
        # Through a variable (`let st = ui.global::<X>(); st.invoke_y()`) it would not be checked.
        self.assertEqual(
            len(invocaciones), driver.count(".invoke_"), "invoke callbacks as `global::<X>().invoke_y(`"
        )
        declarados = callbacks_por_global()
        faltan = [
            f"{g}.{n}"
            for g, n in invocaciones
            if n not in declarados.get(g, set())
        ]
        self.assertEqual(
            faltan, [], f"bench_driver.rs invokes callbacks that ui/slint no longer declares: {faltan}"
        )


if __name__ == "__main__":
    unittest.main()
