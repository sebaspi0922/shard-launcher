#!/usr/bin/env python3
"""Property tests for `licencias.compatible` (the license filter against GPLv3):
`python3 -I tools/test_licencias.py`. Standard library only, no network and with a
fixed seed.

The oracle evaluates a tree that is built before printing the expression (AND
binds tighter than OR), so it does not repeat the parser in licencias.py. Malformed
expressions come from spoiling a well-formed one in a way that always invalidates it.
"""
import contextlib
import importlib.util
import io
import json
import random
import unittest
from pathlib import Path
from unittest import mock

# With `-I` the script's folder is not in sys.path: it is loaded by path.
_spec = importlib.util.spec_from_file_location("licencias", Path(__file__).resolve().parent / "licencias.py")
lic = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(lic)

SEMILLA = 20260215
CASOS = 3000  # cada propiedad: unos pocos segundos como mucho

# Licenses in the filter (without those that already carry an exception) and
# "license WITH exception" pairs.
COMPATIBLES = [x for x in sorted(lic.OK) if " WITH " not in x]
CON_EXCEPCION = [tuple(x.split(" WITH ")) for x in sorted(lic.OK) if " WITH " in x]
# Well formed but outside the filter.
INCOMPATIBLES = [
    "GPL-2.0-only", "GPL-2.0-or-later", "AGPL-3.0-only", "LGPL-2.1-only", "Apache-1.1", "BUSL-1.1",
    "SSPL-1.0", "LicenseRef-Incompatible", "LicenseRef-Slint-Royalty-free-2.0", "DocumentRef-x:LicenseRef-y",
]
EXCEPCIONES = ["LLVM-exception", "Classpath-exception-2.0", "GCC-exception-3.1", "Bison-exception-2.2"]
# A token in place of an identifier (or of an exception) invalidates the whole expression.
TOKENS_MALOS = [
    "MIT$", "-MIT", "Apache_2.0", "MIT,Apache-2.0", "**", "?", ":", "DocumentRef-x:", "DocumentRef-:LicenseRef-y",
    "DocumentRef-x:LicenseRef-", "LicenseRef-a:b", "DocumentRef-x:LicenseRef-y:z", "AND", "OR", "WITH", "MIT;",
]
OPERADORES = ["AND", "OR", "/"]


# --- Oracle: evaluates the tree, never the text -----------------------------

def evaluar(nodo) -> bool:
    tipo = nodo[0]
    if tipo == "id":
        return nodo[1] in lic.OK
    if tipo == "con":
        return f"{nodo[1]} WITH {nodo[2]}" in lic.OK
    hijos = [evaluar(h) for h in nodo[1]]
    return all(hijos) if tipo == "and" else any(hijos)


# --- Generator: tree -> list of tokens (type, text) -> text -----------------------

def hoja(r: random.Random):
    x = r.random()
    if x < 0.45:
        return ("id", r.choice(COMPATIBLES))
    if x < 0.65:
        return ("id", r.choice(INCOMPATIBLES))
    if x < 0.75:
        return ("con", *r.choice(CON_EXCEPCION))
    if x < 0.85:
        return ("con", r.choice(COMPATIBLES + INCOMPATIBLES[:6]), r.choice(EXCEPCIONES))
    if x < 0.93:
        return ("id", "LicenseRef-" + "".join(r.choices("abcXYZ019.-", k=r.randint(1, 8))))
    return ("id", f"DocumentRef-{r.choice(['x', 'ext', 'a.b'])}:LicenseRef-{r.choice(['y', 'z-1'])}")


def arbol(r: random.Random, prof: int):
    if prof == 0 or r.random() < 0.3:
        return hoja(r)
    return (r.choice(["and", "or"]), [arbol(r, prof - 1) for _ in range(r.choice([2, 2, 3]))])


