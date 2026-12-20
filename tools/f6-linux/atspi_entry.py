"""Focuses the search box of Instancias or reads what is typed in it (AT-SPI).

    python3 atspi_entry.py focus     goes to Instancias and focuses the field
    python3 atspi_entry.py read      prints the text of the field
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
    raise SystemExit("Shard is not on the bus")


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


def entry():
    return find(app(), lambda a: a.getRoleName() == "entry" and a.getState().contains(pyatspi.STATE_SHOWING))


if sys.argv[1] == "focus":
    tab = find(app(), lambda a: a.getRoleName() == "page tab" and a.name == "Instancias")
    tab.queryAction().doAction(0)
    time.sleep(1.5)
    e = entry()
    print("field:", e.name, "| focus:", e.queryComponent().grabFocus())
else:
    e = entry()
    try:
        t = e.queryText()
        print(repr(t.getText(0, t.characterCount)))
    except NotImplementedError:
        print("no Text interface; name/value:", repr(e.name), repr(e.description))
