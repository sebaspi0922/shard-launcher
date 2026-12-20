"""Dumps the AT-SPI tree of the apps on the accessibility bus.

    python3 atspi_dump.py OUTPUT.json [app-name-filter]

Saves each node with role, name, description, states and depth, and
prints a summary: how many buttons there are and how many have no name.
"""
import json
import sys

import pyatspi

out = sys.argv[1]
want = sys.argv[2] if len(sys.argv) > 2 else ""
desktop = pyatspi.Registry.getDesktop(0)
apps = []
for i in range(desktop.childCount):
    a = desktop.getChildAtIndex(i)
    if a is None:
        continue
    apps.append(a.name)
print("apps on the bus:", apps)

nodes = []


def walk(acc, depth):
    if acc is None or depth > 60:
        return
    try:
        states = [pyatspi.stateToString(s) for s in acc.getState().getStates()]
    except Exception:
        states = []
    nodes.append({
        "depth": depth,
        "role": acc.getRoleName(),
        "name": acc.name,
        "description": acc.description,
        "states": states,
    })
    for j in range(acc.childCount):
        try:
            walk(acc.getChildAtIndex(j), depth + 1)
        except Exception as e:  # noqa: BLE001
            nodes.append({"depth": depth + 1, "error": str(e)})


for i in range(desktop.childCount):
    a = desktop.getChildAtIndex(i)
    if a is not None and want.lower() in (a.name or "").lower():
        walk(a, 0)

json.dump(nodes, open(out, "w"), ensure_ascii=False, indent=1)
roles = {}
for n in nodes:
    roles[n.get("role")] = roles.get(n.get("role"), 0) + 1
buttons = [n for n in nodes if n.get("role") in ("push button", "toggle button", "check box", "radio button", "page tab")]
unnamed = [n for n in buttons if not (n.get("name") or "").strip()]
print("nodes:", len(nodes))
print("roles:", json.dumps(roles, ensure_ascii=False))
print("buttons/controls:", len(buttons), "unnamed:", len(unnamed))
for n in buttons:
    print(f"  {n['role']:<14} {n['name']!r} {'(hidden)' if 'showing' not in n['states'] else ''}")