def tokens(nodo, padre, r: random.Random, sal: list) -> None:
    """Prints the tree: parentheses where they are needed (an OR inside an AND) and,
    at random, extra ones."""
    n = 1 if (nodo[0] == "or" and padre == "and") else 0
    while r.random() < 0.2:
        n += 1
    sal.extend(("(", "(") for _ in range(n))
    if nodo[0] == "id":
        sal.append(("id", nodo[1]))
    elif nodo[0] == "con":
        sal += [("id", nodo[1]), ("with", "WITH"), ("exc", nodo[2])]
    else:
        for i, h in enumerate(nodo[1]):
            if i:
                if nodo[0] == "and":
                    sal.append(("and", "AND"))
                else:
                    sal.append(r.choice([("or", "OR"), ("barra", "/")]))
            tokens(h, nodo[0], r, sal)
    sal.extend((")", ")") for _ in range(n))


def profundidad(toks) -> int:
    p = m = 0
    for tipo, _ in toks:
        p += (tipo == "(") - (tipo == ")")
        m = max(m, p)
    return m


def imprimir(toks, r: random.Random, pegar: int = -1) -> str:
    """Joins the tokens with random spaces, tabs or newlines and,
    next to parentheses and `/`, sometimes with no separator. `pegar`: the gap that
    is left without a separator (token stuck to its neighbor)."""
    sal = [r.choice(["", " "])]
    for i, (tipo, texto) in enumerate(toks):
        if i:
            ant = toks[i - 1][0]
            if i == pegar:
                sep = ""
            elif ant in ("(", ")", "barra") or tipo in ("(", ")", "barra"):
                sep = r.choice(["", "", " ", "  ", "\t"])
            else:
                sep = r.choice([" ", " ", "  ", "\t", "\n"])
            sal.append(sep)
        sal.append(texto)
    sal.append(r.choice(["", "", " ", "\n"]))
    return "".join(sal)


def bien_formada(r: random.Random):
    """(tree, token list) with at most 4 levels of parentheses."""
    while True:
        t = arbol(r, r.randint(1, 5))
        toks: list = []
        tokens(t, None, r, toks)
        if profundidad(toks) <= 4:
            return t, toks


def incompatible(r: random.Random):
    while True:
        t = arbol(r, r.randint(0, 3))
        if not evaluar(t):
            return t


# --- Spoil tokens so that it is always malformed -----------------------------

def con_parentesis(r: random.Random, toks):
    """The tokens with at least one parenthesis (if none, wraps everything in one)."""
    if any(t in ("(", ")") for t, _ in toks):
        return list(toks)
    return [("(", "(")] + list(toks) + [(")", ")")]


def quitar_parentesis(r, toks):
    toks = con_parentesis(r, toks)
    i = r.choice([i for i, (t, _) in enumerate(toks) if t in ("(", ")")])
    return toks[:i] + toks[i + 1:], -1


def anadir_parentesis(r, toks):
    i = r.randint(0, len(toks))
    p = r.choice([("(", "("), (")", ")")])
    return list(toks[:i]) + [p] + list(toks[i:]), -1


def operador_repetido(r, toks):
    i = r.choice([i for i, (t, _) in enumerate(toks) if t in ("and", "or", "barra")] or [None])
    if i is None:
        return operador_al_final(r, toks)
    return list(toks[:i + 1]) + [r.choice([toks[i], ("and", "AND"), ("or", "OR")])] + list(toks[i + 1:]), -1


def operador_al_inicio(r, toks):
    return [r.choice([("and", "AND"), ("or", "OR"), ("barra", "/"), ("with", "WITH")])] + list(toks), -1


def operador_al_final(r, toks):
    return list(toks) + [r.choice([("and", "AND"), ("or", "OR"), ("barra", "/"), ("with", "WITH")])], -1


def operando_sin_operador(r, toks):
    """An identifier stuck (in the grammar's sense) after an operand."""
    i = r.choice([i for i, (t, _) in enumerate(toks) if t in ("id", "exc", ")")])
    return list(toks[:i + 1]) + [("id", r.choice(COMPATIBLES))] + list(toks[i + 1:]), -1


def quitar_operador(r, toks):
    idx = [i for i, (t, _) in enumerate(toks) if t in ("and", "or", "barra")]
    if not idx:
        return operando_sin_operador(r, toks)
    i = r.choice(idx)
    return list(toks[:i]) + list(toks[i + 1:]), -1


