"""Recorre las pestañas del raíl por AT-SPI (como Orca: acción por defecto)
y resume cada pantalla: controles, cuántos sin nombre y nodos con glifos.

    python3 atspi_tabs.py SALIDA.json
"""
import json
import sys
import time

import pyatspi

CONTROLS = {"button", "push button", "toggle button", "check box", "radio button", "page tab",
            "combo box", "text", "entry", "slider", "spin button", "list item", "menu item"}


def app():
    d = pyatspi.Registry.getDesktop(0)
    for i in range(d.childCount):
        a = d.getChildAtIndex(i)
        if a is not None and "shard" in (a.name or "").lower():
            return a
    raise SystemExit("Shard no está en el bus de accesibilidad")


def walk(acc, out, depth=0):
    if acc is None or depth > 60:
        return
    try:
        states = acc.getState()
        showing = states.contains(pyatspi.STATE_SHOWING)
    except Exception:
        showing = False
    out.append({"depth": depth, "role": acc.getRoleName(), "name": acc.name or "", "showing": showing})
    for j in range(acc.childCount):
        try:
            walk(acc.getChildAtIndex(j), out, depth + 1)
        except Exception:
            pass


def is_glyph(s):
    return bool(s) and all(0xE000 <= ord(c) <= 0xF8FF for c in s)


report = {}
a = app()
tabs = []
nodes = []
walk(a, nodes)


def find_tabs(acc, found):
    if acc is None:
        return
    if acc.getRoleName() == "page tab":
        found.append(acc)
    for j in range(acc.childCount):
        find_tabs(acc.getChildAtIndex(j), found)


find_tabs(a, tabs)
for tab in tabs:
    name = tab.name
    act = tab.queryAction()
    act.doAction(0)
    time.sleep(1.5)
    nodes = []
    walk(app(), nodes)
    shown = [n for n in nodes if n["showing"]]
    controls = [n for n in shown if n["role"] in CONTROLS]
    unnamed = [n for n in controls if not n["name"].strip()]
    glyphs = [n for n in shown if is_glyph(n["name"])]
    report[name] = {
        "nodos": len(shown),
        "controles": len(controls),
        "sin_nombre": [n["role"] for n in unnamed],
        "glifos": len(glyphs),
        "ejemplos": sorted({f'{n["role"]}: {n["name"]}' for n in controls})[:40],
    }
    print(f"{name}: {len(controls)} controles, {len(unnamed)} sin nombre {[n['role'] for n in unnamed]}, {len(glyphs)} glifos")
json.dump(report, open(sys.argv[1], "w"), ensure_ascii=False, indent=1)
