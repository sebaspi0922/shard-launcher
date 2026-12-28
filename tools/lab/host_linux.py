"""Only to try desktop.py on Linux: X11 with xdotool, AT-SPI for the elements and the tray by D-Bus,
with no panel that paints it. So the two checks of how the icon looks fail here. Run it with
try_linux.sh."""

import contextlib
import subprocess
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib  # noqa: E402

EXE = "shard-ui"
SCALE = 1.0
MENU = -1000  # the entries of the menu are not on the screen: `click` knows them by this x
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
entries = {}


def x(*args):
    return subprocess.run(["xdotool", *map(str, args)], capture_output=True, text=True, timeout=20).stdout


def setup():
    return {"screen": x("getdisplaygeometry").strip()}


def start(app, args, env, log, direct=False):
    return subprocess.Popen([str(app / EXE), *args], env=env, stdout=log, stderr=log).pid


def _windows(pid):
    out = []
    for wid in x("search", "--onlyvisible", "--pid", pid).split():
        g = dict(line.split("=", 1) for line in x("getwindowgeometry", "--shell", wid).splitlines() if "=" in line)
        if g and int(g["WIDTH"]) > 300:
            out.append((wid, tuple(int(g[k]) for k in ("X", "Y", "WIDTH", "HEIGHT"))))
    return out


def windows(pid):
    return [box for _, box in _windows(pid)]


def nodes(pid):
    out = []

    def walk(e):
        for i in range(e.get_child_count()):
            c = e.get_child_at_index(i)
            if c is None:
                continue
            try:
                r = c.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
                out.append((c.get_role_name(), c.get_name() or "", (r.x, r.y, r.width, r.height)))
            except (AttributeError, GLib.Error):
                pass
            # One that went away while it was read is not in the window any more.
            with contextlib.suppress(GLib.Error):
                walk(c)

    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        a = desktop.get_child_at_index(i)
        if a and a.get_process_id() == pid:
            walk(a)
    return out


def move(px, py):
    x("mousemove", px, py)


def click(px, py, button="left"):
    if px < MENU / 2:
        service, item = entries[round(MENU - px)]
        data = GLib.Variant("(isvu)", (item, "clicked", GLib.Variant("i", 0), 0))
        # Without waiting for the answer: «Salir» ends before giving it.
        bus.call(service, "/MenuBar", "com.canonical.dbusmenu", "Event", data, None, 0, 5000, None, None)
        bus.flush_sync(None)
        return
    move(px, py)
    time.sleep(0.1)
    x("click", 1 if button == "left" else 3)


def close_from_system(pid):
    return None


def close_at_once(pid, button):
    for px, py, w, _ in windows(pid):
        x("mousemove", px + w - button[0], py + button[1])
        x("click", 1)


def _items(pid):
    value = bus.call_sync("org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", "org.freedesktop.DBus.Properties",
                          "Get", GLib.Variant("(ss)", ("org.kde.StatusNotifierWatcher", "RegisteredStatusNotifierItems")),
                          None, 0, 5000, None).unpack()[0]
    out = []
    for s in value:
        try:
            owner = bus.call_sync("org.freedesktop.DBus", "/", "org.freedesktop.DBus", "GetConnectionUnixProcessID",
                                  GLib.Variant("(s)", (s,)), None, 0, 5000, None).unpack()[0]
        except GLib.Error:
            continue
        if owner == pid:
            out.append(s)
    return out


def tray(pid):
    return [(0, 0, 22, 22) for _ in _items(pid)]


def open_menu(pid):
    service = _items(pid)[0]
    layout = bus.call_sync(service, "/MenuBar", "com.canonical.dbusmenu", "GetLayout",
                           GLib.Variant("(iias)", (0, -1, [])), None, 0, 5000, None).unpack()
    out = []
    entries.clear()
    for n, (item, props, _) in enumerate(layout[1][2], 1):
        entries[n] = (service, item)
        out.append((props.get("label", "").replace("__", "_"), (MENU - n, 0, 0, 0)))
    return out


def open_from_tray(pid):
    bus.call_sync(_items(pid)[0], "/StatusNotifierItem", "org.kde.StatusNotifierItem", "Activate",
                  GLib.Variant("(ii)", (0, 0)), None, 0, 5000, None)
    return "a click on the icon"


def shot(path):
    subprocess.run(["import", "-window", "root", str(path)], check=True)


def memory(proc):
    m = proc.memory_full_info()
    return {"memory (PSS)": m.pss / 2**20, "memory in use (RSS)": m.rss / 2**20}


def describe():
    return [x("getwindowname", w) for w in x("search", "--onlyvisible", ".").split()]


# ---------------------------------------------------------------- for wizard.py

KEYS = {"tab": "Tab", "enter": "Return", "space": "space", "esc": "Escape", "down": "Down", "up": "Up", "a": "a",
        "pagedown": "Next"}


def key(name, *mods):
    x("key", "+".join([*mods, KEYS[name]]))
    time.sleep(0.05)


def text(s):
    x("type", "--delay", 30, s)


def drag(x0, y0, x1, y1):
    x("mousemove", round(x0), round(y0))
    time.sleep(0.2)
    x("mousedown", 1)
    time.sleep(0.2)
    for i in range(1, 21):
        x("mousemove", round(x0 + (x1 - x0) * i / 20), round(y0 + (y1 - y0) * i / 20))
        time.sleep(0.03)
    x("mouseup", 1)
    time.sleep(0.6)


def double_click(px, py):
    move(round(px), round(py))
    time.sleep(0.15)
    x("click", "--repeat", 2, "--delay", 60, 1)


def resize(pid, w, h):
    x("windowsize", _windows(pid)[0][0], w, h)


def front(pid):
    x("windowactivate", "--sync", _windows(pid)[0][0])
    time.sleep(0.4)
