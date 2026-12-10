"""Va a una pestaña del raíl y pulsa (acción por defecto) un control por nombre.

    python3 atspi_toggle.py PESTAÑA NOMBRE
Imprime el estado «checked» antes y después.
"""
import sys
import time

import pyatspi


def app():
    d = pyatspi.Registry.getDesktop(0)
    for i in range(d.childCount):
        a = d.getChildAtIndex(i)
        if a is not None and "shard" in (a.name or "").lower():
            return a
    raise SystemExit("Shard no está en el bus")


def find(acc, pred):
    if acc is None:
        return None
    if pred(acc):
        return acc
    for j in range(acc.childCount):
        r = find(acc.getChildAtIndex(j), pred)
        if r is not None:
            return r
    return None


tab, name = sys.argv[1], sys.argv[2]
find(app(), lambda a: a.getRoleName() == "page tab" and a.name == tab).queryAction().doAction(0)
time.sleep(1.5)


def control():
    return find(app(), lambda a: a.name == name and a.getRoleName() != "label")


c = control()
print("antes:", c.getRoleName(), "checked" if c.getState().contains(pyatspi.STATE_CHECKED) or c.getState().contains(pyatspi.STATE_PRESSED) else "sin marcar")
c.queryAction().doAction(0)
time.sleep(1.5)
c = control()
print("después:", "checked" if c.getState().contains(pyatspi.STATE_CHECKED) or c.getState().contains(pyatspi.STATE_PRESSED) else "sin marcar")