def quitar_operando(r, toks):
    """Removes a whole leaf (with its WITH and its exception)."""
    i = r.choice([i for i, (t, _) in enumerate(toks) if t == "id"])
    j = i + 3 if i + 1 < len(toks) and toks[i + 1][0] == "with" else i + 1
    return list(toks[:i]) + list(toks[j:]), -1


def parentesis_vacios(r, toks):
    i = r.randint(0, len(toks))
    return list(toks[:i]) + [("(", "("), (")", ")")] + list(toks[i:]), -1


def with_sin_excepcion(r, toks):
    idx = [i for i, (t, _) in enumerate(toks) if t == "exc"]
    if not idx:
        i = r.choice([i for i, (t, _) in enumerate(toks) if t == "id"])
        return list(toks[:i + 1]) + [("with", "WITH")] + list(toks[i + 1:]), -1
    i = r.choice(idx)
    return list(toks[:i]) + list(toks[i + 1:]), -1


def with_encadenado(r, toks):
    """`A WITH B WITH C`, or `(A) WITH B`: WITH only attaches to a license."""
    i = r.choice([i for i, (t, _) in enumerate(toks) if t in ("exc", ")")] or [None])
    if i is None:
        return operador_al_final(r, toks)
    nuevo = [("with", "WITH"), ("exc", r.choice(EXCEPCIONES))]
    return list(toks[:i + 1]) + nuevo + list(toks[i + 1:]), -1


def palabra_pegada(r, toks):
    """`MITAND Apache-2.0`: a keyword not separated from its neighbor."""
    idx = [i for i in range(1, len(toks))
           if {toks[i - 1][0], toks[i][0]} & {"and", "or", "with"} and {toks[i - 1][0], toks[i][0]} & {"id", "exc"}]
    if not idx:
        return operador_al_final(r, toks)
    return list(toks), r.choice(idx)


def token_malo(r, toks):
    """A token that is not an identifier where a license or an exception would go."""
    i = r.choice([i for i, (t, _) in enumerate(toks) if t in ("id", "exc")])
    return list(toks[:i]) + [("id", r.choice(TOKENS_MALOS))] + list(toks[i + 1:]), -1


def docref_con_licencia(r, toks):
    """`DocumentRef-x:<SPDX license>` instead of an identifier or an exception."""
    i = r.choice([i for i, (t, _) in enumerate(toks) if t in ("id", "exc")])
    malo = f"DocumentRef-{r.choice(['x', 'ext', 'a.b'])}:{r.choice(COMPATIBLES + INCOMPATIBLES[:6] + EXCEPCIONES)}"
    return list(toks[:i]) + [("id", malo)] + list(toks[i + 1:]), -1


def docref_como_excepcion(r, toks):
    """`DocumentRef-x:LicenseRef-y` as the exception of a WITH: an exception is an
    idstring, not a reference to another document."""
    malo = f"DocumentRef-{r.choice(['x', 'ext', 'a.b'])}:LicenseRef-{r.choice(['y', 'z-1'])}"
    idx = [i for i, (t, _) in enumerate(toks) if t == "exc"]
    if idx:
        i = r.choice(idx)
        return list(toks[:i]) + [("exc", malo)] + list(toks[i + 1:]), -1
    i = r.choice([i for i, (t, _) in enumerate(toks) if t == "id"])
    return list(toks[:i + 1]) + [("with", "WITH"), ("exc", malo)] + list(toks[i + 1:]), -1


def cierre_de_menos_y_operando_suelto(r, toks):
    """Two defects at once: a `)` is missing and a loose operand is left where one is
    expected (`(MIT Apache-2.0`). A single parenthesis defect cannot give this."""
    toks = con_parentesis(r, toks)
    cierres = [i for i, (t, _) in enumerate(toks) if t == ")"]
    if not cierres:
        toks = toks + [("(", "(")]
        return operando_sin_operador(r, toks)
    i = r.choice(cierres)
    return operando_sin_operador(r, toks[:i] + toks[i + 1:])


ESTRAGOS_SIN_PARENTESIS = [
    operador_repetido, operador_al_inicio, operador_al_final, operando_sin_operador, quitar_operador,
    quitar_operando, parentesis_vacios, with_sin_excepcion, with_encadenado, palabra_pegada, token_malo,
    docref_con_licencia,
]


class Licencias(unittest.TestCase):
    def rng(self, nombre: str) -> random.Random:
        return random.Random(f"{SEMILLA}:{nombre}")

    def test_ejemplos_de_precedencia(self):
        # That the generator and the oracle understand the same as the filter.
        self.assertTrue(lic.compatible("MIT OR GPL-2.0-only AND GPL-2.0-only"))
        self.assertFalse(lic.compatible("(MIT OR GPL-2.0-only) AND GPL-2.0-only"))
        self.assertTrue(lic.compatible("GPL-2.0-only AND GPL-2.0-only OR MIT"))
        self.assertTrue(lic.compatible("GPL-2.0-only/MIT"))

    def test_igual_al_oraculo(self):
        r = self.rng("oraculo")
        for _ in range(CASOS):
            t, toks = bien_formada(r)
            texto = imprimir(toks, r)
            self.assertEqual(lic.compatible(texto), evaluar(t), repr(texto))

    def test_ambos_resultados_ocurren(self):
        # Without this, a generator that only produces falses would pass everything else.
        r = self.rng("reparto")
        valores = [evaluar(bien_formada(r)[0]) for _ in range(500)]
        self.assertTrue(200 < sum(valores) < 450, sum(valores))

    def test_docref_con_licencia_spdx_nunca_compatible(self):
        for x in COMPATIBLES + INCOMPATIBLES[:6]:
            for texto in (f"DocumentRef-x:{x}", f"MIT OR DocumentRef-x:{x}", f"(DocumentRef-ext:{x}) OR MIT"):
                self.assertFalse(lic.compatible(texto), texto)
        for x in EXCEPCIONES:
            self.assertFalse(lic.compatible(f"MIT WITH DocumentRef-x:{x}"), x)
        r = self.rng("docref")
        for _ in range(CASOS):
            _, toks = bien_formada(r)
            malos, _ = docref_con_licencia(r, toks)
            texto = imprimir(malos, r)
            self.assertFalse(lic.compatible(texto), repr(texto))

    def test_parentesis_de_mas_o_de_menos(self):
        r = self.rng("parentesis")
        for _ in range(CASOS):
            _, toks = bien_formada(r)
            for estrago in (quitar_parentesis, anadir_parentesis):
                malos, _ = estrago(r, toks)
                texto = imprimir(malos, r)
                self.assertFalse(lic.compatible(texto), repr(texto))

    def test_parentesis_sin_cerrar_con_operando_suelto(self):
        # With the `)` missing, the loose operand takes its place: it cannot be swallowed.
        for texto in ("(MIT Apache-2.0", "((MIT MIT)", "(MIT OR MIT MIT", "(MIT) AND (MIT MIT"):
            self.assertFalse(lic.compatible(texto), texto)
        r = self.rng("parentesis-y-operando")
        for _ in range(CASOS):
            _, toks = bien_formada(r)
            malos, _ = cierre_de_menos_y_operando_suelto(r, toks)
            texto = imprimir(malos, r)
            self.assertFalse(lic.compatible(texto), repr(texto))

    def test_docref_como_excepcion_nunca_compatible(self):
        # With another good alternative, only the exception's defect can sink the expression.
        for texto in (
            "MIT OR MIT WITH DocumentRef-x:LicenseRef-y",
            "MIT WITH DocumentRef-x:LicenseRef-custom",
            "(MIT OR Apache-2.0 WITH DocumentRef-ext:LicenseRef-z-1) AND ISC",
            "MIT OR Apache-2.0 WITH DocumentRef-a.b:LicenseRef-y",
        ):
            self.assertFalse(lic.compatible(texto), texto)
        r = self.rng("docref-excepcion")
        for _ in range(CASOS):
            t, toks = bien_formada(r)
            malos, _ = docref_como_excepcion(r, toks)
            if evaluar(t):
                # One more good alternative, loose at the end: the whole expression still fails.
                malos = malos + [("or", "OR"), ("id", r.choice(COMPATIBLES)), ("with", "WITH"),
                                 ("exc", "DocumentRef-x:LicenseRef-y")]
            texto = imprimir(malos, r)
            self.assertFalse(lic.compatible(texto), repr(texto))

    def test_mayusculas_importan(self):
        # Design decision: neither licenses nor operators are compared ignoring case.
        # When in doubt, it fails toward "REVISAR" (review), never toward "compatible".
        for x in sorted(lic.OK):
            for v in {x.lower(), x.upper(), x.swapcase()} - {x}:
                self.assertFalse(lic.compatible(v), v)
        self.assertFalse(lic.compatible("Apache-2.0 WITH llvm-exception"))
        for texto in ("MIT and Apache-2.0", "MIT or Apache-2.0", "MIT And Apache-2.0",
                      "Apache-2.0 with LLVM-exception", "(MIT or MIT)"):
            self.assertFalse(lic.compatible(texto), texto)
        r = self.rng("mayusculas")
        for _ in range(CASOS):
            _, toks = bien_formada(r)
            idx = [i for i, (t, _) in enumerate(toks) if t in ("and", "or", "with")]
            if not idx:
                continue
            i = r.choice(idx)
            tipo, texto = toks[i]
            minus = list(toks[:i]) + [(tipo, r.choice([texto.lower(), texto.capitalize()]))] + list(toks[i + 1:])
            self.assertFalse(lic.compatible(imprimir(minus, r)), repr(minus[i]))

    def test_mal_formadas_nunca_compatibles(self):
        r = self.rng("malformadas")
        for _ in range(CASOS):
            _, toks = bien_formada(r)
            estrago = r.choice(ESTRAGOS_SIN_PARENTESIS)
            malos, pegar = estrago(r, toks)
            texto = imprimir(malos, r, pegar)
            self.assertFalse(lic.compatible(texto), f"{estrago.__name__}: {texto!r}")

    def test_and_incompatible_nunca_la_hace_verdadera(self):
        r = self.rng("and")
        for _ in range(CASOS):
            t, toks = bien_formada(r)
            malo = incompatible(r)
            malo_toks: list = []
            tokens(malo, "and", r, malo_toks)
            # Tree: AND with the incompatible one, printed with the parentheses precedence requires.
            conjunto = ("and", [t, malo] if r.random() < 0.5 else [malo, t])
            toks_and: list = []
            tokens(conjunto, None, r, toks_and)
            texto = imprimir(toks_and, r)
            self.assertFalse(lic.compatible(texto), repr(texto))
            # Text: the expression in parentheses (even if malformed) plus AND <incompatible>.
            for e in (toks, ESTRAGOS_SIN_PARENTESIS[r.randrange(len(ESTRAGOS_SIN_PARENTESIS))](r, toks)[0]):
                para = [("(", "(")] + list(e) + [(")", ")"), ("and", "AND")] + malo_toks
                texto = imprimir(para, r)
                self.assertFalse(lic.compatible(texto), repr(texto))

    def test_the_crates_come_out_in_order(self):
        # Eight versions of one crate: by chance they would come out in order 1 in 40320 times.
        ids = {f"id-{n}": f"1.{n}.0" for n in range(8)}
        packages = [{"id": "app", "name": "lcore", "version": "1.0.0", "license": "MIT"}]
        packages += [{"id": i, "name": "same", "version": v, "license": "MIT"} for i, v in ids.items()]
        nodes = [{"id": "app", "deps": [{"pkg": i, "dep_kinds": [{"kind": None}]} for i in ids]}]
        nodes += [{"id": i, "deps": []} for i in ids]
        meta = json.dumps({"packages": packages, "resolve": {"nodes": nodes}})
        out = io.StringIO()
        with (
            mock.patch.object(lic.subprocess, "check_output", return_value=meta),
            mock.patch.object(lic.sys, "argv", ["licencias.py", "--todas"]),
            contextlib.redirect_stdout(out),
        ):
            self.assertEqual(lic.main(), 0)
        self.assertEqual(out.getvalue().splitlines()[1:9], [f"same {v}: MIT" for v in ids.values()])


if __name__ == "__main__":
    unittest.main()
